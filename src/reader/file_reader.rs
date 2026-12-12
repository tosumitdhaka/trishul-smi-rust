//! Hardened local filesystem MIB reader with symlink containment, TOCTOU-safe bounded
//! reads, UTF-8 / Latin-1 decoding, and misnamed-file header scanning.

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::validate_mib_name;
use crate::error::TrishulError;
use crate::parser::lexer::decode_bytes_lossy;
use crate::parser::sniffer::extract_declared_module_name;
use crate::reader::{
    FetchedMib, HEADER_SNIFF_LIMIT, MIB_EXTENSIONS, MibReader, read_bounded_bytes, sha256_hex,
};

/// Local directory MIB reader.
#[derive(Debug, Clone)]
pub struct FileReader {
    root_dir: PathBuf,
    canonical_root: PathBuf,
    max_size: usize,
    source_label: String,
}

impl FileReader {
    /// Creates a new [`FileReader`] rooted at `mib_dir` with a maximum file size of `max_size` bytes.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidConfig`] if `max_size == 0`, or [`TrishulError::Writer`]
    /// if `mib_dir` cannot be canonicalized or is not a directory.
    pub fn new(mib_dir: impl Into<PathBuf>, max_size: usize) -> Result<Self, TrishulError> {
        if max_size == 0 {
            return Err(TrishulError::InvalidConfig {
                field: "max_mib_size".to_owned(),
                reason: "must be greater than zero".to_owned(),
            });
        }

        let root_dir = mib_dir.into();
        let canonical_root =
            canonicalize_normalized(&root_dir).map_err(|err| TrishulError::Writer {
                module: root_dir.display().to_string(),
                path: root_dir.clone(),
                source: Arc::new(err),
            })?;

        if !canonical_root.is_dir() {
            return Err(TrishulError::Writer {
                module: root_dir.display().to_string(),
                path: root_dir,
                source: Arc::new(std::io::Error::new(
                    ErrorKind::NotADirectory,
                    "configured mib_dir is not a directory",
                )),
            });
        }

        let source_label = format!("dir:{}", canonical_root.display());
        Ok(Self {
            root_dir,
            canonical_root,
            max_size,
            source_label,
        })
    }

    /// Returns the configured root directory path.
    #[must_use]
    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    /// Returns the canonicalized root directory path used for symlink containment checks.
    #[must_use]
    pub fn canonical_root(&self) -> &Path {
        &self.canonical_root
    }

