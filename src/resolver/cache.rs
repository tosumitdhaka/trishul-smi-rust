//! Layer 4: Disk cache for compiled MIB modules (`JSON` + optional `postcard` binary cache).
//!
//! Layout: `{cache_dir}/compiled-rust/{name}.json` (and `{name}.bin` when `binary-cache` is enabled).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::validate_mib_name;
use crate::constants::CACHE_SCHEMA_VERSION;
use crate::error::TrishulError;
use crate::model::{CompileMode, MibModule};

/// Magic header for optional `postcard` binary cache files (`"TSMIBIN\0"`).
#[cfg(feature = "binary-cache")]
const BINARY_CACHE_MAGIC: &[u8; 8] = b"TSMIBIN\0";

/// Seconds in a day for TTL expiration checks.
const SECS_PER_DAY: u64 = 86_400;

/// Maximum rename retry attempts on Windows transient `PermissionDenied` sharing violations.
const MAX_RENAME_RETRIES: u32 = 5;

/// Global monotonic counter for collision-free temp filenames across threads.
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Serialized cache entry stored on disk.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEntry {
    /// Cache format version (`CACHE_SCHEMA_VERSION == 3`).
    pub cache_schema_version: u32,
    /// Lowercase SHA-256 hex digest of the raw MIB source bytes.
    pub source_fingerprint: String,
    /// Parser mode used to compile this module.
    pub compile_mode: CompileMode,
    /// Whether `DESCRIPTION` / metadata texts were retained.
    pub include_texts: bool,
    /// UTC Unix timestamp (seconds) when this entry was written.
    pub cached_at_epoch_secs: u64,
    /// Cached parsed MIB module.
    pub module: MibModule,
}

/// Disk-backed cache for parsed [`MibModule`]s under `{cache_dir}/compiled-rust/`.
#[derive(Clone, Debug)]
pub struct MibCache {
    root: PathBuf,
    ttl_days: u64,
}

impl MibCache {
    /// Creates a new [`MibCache`] rooted at `cache_dir` with `ttl_days` expiration (`0` = never expire).
    #[must_use]
    pub fn new(cache_dir: impl Into<PathBuf>, ttl_days: u64) -> Self {
        Self {
            root: cache_dir.into(),
            ttl_days,
        }
    }

    /// Returns the `{cache_dir}/compiled-rust` directory path.
    #[must_use]
    pub fn compiled_dir(&self) -> PathBuf {
        self.root.join("compiled-rust")
    }

