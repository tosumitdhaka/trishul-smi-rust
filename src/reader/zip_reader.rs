//! Hardened ZIP archive MIB reader with zip-bomb, path-traversal, symlink, and nested
//! archive resource-exhaustion defenses.

use std::fs::File;
use std::io::{Cursor, ErrorKind, Read, Seek};
use std::path::PathBuf;
use std::sync::Arc;

use zip::ZipArchive;

use crate::config::validate_mib_name;
use crate::error::TrishulError;
use crate::parser::lexer::decode_bytes_lossy;
use crate::parser::sniffer::extract_declared_module_name;
use crate::reader::{
    FetchedMib, HEADER_SNIFF_LIMIT, MIB_EXTENSIONS, MibReader, read_bounded_bytes, sha256_hex,
};

/// Maximum nested `.zip` recursion depth (`0` is the outer archive, `5` is max nested level).
pub const MAX_ZIP_DEPTH: usize = 5;

/// Maximum total number of nested `.zip` archives scanned per lookup.
pub const MAX_NESTED_ZIPS: usize = 32;

/// ZIP archive MIB reader.
#[derive(Debug, Clone)]
pub struct ZipReader {
    archive_path: PathBuf,
    max_size: usize,
    source_label: String,
}

#[derive(Default)]
struct ZipScanState {
    nested_zips_visited: usize,
    aggregate_bytes_read: usize,
}

impl ZipReader {
    /// Creates a new [`ZipReader`] targeting `archive_path` with per-MIB size limit `max_size`.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidConfig`] if `max_size == 0`.
    pub fn new(archive_path: impl Into<PathBuf>, max_size: usize) -> Result<Self, TrishulError> {
        if max_size == 0 {
            return Err(TrishulError::InvalidConfig {
                field: "max_mib_size".to_owned(),
                reason: "must be greater than zero".to_owned(),
            });
        }

        let archive_path = archive_path.into();
        let source_label = format!("zip:{}", archive_path.display());
        Ok(Self {
            archive_path,
            max_size,
            source_label,
        })
    }

