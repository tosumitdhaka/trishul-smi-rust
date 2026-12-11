//! Layer 6: Debounced `(mtime_ns, size)` polling watch mode (`#[cfg(feature = "watch")]`).
//!
//! Tracks the cumulative import closure of local MIB files, adopts newly created
//! MIB files in watched `--mib-dir` directories, debounces bursts of edits, and
//! triggers incremental recompilation with clean shutdown support.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::compiler::MibCompiler;
use crate::error::TrishulError;
use crate::model::CompileResult;
use crate::parser::sniffer::is_mib_file;

/// File state fingerprint used for portable, dependency-free change detection.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FileStamp {
    /// Modification timestamp in nanoseconds since the Unix epoch.
    pub mtime_ns: u128,
    /// File length in bytes.
    pub size: u64,
}

impl FileStamp {
    /// Reads the current `(mtime_ns, size)` stamp for `path`, or `None` if inaccessible/deleted.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        Some(Self {
            mtime_ns,
            size: meta.len(),
        })
    }
}

/// Configuration for [`MibWatcher`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchConfig {
    /// Polling interval between filesystem scans.
    pub poll_interval: Duration,
    /// Quiet period after the last observed change before recompiling.
    pub debounce_window: Duration,
    /// Local `--mib-dir` directories monitored for modifications and newly created MIB files.
    pub watch_dirs: Vec<PathBuf>,
    /// Explicit local MIB file paths to compile and watch.
    pub initial_files: Vec<PathBuf>,
    /// Root module names to compile via the compiler's reader chain.
    pub initial_modules: Vec<String>,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_millis(500),
            debounce_window: Duration::from_millis(300),
            watch_dirs: Vec::new(),
            initial_files: Vec::new(),
            initial_modules: Vec::new(),
        }
    }
}

/// Event emitted for the initial compile (`cycle == 0`) and each debounced incremental recompile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchEvent {
    /// 0 for the initial compile, 1+ for subsequent incremental recompiles.
    pub cycle: usize,
    /// Paths that were modified, created, or deleted since the previous cycle.
    pub changed_paths: Vec<PathBuf>,
    /// Newly discovered MIB files adopted from watched `--mib-dir` directories.
    pub adopted_files: Vec<PathBuf>,
    /// Compilation results for this cycle.
    pub results: Vec<CompileResult>,
}

/// Summary returned when [`MibWatcher::run`] exits cleanly after the stop flag is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchSummary {
    /// Total compile cycles executed (including the initial compile).
    pub cycles: usize,
    /// Number of incremental recompiles triggered after the initial compile.
    pub total_recompiles: usize,
    /// Final cumulative set of tracked local MIB files.
    pub tracked_files: BTreeSet<PathBuf>,
}

/// Debounced polling watcher for incremental MIB recompilation.
#[derive(Debug)]
pub struct MibWatcher {
    compiler: MibCompiler,
    watch_config: WatchConfig,
    tracked_stamps: BTreeMap<PathBuf, FileStamp>,
    explicit_files: BTreeSet<PathBuf>,
    adopted_registry: BTreeSet<PathBuf>,
    cycle: usize,
}

impl MibWatcher {
    /// Creates a new [`MibWatcher`] wrapping `compiler` and `watch_config`.
    #[must_use]
    pub fn new(compiler: MibCompiler, watch_config: WatchConfig) -> Self {
        let explicit_files: BTreeSet<PathBuf> = watch_config
            .initial_files
            .iter()
            .map(|p| canonical_or_original(p))
            .collect();
        Self {
            compiler,
            watch_config,
            tracked_stamps: BTreeMap::new(),
            explicit_files,
            adopted_registry: BTreeSet::new(),
            cycle: 0,
        }
    }

    /// Returns a reference to the current map of tracked local files and their stamps.
    #[must_use]
    pub const fn tracked_files(&self) -> &BTreeMap<PathBuf, FileStamp> {
        &self.tracked_stamps
    }

    /// Runs the initial compilation pass, seeds cumulative closure tracking, and snapshots file stamps.
    ///
    /// # Errors
    ///
    /// Propagates errors from the underlying [`MibCompiler`].
    pub fn run_initial_compile(&mut self) -> Result<WatchEvent, TrishulError> {
        // Pre-discover MIB files in watched directories so they are tracked from cycle 0.
        for dir in &self.watch_config.watch_dirs {
            for path in scan_mib_files_in_dir(dir) {
                let norm = canonical_or_original(&path);
                if let Some(stamp) = FileStamp::from_path(&norm) {
                    self.tracked_stamps.insert(norm.clone(), stamp);
                    if self.watch_config.initial_modules.is_empty()
                        && self.watch_config.initial_files.is_empty()
                    {
                        self.explicit_files.insert(norm);
                    }
                }
            }
        }

        for path in &self.explicit_files {
            if let Some(stamp) = FileStamp::from_path(path) {
                self.tracked_stamps.insert(path.clone(), stamp);
            }
        }

        let results = self.execute_compile()?;
        self.record_closure_sources(&results);

        let event = WatchEvent {
            cycle: 0,
            changed_paths: Vec::new(),
            adopted_files: Vec::new(),
            results,
        };
        self.cycle = 1;
        Ok(event)
    }

