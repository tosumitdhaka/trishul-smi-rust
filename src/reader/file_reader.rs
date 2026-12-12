//! Hardened local filesystem MIB reader with symlink containment, TOCTOU-safe bounded
//! reads, UTF-8 / Latin-1 decoding, and lazily cached misnamed-file header scanning.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::SystemTime;

use crate::config::validate_mib_name;
use crate::error::TrishulError;
use crate::parser::lexer::decode_bytes_lossy;
use crate::parser::sniffer::extract_declared_module_name;
use crate::reader::{
    FetchedMib, HEADER_SNIFF_LIMIT, MIB_EXTENSIONS, MibReader, read_bounded_bytes, sha256_hex,
};

/// Cached header-sniff index keyed on the root directory's modification timestamp.
#[derive(Debug)]
struct CachedHeaderIndex {
    dir_mtime: Option<SystemTime>,
    entries: HashMap<String, PathBuf>,
}

/// Local directory MIB reader.
#[derive(Debug, Clone)]
pub struct FileReader {
    root_dir: PathBuf,
    canonical_root: PathBuf,
    max_size: usize,
    source_label: String,
    header_index: Arc<RwLock<Option<CachedHeaderIndex>>>,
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
            header_index: Arc::new(RwLock::new(None)),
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

    fn current_dir_mtime(&self) -> Option<SystemTime> {
        fs::metadata(&self.canonical_root)
            .and_then(|m| m.modified())
            .ok()
    }

    fn invalidate_header_index(&self) {
        let mut guard = self
            .header_index
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = None;
    }

    fn build_header_index(&self, mib_name: &str) -> Result<HashMap<String, PathBuf>, TrishulError> {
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

        let sniff_limit = HEADER_SNIFF_LIMIT.min(self.max_size.saturating_add(1));
        let mut head = Vec::with_capacity(4096.min(sniff_limit));
        let mut index: HashMap<String, PathBuf> = HashMap::new();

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
            head.clear();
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
            if let Some(declared) = extract_declared_module_name(&head_text) {
                index
                    .entry(declared.to_ascii_uppercase())
                    .or_insert(canonical);
            }
        }