    fn validate_entry_safety(
        &self,
        entry_name: &str,
        unix_mode: Option<u32>,
        mib_name: &str,
    ) -> Result<(), TrishulError> {
        if entry_name.contains('\0')
            || entry_name.starts_with('/')
            || entry_name.starts_with('\\')
            || has_windows_drive_prefix(entry_name)
            || entry_name.split(['/', '\\']).any(|seg| seg == "..")
        {
            return Err(TrishulError::Writer {
                module: mib_name.to_owned(),
                path: self.archive_path.clone(),
                source: Arc::new(std::io::Error::new(
                    ErrorKind::PermissionDenied,
                    format!("unsafe ZIP entry path '{entry_name}' rejected"),
                )),
            });
        }

        // POSIX S_IFLNK = 0o120000 masked by S_IFMT = 0o170000
        if unix_mode.is_some_and(|mode| (mode & 0o17_0000) == 0o12_0000) {
            return Err(TrishulError::Writer {
                module: mib_name.to_owned(),
                path: self.archive_path.clone(),
                source: Arc::new(std::io::Error::new(
                    ErrorKind::PermissionDenied,
                    format!("symlink ZIP entry '{entry_name}' rejected"),
                )),
            });
        }

        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn search_archive<R: Read + Seek>(
        &self,
        archive: &mut ZipArchive<R>,
        mib_name: &str,
        origin_prefix: &str,
        depth: usize,
        state: &mut ZipScanState,
    ) -> Result<Option<FetchedMib>, TrishulError> {
        let len = archive.len();
        let mut non_zip_candidates = Vec::new();
        let mut nested_zip_indices = Vec::new();

        // Pass 1: validate all entry paths/modes and match by filename + extension.
        for idx in 0..len {
            let mut entry = archive.by_index(idx).map_err(|err| TrishulError::Writer {
                module: mib_name.to_owned(),
                path: self.archive_path.clone(),
                source: Arc::new(std::io::Error::new(ErrorKind::InvalidData, err.to_string())),
            })?;

            let entry_name = entry
                .name()
                .map_err(|err| TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: self.archive_path.clone(),
                    source: Arc::new(std::io::Error::new(ErrorKind::InvalidData, err.to_string())),
                })?
                .into_owned();
            let unix_mode = entry.unix_mode();
            self.validate_entry_safety(&entry_name, unix_mode, mib_name)?;

            if entry.is_dir() {
                continue;
            }

            let basename = entry_name.rsplit(['/', '\\']).next().unwrap_or("");

            if matches_mib_filename(basename, mib_name) {
                let Some(bytes) = read_bounded_bytes(&mut entry, self.max_size).map_err(|err| {
                    TrishulError::Writer {
                        module: mib_name.to_owned(),
                        path: self.archive_path.clone(),
                        source: Arc::new(err),
                    }
                })?
                else {
                    return Err(TrishulError::MibSizeLimit {
                        name: mib_name.to_owned(),
                        limit_bytes: self.max_size as u64,
                        actual_bytes: None,
                    });
                };

                return Ok(Some(build_zip_fetched_mib(
                    &bytes,
                    format!("{origin_prefix}!{entry_name}"),
                )));
            }

            if ends_with_ascii_zip(&entry_name) {
                nested_zip_indices.push((idx, entry_name));
            } else {
                non_zip_candidates.push((idx, entry_name));
            }
        }

        // Pass 2: header scan for misnamed files inside this archive.
        let aggregate_budget = self.max_size.saturating_mul(4);
        for (idx, entry_name) in non_zip_candidates {
            let remaining = aggregate_budget.saturating_sub(state.aggregate_bytes_read);
            let limit = HEADER_SNIFF_LIMIT
                .min(self.max_size.saturating_add(1))
                .min(remaining.saturating_add(1));

            let matches_header = {
                let entry = archive.by_index(idx).map_err(|err| TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: self.archive_path.clone(),
                    source: Arc::new(std::io::Error::new(ErrorKind::InvalidData, err.to_string())),
                })?;

                let mut head = Vec::with_capacity(4096.min(limit));
                let read_ok = entry.take(limit as u64).read_to_end(&mut head).is_ok();
                state.aggregate_bytes_read = state.aggregate_bytes_read.saturating_add(head.len());
                if state.aggregate_bytes_read > aggregate_budget {
                    return Err(TrishulError::MibSizeLimit {
                        name: mib_name.to_owned(),
                        limit_bytes: aggregate_budget as u64,
                        actual_bytes: Some(state.aggregate_bytes_read as u64),
                    });
                }

                if !read_ok || head.is_empty() || head.contains(&0) {
                    false
                } else {
                    let head_text = decode_bytes_lossy(&head);
                    extract_declared_module_name(&head_text)
                        .is_some_and(|declared| declared.eq_ignore_ascii_case(mib_name))
                }
            };

            if matches_header {
                let mut entry = archive.by_index(idx).map_err(|err| TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: self.archive_path.clone(),
                    source: Arc::new(std::io::Error::new(ErrorKind::InvalidData, err.to_string())),
                })?;
                let Some(bytes) = read_bounded_bytes(&mut entry, self.max_size).map_err(|err| {
                    TrishulError::Writer {
                        module: mib_name.to_owned(),
                        path: self.archive_path.clone(),
                        source: Arc::new(err),
                    }
                })?
                else {
                    return Err(TrishulError::MibSizeLimit {
                        name: mib_name.to_owned(),
                        limit_bytes: self.max_size as u64,
                        actual_bytes: None,
                    });
                };

                return Ok(Some(build_zip_fetched_mib(
                    &bytes,
                    format!("{origin_prefix}!{entry_name}"),
                )));
            }
        }

        // Pass 3: recurse into nested `.zip` archives with depth, count, and 4x aggregate budget.
        for (idx, entry_name) in nested_zip_indices {
            if depth >= MAX_ZIP_DEPTH {
                return Err(TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: self.archive_path.clone(),
                    source: Arc::new(std::io::Error::new(
                        ErrorKind::InvalidData,
                        format!("nested ZIP depth exceeds maximum of {MAX_ZIP_DEPTH}"),
                    )),
                });
            }

            state.nested_zips_visited = state.nested_zips_visited.saturating_add(1);
            if state.nested_zips_visited > MAX_NESTED_ZIPS {
                return Err(TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: self.archive_path.clone(),
                    source: Arc::new(std::io::Error::new(
                        ErrorKind::InvalidData,
                        format!("nested ZIP count exceeds maximum of {MAX_NESTED_ZIPS}"),
                    )),
                });
            }

            let remaining = aggregate_budget.saturating_sub(state.aggregate_bytes_read);
            let nested_bytes = {
                let mut entry = archive.by_index(idx).map_err(|err| TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: self.archive_path.clone(),
                    source: Arc::new(std::io::Error::new(ErrorKind::InvalidData, err.to_string())),
                })?;

                let Some(bytes) = read_bounded_bytes(&mut entry, remaining).map_err(|err| {
                    TrishulError::Writer {
                        module: mib_name.to_owned(),
                        path: self.archive_path.clone(),
                        source: Arc::new(err),
                    }
                })?
                else {
                    return Err(TrishulError::MibSizeLimit {
                        name: mib_name.to_owned(),
                        limit_bytes: aggregate_budget as u64,
                        actual_bytes: None,
                    });
                };
                bytes
            };

            state.aggregate_bytes_read = state
                .aggregate_bytes_read
                .saturating_add(nested_bytes.len());

            let mut nested_archive =
                ZipArchive::new(Cursor::new(nested_bytes)).map_err(|err| TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: self.archive_path.clone(),
                    source: Arc::new(std::io::Error::new(ErrorKind::InvalidData, err.to_string())),
                })?;

            let nested_origin = format!("{origin_prefix}!{entry_name}");
            if let Some(found) = self.search_archive(
                &mut nested_archive,
                mib_name,
                &nested_origin,
                depth + 1,
                state,
            )? {
                return Ok(Some(found));
            }
        }

        Ok(None)
    }
}