    // The owner-selected root may be a link; the producer namespace beneath it must
    // be a real directory. This is a cooperative cache, not a boundary against a
    // process concurrently replacing directories it owns.
    fn check_namespace(&self) -> Result<bool, TrishulError> {
        let dir = self.compiled_dir();
        let io_error = |err: std::io::Error| TrishulError::MibCache {
            path: dir.clone(),
            message: format!("cannot inspect producer cache directory: {err}"),
        };
        let meta = match fs::symlink_metadata(&dir) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(io_error(err)),
        };
        if !meta.is_dir() || is_redirected(&meta) {
            return Err(TrishulError::MibCache {
                path: dir,
                message: "producer cache must be a real directory".into(),
            });
        }
        Ok(true)
    }

    /// Returns the validated JSON cache file path for `name`.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidMibName`] if `name` fails security validation.
    pub fn json_path(&self, name: &str) -> Result<PathBuf, TrishulError> {
        validate_mib_name(name)?;
        Ok(self.compiled_dir().join(format!("{name}.json")))
    }

    /// Returns the validated `postcard` binary cache file path for `name`.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidMibName`] if `name` fails security validation.
    #[cfg(feature = "binary-cache")]
    pub fn bin_path(&self, name: &str) -> Result<PathBuf, TrishulError> {
        validate_mib_name(name)?;
        Ok(self.compiled_dir().join(format!("{name}.bin")))
    }

    /// Looks up a cached module, verifying schema version, SHA-256 `source_fingerprint`,
    /// `compile_mode`, `include_texts`, and TTL expiration.
    ///
    /// Returns `Ok(None)` on cache miss, mismatch, expiry, or corrupt cache payload.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidMibName`] for an invalid key, or
    /// [`TrishulError::MibCache`] if the producer directory or entry is
    /// redirected, not the expected file kind, or cannot be inspected.
    /// The resolver treats cache errors as misses; this direct API reports them.
    pub fn get(
        &self,
        name: &str,
        expected_fingerprint: &str,
        compile_mode: CompileMode,
        include_texts: bool,
    ) -> Result<Option<MibModule>, TrishulError> {
        self.read_matching(
            name,
            Some(expected_fingerprint),
            compile_mode,
            include_texts,
        )
    }

    /// Looks up a cached module for offline fallback when a reader returns [`TrishulError::MibNotFound`].
    ///
    /// Skips fingerprint verification (since no live source was fetched), while still
    /// enforcing schema version, `compile_mode`, `include_texts`, and TTL expiration.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidMibName`] for an invalid key, or
    /// [`TrishulError::MibCache`] if the producer directory or entry is
    /// redirected, not the expected file kind, or cannot be inspected.
    /// A resolver without source treats such an error as a cache miss.
    pub fn get_offline_fallback(
        &self,
        name: &str,
        compile_mode: CompileMode,
        include_texts: bool,
    ) -> Result<Option<MibModule>, TrishulError> {
        self.read_matching(name, None, compile_mode, include_texts)
    }

    /// Stores `module` in the disk cache using atomic temp-file + rename replacement.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidMibName`] if `name` fails validation, or
    /// [`TrishulError::MibCache`] on serialization or filesystem failure.
    pub fn put(
        &self,
        name: &str,
        module: &MibModule,
        source_fingerprint: &str,
        compile_mode: CompileMode,
        include_texts: bool,
    ) -> Result<(), TrishulError> {
        self.put_with_timestamp(
            name,
            module,
            source_fingerprint,
            compile_mode,
            include_texts,
            current_epoch_secs(),
        )
    }

    /// Stores `module` in the disk cache with an explicit UTC timestamp (useful for testing).
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidMibName`] or [`TrishulError::MibCache`].
    pub fn put_with_timestamp(
        &self,
        name: &str,
        module: &MibModule,
        source_fingerprint: &str,
        compile_mode: CompileMode,
        include_texts: bool,
        cached_at_epoch_secs: u64,
    ) -> Result<(), TrishulError> {
        let json_target = self.json_path(name)?;
        let dir = self.compiled_dir();
        if !self.check_namespace()? {
            fs::create_dir_all(&dir).map_err(|err| TrishulError::MibCache {
                path: dir.clone(),
                message: format!("failed to create cache directory: {err}"),
            })?;
            // A concurrent producer may have created the directory first.
            self.check_namespace()?;
        }

        check_regular_entry(&json_target)?;
        #[cfg(feature = "binary-cache")]
        check_regular_entry(&self.bin_path(name)?)?;

        let entry = CacheEntry {
            cache_schema_version: CACHE_SCHEMA_VERSION,
            source_fingerprint: source_fingerprint.to_owned(),
            compile_mode,
            include_texts,
            cached_at_epoch_secs,
            module: module.clone(),
        };

        let json_bytes =
            serde_json::to_vec_pretty(&entry).map_err(|err| TrishulError::MibCache {
                path: json_target.clone(),
                message: format!("failed to serialize JSON cache entry: {err}"),
            })?;
        atomic_write(&json_target, &json_bytes)?;

        #[cfg(feature = "binary-cache")]
        {
            let bin_target = self.bin_path(name)?;
            let bin_bytes = encode_binary_entry(&entry, &bin_target)?;
            atomic_write(&bin_target, &bin_bytes)?;
        }

        Ok(())
    }

    fn read_matching(
        &self,
        name: &str,
        fingerprint: Option<&str>,
        mode: CompileMode,
        texts: bool,
    ) -> Result<Option<MibModule>, TrishulError> {
        validate_mib_name(name)?;
        if !self.check_namespace()? {
            return Ok(None);
        }
        #[cfg(feature = "binary-cache")]
        {
            let bin_target = self.bin_path(name)?;
            if check_regular_entry(&bin_target)?
                && let Ok(bytes) = fs::read(&bin_target)
                && let Some(entry) = decode_binary_entry(&bytes)
                && self.is_entry_valid(&entry, fingerprint, mode, texts)
            {
                return Ok(Some(entry.module));
            }
        }

        let json_target = self.json_path(name)?;
        if !check_regular_entry(&json_target)? {
            return Ok(None);
        }
        let Ok(bytes) = fs::read(&json_target) else {
            return Ok(None);
        };
        Ok(serde_json::from_slice::<CacheEntry>(&bytes)
            .ok()
            .filter(|entry| self.is_entry_valid(entry, fingerprint, mode, texts))
            .map(|entry| entry.module))
    }

    fn is_entry_valid(
        &self,
        entry: &CacheEntry,
        expected_fingerprint: Option<&str>,
        compile_mode: CompileMode,
        include_texts: bool,
    ) -> bool {
        if entry.cache_schema_version != CACHE_SCHEMA_VERSION
            || validate_mib_name(&entry.module.name).is_err()
        {
            return false;
        }
        if entry.compile_mode != compile_mode || entry.include_texts != include_texts {
            return false;
        }
        if let Some(fp) = expected_fingerprint
            && entry.source_fingerprint != fp
        {
            return false;
        }
        !self.is_expired(entry.cached_at_epoch_secs)
    }

    fn is_expired(&self, cached_at_epoch_secs: u64) -> bool {
        if self.ttl_days == 0 {
            return false;
        }
        let max_age_secs = self.ttl_days.saturating_mul(SECS_PER_DAY);
        current_epoch_secs().saturating_sub(cached_at_epoch_secs) > max_age_secs
    }
}

// Reject special files/links before reading or replacing producer-owned entries.
fn check_regular_entry(path: &Path) -> Result<bool, TrishulError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_redirected(&meta) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Ok(_) => Err(TrishulError::MibCache {
            path: path.to_owned(),
            message: "cache entry must be a regular file".into(),
        }),
        Err(err) => Err(TrishulError::MibCache {
            path: path.to_owned(),
            message: format!("cannot inspect cache entry: {err}"),
        }),
    }
}

#[cfg(windows)]
fn is_redirected(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_REPARSE_POINT, including junctions and directory symlinks.
    meta.file_attributes() & 0x0400 != 0
}

#[cfg(not(windows))]
fn is_redirected(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

#[cfg(feature = "binary-cache")]
fn encode_binary_entry(entry: &CacheEntry, target: &Path) -> Result<Vec<u8>, TrishulError> {
    let payload = postcard::to_allocvec(entry).map_err(|err| TrishulError::MibCache {
        path: target.to_path_buf(),
        message: format!("failed to serialize postcard binary cache: {err}"),
    })?;
    let mut out = Vec::with_capacity(BINARY_CACHE_MAGIC.len() + 4 + payload.len());
    out.extend_from_slice(BINARY_CACHE_MAGIC);
    out.extend_from_slice(&CACHE_SCHEMA_VERSION.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

#[cfg(feature = "binary-cache")]
fn decode_binary_entry(bytes: &[u8]) -> Option<CacheEntry> {
    let header_len = BINARY_CACHE_MAGIC.len() + 4;
    if bytes.len() < header_len {
        return None;
    }
    if &bytes[..BINARY_CACHE_MAGIC.len()] != BINARY_CACHE_MAGIC {
        return None;
    }
    let version_bytes: [u8; 4] = bytes[BINARY_CACHE_MAGIC.len()..header_len]
        .try_into()
        .ok()?;
    let version = u32::from_le_bytes(version_bytes);
    if version != CACHE_SCHEMA_VERSION {
        return None;
    }
    postcard::from_bytes::<CacheEntry>(&bytes[header_len..]).ok()
}

/// Atomically writes `bytes` to `target` via a same-directory temp file and rename,
/// retrying on Windows transient `PermissionDenied` errors.
fn atomic_write(target: &Path, bytes: &[u8]) -> Result<(), TrishulError> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_stem = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("cache");
    let tmp_path = parent.join(format!(".{file_stem}.{pid}.{seq}.tmp"));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.flush()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(TrishulError::MibCache {
            path: target.to_path_buf(),
            message: format!("failed to write temporary cache file: {err}"),
        });
    }

    let mut last_err = None;
    for attempt in 0..MAX_RENAME_RETRIES {
        match fs::rename(&tmp_path, target) {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                last_err = Some(err);
                std::thread::sleep(Duration::from_millis(5 * u64::from(attempt + 1)));
            }
            Err(err) => {
                last_err = Some(err);
                break;
            }
        }
    }

    let _ = fs::remove_file(&tmp_path);
    let msg = last_err.map_or_else(|| "unknown rename error".to_owned(), |e| e.to_string());
    Err(TrishulError::MibCache {
        path: target.to_path_buf(),
        message: format!("failed to atomically replace cache file: {msg}"),
    })
}

fn current_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "trishul_cache_test_{tag}_{}_{id}",
                std::process::id()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn cache_rejects_path_traversal_names() {
        let dir = TempDir::new("cache");
        let cache = MibCache::new(dir.path(), 7);
        assert!(matches!(
            cache.json_path("../evil"),
            Err(TrishulError::InvalidMibName { .. })
        ));
    }

    #[test]
    fn cache_hit_miss_fingerprint_and_ttl() {
        let dir = TempDir::new("cache");
        let cache = MibCache::new(dir.path(), 1);
        let module = MibModule {
            name: "TEST-MIB".to_owned(),
            ..Default::default()
        };

        cache
            .put("TEST-MIB", &module, "fp-1", CompileMode::Strict, true)
            .unwrap();

        // Hit
        let hit = cache
            .get("TEST-MIB", "fp-1", CompileMode::Strict, true)
            .unwrap();
        assert_eq!(hit.as_ref().map(|m| m.name.as_str()), Some("TEST-MIB"));

        // Fingerprint mismatch
        assert!(
            cache
                .get("TEST-MIB", "fp-2", CompileMode::Strict, true)
                .unwrap()
                .is_none()
        );

        // Compile mode mismatch
        assert!(
            cache
                .get("TEST-MIB", "fp-1", CompileMode::Permissive, true)
                .unwrap()
                .is_none()
        );

        // Expired entry (timestamp = 1)
        cache
            .put_with_timestamp("OLD-MIB", &module, "fp-old", CompileMode::Strict, true, 1)
            .unwrap();
        assert!(
            cache
                .get("OLD-MIB", "fp-old", CompileMode::Strict, true)
                .unwrap()
                .is_none()
        );
    }

    #[cfg(feature = "binary-cache")]
    #[test]
    fn binary_cache_magic_and_version_checked() {
        let dir = TempDir::new("cache");
        let cache = MibCache::new(dir.path(), 7);
        let module = MibModule {
            name: "BIN-MIB".to_owned(),
            ..Default::default()
        };
        cache
            .put("BIN-MIB", &module, "fp-bin", CompileMode::Strict, true)
            .unwrap();

        let bin_path = cache.bin_path("BIN-MIB").unwrap();
        assert!(bin_path.exists());
        let bytes = fs::read(&bin_path).unwrap();
        assert_eq!(&bytes[..8], b"TSMIBIN\0");

        // Remove JSON so only .bin is tested
        let json_path = cache.json_path("BIN-MIB").unwrap();
        fs::remove_file(&json_path).unwrap();

        let hit = cache
            .get("BIN-MIB", "fp-bin", CompileMode::Strict, true)
            .unwrap();
        assert_eq!(hit.as_ref().map(|m| m.name.as_str()), Some("BIN-MIB"));
    }

    #[cfg(feature = "binary-cache")]
    #[test]
    fn corrupt_and_truncated_binary_cache_falls_back_cleanly() {
        let dir = TempDir::new("corrupt_bin");
        let cache = MibCache::new(dir.path(), 7);
        let module = MibModule {
            name: "CORRUPT-MIB".to_owned(),
            ..Default::default()
        };
        cache
            .put(
                "CORRUPT-MIB",
                &module,
                "fp-corrupt",
                CompileMode::Strict,
                true,
            )
            .unwrap();

        let bin_path = cache.bin_path("CORRUPT-MIB").unwrap();

        // 1. Truncated header falls back cleanly to JSON cache.
        fs::write(&bin_path, b"TSMI").unwrap();
        let hit = cache
            .get("CORRUPT-MIB", "fp-corrupt", CompileMode::Strict, true)
            .unwrap();
        assert_eq!(hit.as_ref().map(|m| m.name.as_str()), Some("CORRUPT-MIB"));

        // 2. Valid magic + version but corrupt postcard payload falls back cleanly.
        let mut bad_payload = Vec::new();
        bad_payload.extend_from_slice(BINARY_CACHE_MAGIC);
        bad_payload.extend_from_slice(&CACHE_SCHEMA_VERSION.to_le_bytes());
        bad_payload.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0x01]);
        fs::write(&bin_path, &bad_payload).unwrap();
        let hit2 = cache
            .get("CORRUPT-MIB", "fp-corrupt", CompileMode::Strict, true)
            .unwrap();
        assert_eq!(hit2.as_ref().map(|m| m.name.as_str()), Some("CORRUPT-MIB"));

        // 3. When JSON is also removed, corrupt .bin returns Ok(None) without panicking.
        fs::remove_file(cache.json_path("CORRUPT-MIB").unwrap()).unwrap();
        let miss = cache
            .get("CORRUPT-MIB", "fp-corrupt", CompileMode::Strict, true)
            .unwrap();
        assert!(miss.is_none());
    }
}