    /// Checks that `candidate` exists and its canonical path stays within `self.canonical_root`.
    fn check_containment(
        &self,
        candidate: &Path,
        mib_name: &str,
    ) -> Result<Option<PathBuf>, TrishulError> {
        let meta = match fs::symlink_metadata(candidate) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: candidate.to_path_buf(),
                    source: Arc::new(err),
                });
            }
        };

        let canonical = match canonicalize_normalized(candidate) {
            Ok(path) => path,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                if meta.file_type().is_symlink() {
                    return Err(TrishulError::Writer {
                        module: mib_name.to_owned(),
                        path: candidate.to_path_buf(),
                        source: Arc::new(std::io::Error::new(
                            ErrorKind::PermissionDenied,
                            format!(
                                "dangling or escaping symlink '{}' rejected",
                                candidate.display()
                            ),
                        )),
                    });
                }
                return Ok(None);
            }
            Err(err) => {
                return Err(TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: candidate.to_path_buf(),
                    source: Arc::new(err),
                });
            }
        };

        if !canonical.starts_with(&self.canonical_root) {
            return Err(TrishulError::Writer {
                module: mib_name.to_owned(),
                path: candidate.to_path_buf(),
                source: Arc::new(std::io::Error::new(
                    ErrorKind::PermissionDenied,
                    format!(
                        "symlink '{}' escapes configured mib_dir '{}'",
                        candidate.display(),
                        self.canonical_root.display()
                    ),
                )),
            });
        }

        let target_meta = fs::metadata(&canonical).map_err(|err| TrishulError::Writer {
            module: mib_name.to_owned(),
            path: canonical.clone(),
            source: Arc::new(err),
        })?;

        if target_meta.is_file() {
            Ok(Some(canonical))
        } else {
            Ok(None)
        }
    }

    fn read_file_bounded(&self, path: &Path, mib_name: &str) -> Result<FetchedMib, TrishulError> {
        let file = File::open(path).map_err(|err| TrishulError::Writer {
            module: mib_name.to_owned(),
            path: path.to_path_buf(),
            source: Arc::new(err),
        })?;

        let Some(bytes) =
            read_bounded_bytes(file, self.max_size).map_err(|err| TrishulError::Writer {
                module: mib_name.to_owned(),
                path: path.to_path_buf(),
                source: Arc::new(err),
            })?
        else {
            return Err(TrishulError::MibSizeLimit {
                name: mib_name.to_owned(),
                limit_bytes: self.max_size as u64,
                actual_bytes: None,
            });
        };

        let content = decode_bytes_lossy(&bytes).into_owned();
        let declared_name = extract_declared_module_name(&content);
        let fingerprint = sha256_hex(content.as_bytes());

        Ok(FetchedMib {
            content,
            source_path: Some(path.to_path_buf()),
            origin: path.display().to_string(),
            declared_name,
            fingerprint,
            is_local_file: true,
        })
    }

    fn scan_misnamed_files(&self, mib_name: &str) -> Result<Option<FetchedMib>, TrishulError> {
        let read_dir = fs::read_dir(&self.canonical_root).map_err(|err| TrishulError::Writer {
            module: mib_name.to_owned(),
            path: self.canonical_root.clone(),
            source: Arc::new(err),
        })?;

        let mut candidates = Vec::new();
        for entry in read_dir {
            let entry = entry.map_err(|err| TrishulError::Writer {
                module: mib_name.to_owned(),
                path: self.canonical_root.clone(),
                source: Arc::new(err),
            })?;
            candidates.push(entry.path());
        }
        candidates.sort();

        for candidate in candidates {
            let Ok(canonical) = canonicalize_normalized(&candidate) else {
                continue;
            };
            if !canonical.starts_with(&self.canonical_root) {
                continue;
            }
            let Ok(meta) = fs::metadata(&canonical) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }

            let Ok(file) = File::open(&canonical) else {
                continue;
            };
            let sniff_limit = HEADER_SNIFF_LIMIT.min(self.max_size.saturating_add(1));
            let mut head = Vec::with_capacity(4096.min(sniff_limit));
            if file
                .take(sniff_limit as u64)
                .read_to_end(&mut head)
                .is_err()
            {
                continue;
            }
            if head.is_empty() || head.contains(&0) {
                continue;
            }
            let head_text = decode_bytes_lossy(&head);
            if extract_declared_module_name(&head_text).as_deref() == Some(mib_name) {
                return self.read_file_bounded(&canonical, mib_name).map(Some);
            }
        }

        Ok(None)
    }
}

impl MibReader for FileReader {
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError> {
        validate_mib_name(mib_name)?;

        let mut searched = Vec::with_capacity(MIB_EXTENSIONS.len() + 1);
        for ext in MIB_EXTENSIONS {
            let candidate = self.canonical_root.join(format!("{mib_name}{ext}"));
            searched.push(candidate.display().to_string());
            if let Some(canonical) = self.check_containment(&candidate, mib_name)? {
                return self.read_file_bounded(&canonical, mib_name);
            }
        }

        if let Some(found) = self.scan_misnamed_files(mib_name)? {
            return Ok(found);
        }

        searched.push(format!("scan:{}", self.canonical_root.display()));
        Err(TrishulError::MibNotFound {
            name: mib_name.to_owned(),
            searched,
        })
    }

    fn source_name(&self) -> &str {
        &self.source_label
    }
}

fn canonicalize_normalized(path: &Path) -> std::io::Result<PathBuf> {
    let canonical = fs::canonicalize(path)?;
    #[cfg(windows)]
    {
        if let Some(s) = canonical.to_str() {
            if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
                return Ok(PathBuf::from(format!(r"\\{unc}")));
            }
            if let Some(stripped) = s.strip_prefix(r"\\?\") {
                return Ok(PathBuf::from(stripped));
            }
        }
    }
    Ok(canonical)
}