        Ok(index)
    }

    fn lookup_header_index(&self, mib_name: &str) -> Result<Option<PathBuf>, TrishulError> {
        let current_mtime = self.current_dir_mtime();
        let key = mib_name.to_ascii_uppercase();

        if let Some(cur) = current_mtime {
            let guard = self
                .header_index
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(cached) = guard.as_ref()
                && cached.dir_mtime == Some(cur)
            {
                return Ok(cached.entries.get(&key).cloned());
            }
        }

        let entries = self.build_header_index(mib_name)?;
        let found = entries.get(&key).cloned();
        let mut guard = self
            .header_index
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        *guard = Some(CachedHeaderIndex {
            dir_mtime: current_mtime,
            entries,
        });
        Ok(found)
    }

    fn scan_misnamed_files(&self, mib_name: &str) -> Result<Option<FetchedMib>, TrishulError> {
        let Some(cached_path) = self.lookup_header_index(mib_name)? else {
            return Ok(None);
        };

        let canonical = match canonicalize_normalized(&cached_path) {
            Ok(path) if path.starts_with(&self.canonical_root) => path,
            Ok(_) => {
                self.invalidate_header_index();
                return Ok(None);
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                self.invalidate_header_index();
                return Ok(None);
            }
            Err(err) => {
                return Err(TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: cached_path,
                    source: Arc::new(err),
                });
            }
        };

        match fs::metadata(&canonical) {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => {
                self.invalidate_header_index();
                return Ok(None);
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                self.invalidate_header_index();
                return Ok(None);
            }
            Err(err) => {
                return Err(TrishulError::Writer {
                    module: mib_name.to_owned(),
                    path: canonical,
                    source: Arc::new(err),
                });
            }
        }

        match self.read_file_bounded(&canonical, mib_name) {
            Ok(fetched) => Ok(Some(fetched)),
            Err(TrishulError::Writer { ref source, .. })
                if source.kind() == ErrorKind::NotFound =>
            {
                self.invalidate_header_index();
                Ok(None)
            }
            Err(err) => Err(err),
        }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("trishul_fr_test_{prefix}_{pid}_{id}"));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn header_index_resolves_misnamed_and_caches_across_misses() {
        let dir = TempDir::new("lazy_cache");
        let content = "MISNAMED-VENDOR-MIB DEFINITIONS ::= BEGIN\nEND\n";
        fs::write(dir.path.join("vendor_dump_01.dat"), content).unwrap();

        let reader = FileReader::new(&dir.path, 1024 * 1024).unwrap();
        assert!(
            reader.header_index.read().unwrap().is_none(),
            "header index should not be built eagerly"
        );

        // First miss populates the lazy index and resolves the misnamed file (case-insensitively).
        let fetched = reader.fetch("misnamed-vendor-mib").unwrap();
        assert_eq!(fetched.content, content);
        assert_eq!(
            fetched.declared_name.as_deref(),
            Some("MISNAMED-VENDOR-MIB")
        );
        assert!(reader.header_index.read().unwrap().is_some());

        // Cloned readers share the same cached header index.
        let cloned = reader.clone();
        assert!(cloned.header_index.read().unwrap().is_some());
        let fetched_again = cloned.fetch("MISNAMED-VENDOR-MIB").unwrap();
        assert_eq!(fetched_again.content, content);
    }

    #[test]
    fn header_index_refreshes_on_deleted_and_added_misnamed_files() {
        let dir = TempDir::new("refresh_cache");
        let initial_path = dir.path.join("vendor_dump_01.dat");
        let initial_content = "MISNAMED-VENDOR-MIB DEFINITIONS ::= BEGIN\nEND\n";
        fs::write(&initial_path, initial_content).unwrap();

        let reader = FileReader::new(&dir.path, 1024 * 1024).unwrap();
        let fetched = reader.fetch("MISNAMED-VENDOR-MIB").unwrap();
        assert_eq!(fetched.content, initial_content);

        // Delete the cached file and add a new misnamed file.
        fs::remove_file(&initial_path).unwrap();
        let late_content = "LATE-ARRIVAL-MIB DEFINITIONS ::= BEGIN\nEND\n";
        fs::write(dir.path.join("late_arrival.dat"), late_content).unwrap();

        // Simulate coarse 1s filesystem mtime granularity where dir_mtime still matches the cache.
        {
            let cur_mtime = reader.current_dir_mtime();
            let mut guard = reader.header_index.write().unwrap();
            if let Some(cached) = guard.as_mut() {
                cached.dir_mtime = cur_mtime;
            }
        }

        // Fetching the deleted file must hit the fallback, invalidate the cache, and return
        // MibNotFound (never TrishulError::Writer).
        let err = reader.fetch("MISNAMED-VENDOR-MIB").unwrap_err();
        assert!(
            matches!(err, TrishulError::MibNotFound { .. }),
            "expected MibNotFound for deleted cached file, got: {err:?}"
        );
        assert!(
            reader.header_index.read().unwrap().is_none(),
            "cache should be invalidated after deleted-file fallback"
        );

        // Subsequent fetch rebuilds the index and discovers the newly added misnamed file.
        let fetched_late = reader.fetch("LATE-ARRIVAL-MIB").unwrap();
        assert_eq!(fetched_late.content, late_content);

        // Verify mtime-mismatch invalidation: force stale cached mtime, add another file,
        // and verify automatic rebuild without needing a deleted-file miss.
        let second_content = "SECOND-ARRIVAL-MIB DEFINITIONS ::= BEGIN\nEND\n";
        fs::write(dir.path.join("second_arrival.dat"), second_content).unwrap();
        {
            let mut guard = reader.header_index.write().unwrap();
            if let Some(cached) = guard.as_mut() {
                cached.dir_mtime = Some(SystemTime::UNIX_EPOCH);
            }
        }
        let fetched_second = reader.fetch("SECOND-ARRIVAL-MIB").unwrap();
        assert_eq!(fetched_second.content, second_content);
    }

    #[cfg(unix)]
    #[test]
    fn header_index_invalidates_on_escaping_symlink_replacement() {
        use std::os::unix::fs::symlink;

        let dir = TempDir::new("escape_root");
        let outside = TempDir::new("escape_outside");
        let outside_file = outside.path.join("secret.mib");
        fs::write(
            &outside_file,
            "MISNAMED-VENDOR-MIB DEFINITIONS ::= BEGIN\nEND\n",
        )
        .unwrap();

        let cached_file = dir.path.join("vendor_dump_01.dat");
        fs::write(
            &cached_file,
            "MISNAMED-VENDOR-MIB DEFINITIONS ::= BEGIN\nEND\n",
        )
        .unwrap();

        let reader = FileReader::new(&dir.path, 1024 * 1024).unwrap();
        assert!(reader.fetch("MISNAMED-VENDOR-MIB").is_ok());

        // Replace cached file with a symlink pointing outside canonical_root and simulate
        // coarse mtime granularity where the cache still looks valid.
        fs::remove_file(&cached_file).unwrap();
        symlink(&outside_file, &cached_file).unwrap();
        {
            let cur_mtime = reader.current_dir_mtime();
            let mut guard = reader.header_index.write().unwrap();
            if let Some(cached) = guard.as_mut() {
                cached.dir_mtime = cur_mtime;
            }
        }

        let err = reader.fetch("MISNAMED-VENDOR-MIB").unwrap_err();
        assert!(matches!(err, TrishulError::MibNotFound { .. }));
        assert!(reader.header_index.read().unwrap().is_none());
    }

    #[test]
    fn header_index_preserves_deterministic_sorted_order_on_duplicates() {
        let dir = TempDir::new("dup_order");
        let first_content = "-- first\nDUP-TEST-MIB DEFINITIONS ::= BEGIN\nEND\n";
        let second_content = "-- second\nDUP-TEST-MIB DEFINITIONS ::= BEGIN\nEND\n";
        fs::write(dir.path.join("z_second.dat"), second_content).unwrap();
        fs::write(dir.path.join("a_first.dat"), first_content).unwrap();

        let reader = FileReader::new(&dir.path, 1024 * 1024).unwrap();
        let fetched = reader.fetch("DUP-TEST-MIB").unwrap();
        assert_eq!(fetched.content, first_content);
    }
}