impl MibReader for ZipReader {
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError> {
        validate_mib_name(mib_name)?;

        let file = File::open(&self.archive_path).map_err(|err| TrishulError::Writer {
            module: mib_name.to_owned(),
            path: self.archive_path.clone(),
            source: Arc::new(err),
        })?;

        let mut archive = ZipArchive::new(file).map_err(|err| TrishulError::Writer {
            module: mib_name.to_owned(),
            path: self.archive_path.clone(),
            source: Arc::new(std::io::Error::new(ErrorKind::InvalidData, err.to_string())),
        })?;

        let mut state = ZipScanState::default();
        let origin_prefix = format!("zip:{}", self.archive_path.display());
        if let Some(found) =
            self.search_archive(&mut archive, mib_name, &origin_prefix, 0, &mut state)?
        {
            return Ok(found);
        }

        Err(TrishulError::MibNotFound {
            name: mib_name.to_owned(),
            searched: vec![self.source_label.clone()],
        })
    }

    fn source_name(&self) -> &str {
        &self.source_label
    }
}

fn build_zip_fetched_mib(bytes: &[u8], origin: String) -> FetchedMib {
    let content = decode_bytes_lossy(bytes).into_owned();
    let declared_name = extract_declared_module_name(&content);
    let fingerprint = sha256_hex(content.as_bytes());
    FetchedMib {
        content,
        source_path: None,
        origin,
        declared_name,
        fingerprint,
        is_local_file: false,
    }
}

fn matches_mib_filename(basename: &str, mib_name: &str) -> bool {
    if basename.len() < mib_name.len() || !basename.is_char_boundary(mib_name.len()) {
        return false;
    }
    let (prefix, suffix) = basename.split_at(mib_name.len());
    prefix.eq_ignore_ascii_case(mib_name)
        && MIB_EXTENSIONS
            .iter()
            .any(|ext| suffix.eq_ignore_ascii_case(ext))
}

fn ends_with_ascii_zip(name: &str) -> bool {
    name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(".zip")
}

fn has_windows_drive_prefix(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

#[cfg(test)]
mod tests {
    use super::matches_mib_filename;

    #[test]
    fn matches_mib_filename_is_case_insensitive_and_utf8_safe() {
        assert!(matches_mib_filename("if-mib.txt", "IF-MIB"));
        assert!(matches_mib_filename("IF-MIB.MIB", "if-mib"));
        assert!(matches_mib_filename("If-Mib.My", "IF-MIB"));
        assert!(matches_mib_filename("if-mib", "IF-MIB"));
        assert!(!matches_mib_filename("if-mib.bak", "IF-MIB"));
        assert!(!matches_mib_filename("ééé.mib", "IF-MIB"));
    }
}