    /// Polls tracked files and watched `--mib-dir` directories once for modifications, deletions, or new MIB files.
    ///
    /// Returns `(changed_paths, newly_adopted_paths)`.
    pub fn scan_for_changes(&mut self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let mut changed = Vec::new();
        let mut adopted = Vec::new();

        // 1. Check all currently tracked files for modification or deletion.
        let tracked_keys: Vec<PathBuf> = self.tracked_stamps.keys().cloned().collect();
        for path in tracked_keys {
            if let Some(new_stamp) = FileStamp::from_path(&path) {
                if self.tracked_stamps.get(&path) != Some(&new_stamp) {
                    self.tracked_stamps.insert(path.clone(), new_stamp);
                    changed.push(path);
                }
            } else {
                // File was deleted or became inaccessible; remove cleanly without panicking.
                self.tracked_stamps.remove(&path);
                self.explicit_files.remove(&path);
                self.adopted_registry.remove(&path);
                changed.push(path);
            }
        }

        // 2. Scan watched `--mib-dir` directories for newly created MIB files.
        for dir in &self.watch_config.watch_dirs {
            for candidate in scan_mib_files_in_dir(dir) {
                let norm = canonical_or_original(&candidate);
                if self.tracked_stamps.contains_key(&norm) {
                    continue;
                }
                if let Some(stamp) = FileStamp::from_path(&norm) {
                    self.tracked_stamps.insert(norm.clone(), stamp);
                    self.adopted_registry.insert(norm.clone());
                    adopted.push(norm.clone());
                    changed.push(norm);
                }
            }
        }

        changed.sort();
        changed.dedup();
        adopted.sort();
        adopted.dedup();
        (changed, adopted)
    }

    /// Executes an incremental recompile for the accumulated changes and adopted files.
    ///
    /// # Errors
    ///
    /// Propagates errors from the underlying [`MibCompiler`].
    pub fn recompile(
        &mut self,
        changed_paths: Vec<PathBuf>,
        adopted_files: Vec<PathBuf>,
    ) -> Result<WatchEvent, TrishulError> {
        let results = self.execute_compile()?;
        self.record_closure_sources(&results);

        let cycle = self.cycle;
        self.cycle += 1;

        Ok(WatchEvent {
            cycle,
            changed_paths,
            adopted_files,
            results,
        })
    }

    /// Runs the debounced polling watch loop until `stop` is set to `true`.
    ///
    /// Performs an initial compile (`cycle == 0`), invokes `on_event`, and then polls
    /// every `poll_interval`, coalescing bursts of edits across `debounce_window` before
    /// triggering each incremental recompile.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidConfig`] if `poll_interval` is zero, or propagates
    /// compilation errors from [`MibCompiler`].
    pub fn run<F>(
        &mut self,
        stop: &Arc<AtomicBool>,
        mut on_event: F,
    ) -> Result<WatchSummary, TrishulError>
    where
        F: FnMut(&WatchEvent),
    {
        if self.watch_config.poll_interval.is_zero() {
            return Err(TrishulError::InvalidConfig {
                field: "poll_interval".to_owned(),
                reason: "must be greater than zero".to_owned(),
            });
        }

        let initial = self.run_initial_compile()?;
        on_event(&initial);

        let mut total_recompiles = 0usize;
        let mut pending_changed: BTreeSet<PathBuf> = BTreeSet::new();
        let mut pending_adopted: BTreeSet<PathBuf> = BTreeSet::new();
        let mut pending_since: Option<Instant> = None;

        while !stop.load(Ordering::Acquire) {
            sleep_interruptible(self.watch_config.poll_interval, stop);
            if stop.load(Ordering::Acquire) {
                break;
            }

            let (changed, adopted) = self.scan_for_changes();
            if !changed.is_empty() || !adopted.is_empty() {
                pending_changed.extend(changed);
                pending_adopted.extend(adopted);
                pending_since = Some(Instant::now());
            }

            if let Some(since) = pending_since
                && since.elapsed() >= self.watch_config.debounce_window
            {
                let batch_changed: Vec<PathBuf> =
                    std::mem::take(&mut pending_changed).into_iter().collect();
                let batch_adopted: Vec<PathBuf> =
                    std::mem::take(&mut pending_adopted).into_iter().collect();
                pending_since = None;

                let event = self.recompile(batch_changed, batch_adopted)?;
                total_recompiles += 1;
                on_event(&event);
            }
        }

        Ok(WatchSummary {
            cycles: self.cycle,
            total_recompiles,
            tracked_files: self.tracked_stamps.keys().cloned().collect(),
        })
    }

    fn execute_compile(&self) -> Result<Vec<CompileResult>, TrishulError> {
        let mut all_results = Vec::new();

        if !self.watch_config.initial_modules.is_empty() {
            let mod_results = self
                .compiler
                .compile_modules(&self.watch_config.initial_modules)?;
            all_results.extend(mod_results);
        }

        let mut file_targets: BTreeSet<PathBuf> = BTreeSet::new();
        for p in &self.explicit_files {
            if p.is_file() {
                file_targets.insert(p.clone());
            }
        }
        for p in &self.adopted_registry {
            if p.is_file() {
                file_targets.insert(p.clone());
            }
        }

        if !file_targets.is_empty() {
            let paths: Vec<PathBuf> = file_targets.into_iter().collect();
            let file_results = self.compiler.compile_files(&paths)?;
            all_results.extend(file_results);
        }

        Ok(all_results)
    }

    fn record_closure_sources(&mut self, results: &[CompileResult]) {
        for res in results {
            if let Some(src) = &res.source_path {
                let candidate = PathBuf::from(src);
                if candidate.is_file() {
                    let norm = canonical_or_original(&candidate);
                    if let Some(stamp) = FileStamp::from_path(&norm) {
                        self.tracked_stamps.entry(norm).or_insert(stamp);
                    }
                }
            }
        }
    }
}

fn scan_mib_files_in_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() && is_mib_file(&path).unwrap_or(false) {
            found.push(path);
        }
    }
    found.sort();
    found
}

fn canonical_or_original(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn sleep_interruptible(duration: Duration, stop: &Arc<AtomicBool>) {
    let slice = Duration::from_millis(10);
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        thread::sleep(remaining.min(slice));
    }
}
