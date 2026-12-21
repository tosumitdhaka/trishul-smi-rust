//! Layer 6: High-level [`MibCompiler`] facade orchestrating readers, resolver,
//! JSON IR v1.1 emitter, atomic output writes, and optional sidecars.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::{CompilerConfig, validate_mib_name};
use crate::error::TrishulError;
use crate::model::{CompileResult, CompileStatus, MibModule};
use crate::output::{
    JsonArtifactMetadata, JsonFormatter, JsonModuleArtifactRef, MANIFEST_FILENAME,
    OID_INDEX_FILENAME, atomic_write_file, atomic_write_with, build_manifest_bytes_refs,
    build_oid_index_refs,
};
use crate::parser::lexer::decode_bytes_lossy;
use crate::parser::sniffer::{extract_declared_module_name, is_mib_file};
#[cfg(feature = "zip")]
use crate::reader::ZipReader;
use crate::reader::{
    FetchedMib, FileReader, MibReader, ReaderChain, read_bounded_bytes, sha256_hex,
};
use crate::resolver::MibResolver;

/// In-memory [`MibReader`] backed by preloaded local files (for `compile_files` / `compile_dir`).
struct PreloadedReader<'a> {
    modules: BTreeMap<String, FetchedMib>,
    fallback: &'a ReaderChain,
}

impl MibReader for PreloadedReader<'_> {
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError> {
        validate_mib_name(mib_name)?;
        if let Some(fetched) = self.modules.get(mib_name) {
            return Ok(fetched.clone());
        }
        self.fallback.fetch(mib_name)
    }

    fn source_name(&self) -> &'static str {
        "PreloadedReader"
    }
}

/// High-level MIB compiler orchestrating `ReaderChain` -> `MibResolver` ->
/// `JsonFormatter` -> atomic output writes -> optional `manifest.json` & `oid_index.json` sidecars.
#[derive(Debug)]
pub struct MibCompiler {
    config: CompilerConfig,
    readers: ReaderChain,
}

impl MibCompiler {
    /// Creates a new [`MibCompiler`] with the given [`CompilerConfig`] and an empty [`ReaderChain`].
    #[must_use]
    pub fn new(config: CompilerConfig) -> Self {
        Self {
            config,
            readers: ReaderChain::new(),
        }
    }

    /// Returns a reference to the active [`CompilerConfig`].
    #[must_use]
    pub const fn config(&self) -> &CompilerConfig {
        &self.config
    }

    /// Appends a [`MibReader`] to the compiler's fallback reader chain.
    #[must_use]
    pub fn add_reader<R: MibReader + 'static>(mut self, reader: R) -> Self {
        self.readers.push(reader);
        self
    }

    /// Appends a boxed [`MibReader`] to the compiler's fallback reader chain.
    #[must_use]
    pub fn add_reader_boxed(mut self, reader: Box<dyn MibReader>) -> Self {
        self.readers.push_boxed(reader);
        self
    }

    /// Replaces the compiler's [`ReaderChain`].
    #[must_use]
    pub fn with_reader_chain(mut self, readers: ReaderChain) -> Self {
        self.readers = readers;
        self
    }

    /// Appends a local directory [`FileReader`] using `config.max_mib_size`.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidConfig`] or [`TrishulError::Writer`] if the
    /// directory is invalid or inaccessible.
    pub fn add_mib_dir(mut self, dir: impl Into<PathBuf>) -> Result<Self, TrishulError> {
        let reader = FileReader::new(dir, self.config.max_mib_size)?;
        self.readers.push(reader);
        Ok(self)
    }

    /// Appends a `.zip` archive [`ZipReader`] using `config.max_mib_size`.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidConfig`] or [`TrishulError::Writer`] if the
    /// archive cannot be opened.
    #[cfg(feature = "zip")]
    pub fn add_mib_zip(mut self, path: impl Into<PathBuf>) -> Result<Self, TrishulError> {
        let reader = ZipReader::new(path, self.config.max_mib_size)?;
        self.readers.push(reader);
        Ok(self)
    }

    /// Compiles one or more MIB modules by name (plus their transitive `IMPORTS` closure).
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidConfig`] on invalid config/formats,
    /// [`TrishulError::InvalidMibName`] if any requested module name is invalid,
    /// [`TrishulError::CodeGen`] on serialization failure, or [`TrishulError::Writer`]
    /// on output directory / file write errors.
    pub fn compile_modules(
        &self,
        mib_names: &[String],
    ) -> Result<Vec<CompileResult>, TrishulError> {
        self.validate_compiler_config()?;
        let roots: Vec<&str> = mib_names.iter().map(String::as_str).collect();
        for &name in &roots {
            validate_mib_name(name)?;
        }
        self.compile_with_reader(&self.readers, &roots)
    }

    /// Compiles explicit local MIB files directly.
    ///
    /// Unlike [`Self::compile_modules`], filesystem paths are read directly and
    /// [`validate_mib_name`] is applied to the declared `<Name>` parsed from
    /// `DEFINITIONS ::= BEGIN`, not to the filesystem path.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidConfig`] on invalid config/formats,
    /// [`TrishulError::CodeGen`] on serialization failure, or [`TrishulError::Writer`]
    /// on output write failure.
    pub fn compile_files(&self, paths: &[PathBuf]) -> Result<Vec<CompileResult>, TrishulError> {
        self.validate_compiler_config()?;

        let mut preloaded: BTreeMap<String, FetchedMib> = BTreeMap::new();
        let mut root_names: Vec<String> = Vec::new();
        let mut early_failures: Vec<CompileResult> = Vec::new();
        let mut duplicate_warnings: BTreeMap<String, Vec<String>> = BTreeMap::new();

        for path in paths {
            match self.read_local_file(path) {
                Ok((declared_name, fetched)) => {
                    if let Some(prev) = preloaded.get(&declared_name) {
                        duplicate_warnings
                            .entry(declared_name.clone())
                            .or_default()
                            .push(format!(
                                "duplicate module '{declared_name}': '{}' overrides '{}'",
                                fetched.origin, prev.origin
                            ));
                    } else {
                        root_names.push(declared_name.clone());
                    }
                    preloaded.insert(declared_name, fetched);
                }
                Err(err) => {
                    let fallback_name = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("unknown")
                        .to_owned();
                    early_failures.push(CompileResult {
                        name: fallback_name,
                        status: CompileStatus::Failed,
                        output_paths: Vec::new(),
                        warnings: Vec::new(),
                        error: Some(err.to_string()),
                        is_dependency: false,
                        missing_dependencies: Vec::new(),
                        source_path: Some(path.display().to_string()),
                    });
                }
            }
        }

        let mut results = if root_names.is_empty() {
            Vec::new()
        } else {
            let combined = PreloadedReader {
                modules: preloaded,
                fallback: &self.readers,
            };
            let root_refs: Vec<&str> = root_names.iter().map(String::as_str).collect();
            self.compile_with_reader(&combined, &root_refs)?
        };

        if !duplicate_warnings.is_empty() {
            for res in &mut results {
                if let Some(warns) = duplicate_warnings.remove(&res.name) {
                    res.warnings.extend(warns);
                    res.warnings.sort();
                    res.warnings.dedup();
                }
            }
        }

        results.extend(early_failures);
        Ok(results)
    }

    /// Scans `dir` for MIB files (using zero-parse header sniffing) and compiles them.
    ///
    /// Non-MIB files in `dir` are ignored. Declared `<Name>` values are validated
    /// with [`validate_mib_name`].
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::Writer`] if `dir` cannot be read, or propagates
    /// errors from [`Self::compile_files`].
    pub fn compile_dir(&self, dir: &Path) -> Result<Vec<CompileResult>, TrishulError> {
        self.validate_compiler_config()?;

        let entries = fs::read_dir(dir).map_err(|err| TrishulError::Writer {
            module: dir.display().to_string(),
            path: dir.to_path_buf(),
            source: Arc::new(err),
        })?;

        let mut mib_paths: Vec<PathBuf> = Vec::new();
        for entry_res in entries {
            let entry = entry_res.map_err(|err| TrishulError::Writer {
                module: dir.display().to_string(),
                path: dir.to_path_buf(),
                source: Arc::new(err),
            })?;
            let path = entry.path();
            if path.is_file() && is_mib_file(&path).unwrap_or(false) {
                mib_paths.push(path);
            }
        }
        mib_paths.sort();

        self.compile_files(&mib_paths)
    }

    fn validate_compiler_config(&self) -> Result<(), TrishulError> {
        self.config.validate()?;
        let has_json = self
            .config
            .formats
            .iter()
            .any(|f| f.eq_ignore_ascii_case("json"));
        for fmt in &self.config.formats {
            if !fmt.eq_ignore_ascii_case("json") {
                return Err(TrishulError::InvalidConfig {
                    field: "formats".to_owned(),
                    reason: format!("unsupported output format '{fmt}' (supported: json)"),
                });
            }
        }
        if (self.config.emit_manifest || self.config.emit_oid_index) && !has_json {
            return Err(TrishulError::InvalidConfig {
                field: "formats".to_owned(),
                reason: "emit_manifest and emit_oid_index require the 'json' output format"
                    .to_owned(),
            });
        }
        Ok(())
    }

    fn read_local_file(&self, path: &Path) -> Result<(String, FetchedMib), TrishulError> {
        let display_name = path.display().to_string();
        let file = File::open(path).map_err(|err| TrishulError::Writer {
            module: display_name.clone(),
            path: path.to_path_buf(),
            source: Arc::new(err),
        })?;

        let raw_bytes = read_bounded_bytes(file, self.config.max_mib_size)
            .map_err(|err| TrishulError::Writer {
                module: display_name.clone(),
                path: path.to_path_buf(),
                source: Arc::new(err),
            })?
            .ok_or_else(|| TrishulError::MibSizeLimit {
                name: display_name.clone(),
                limit_bytes: self.config.max_mib_size as u64,
                actual_bytes: None,
            })?;

        let content = decode_bytes_lossy(&raw_bytes).into_owned();
        let fingerprint = sha256_hex(content.as_bytes());
        let declared_name =
            extract_declared_module_name(&content).ok_or_else(|| TrishulError::Parse {
                module: None,
                line: 1,
                column: 1,
                token: String::new(),
                expected: vec!["<ModuleName> DEFINITIONS ::= BEGIN".to_owned()],
                hint: Some("File does not contain a valid SMI module header".to_owned()),
                excerpt: String::new(),
            })?;

        validate_mib_name(&declared_name)?;

        let fetched = FetchedMib {
            content,
            source_path: Some(path.to_path_buf()),
            origin: display_name,
            declared_name: Some(declared_name.clone()),
            fingerprint,
            is_local_file: true,
        };
        Ok((declared_name, fetched))
    }

    #[allow(clippy::too_many_lines)]
    fn compile_with_reader(
        &self,
        reader: &dyn MibReader,
        roots: &[&str],
    ) -> Result<Vec<CompileResult>, TrishulError> {
        let resolver = MibResolver::new(reader, &self.config);
        let resolution = resolver.resolve(roots)?;

        let metadata = JsonArtifactMetadata::new(self.config.reproducible);
        let formatter = JsonFormatter::new(!self.config.no_texts, self.config.reproducible)
            .with_metadata(metadata.clone())
            .with_closure(&resolution.context)
            .with_permissive(self.config.permissive);

        let emit_json = self
            .config
            .formats
            .iter()
            .any(|f| f.eq_ignore_ascii_case("json"));

        if !self.config.dry_run {
            fs::create_dir_all(&self.config.output_dir).map_err(|err| TrishulError::Writer {
                module: "output_dir".to_owned(),
                path: self.config.output_dir.clone(),
                source: Arc::new(err),
            })?;
        }

        let requested_set: BTreeSet<&str> = roots.iter().copied().collect();
        let explicit_declared: BTreeSet<&str> = resolution
            .context
            .aliases
            .iter()
            .filter(|(req, _)| requested_set.contains(req.as_str()))
            .map(|(_, decl)| decl.as_str())
            .collect();
        let missing_set: BTreeSet<&str> = resolution.missing.iter().map(String::as_str).collect();

        // Emit modules in deterministic topological order (plus any stragglers in BTreeMap order).
        let mut emit_order: Vec<String> = Vec::with_capacity(resolution.context.modules.len());
        let mut seen_order: BTreeSet<String> = BTreeSet::new();
        for name in &resolution.topo.ordered {
            if resolution.context.modules.contains_key(name) && seen_order.insert(name.clone()) {
                emit_order.push(name.clone());
            }
        }
        for name in resolution.context.modules.keys() {
            if seen_order.insert(name.clone()) {
                emit_order.push(name.clone());
            }
        }

        let need_sidecars =
            !self.config.dry_run && (self.config.emit_manifest || self.config.emit_oid_index);
        let mut results: Vec<CompileResult> = Vec::new();
        let mut emitted_sidecar_entries: Vec<(String, &MibModule)> = Vec::new();

        for mod_name in emit_order {
            let Some(module) = resolution.context.modules.get(&mod_name) else {
                continue;
            };
            validate_mib_name(&module.name)?;

            let mut output_paths = Vec::new();
            if emit_json {
                let filename = format!("{}{}", module.name, JsonFormatter::FILE_SUFFIX);
                let out_path = self.config.output_dir.join(&filename);
                if self.config.dry_run {
                    formatter.format_to_writer(module, io::sink(), None)?;
                } else {
                    atomic_write_with(&module.name, &out_path, |writer| {
                        formatter.format_to_writer(module, writer, Some(&out_path))
                    })?;
                }
                output_paths.push(out_path);
                if need_sidecars {
                    emitted_sidecar_entries.push((filename, module));
                }
            }

            let is_explicit = requested_set.contains(module.name.as_str())
                || explicit_declared.contains(module.name.as_str());
            let status = if resolution.cached_modules.contains(&module.name) {
                CompileStatus::Cached
            } else {
                CompileStatus::Compiled
            };

            let mut warnings: Vec<String> = module
                .parser_warnings
                .iter()
                .chain(module.warnings.iter())
                .cloned()
                .collect();
            warnings.sort();
            warnings.dedup();

            let missing_deps: Vec<String> = module
                .imports
                .keys()
                .filter(|imp| missing_set.contains(imp.as_str()))
                .cloned()
                .collect();

            results.push(CompileResult {
                name: module.name.clone(),
                status,
                output_paths,
                warnings,
                error: None,
                is_dependency: !is_explicit,
                missing_dependencies: missing_deps,
                source_path: resolution.source_paths.get(&module.name).cloned(),
            });
        }

        for (mod_name, err) in &resolution.errors {
            let is_explicit = requested_set.contains(mod_name.as_str());
            results.push(CompileResult {
                name: mod_name.clone(),
                status: CompileStatus::Failed,
                output_paths: Vec::new(),
                warnings: Vec::new(),
                error: Some(err.to_string()),
                is_dependency: !is_explicit,
                missing_dependencies: Vec::new(),
                source_path: None,
            });
        }

        for mod_name in &resolution.missing {
            let is_explicit = requested_set.contains(mod_name.as_str());
            results.push(CompileResult {
                name: mod_name.clone(),
                status: CompileStatus::Missing,
                output_paths: Vec::new(),
                warnings: Vec::new(),
                error: None,
                is_dependency: !is_explicit,
                missing_dependencies: Vec::new(),
                source_path: None,
            });
        }

        // Write optional sidecars when not in dry_run and at least one JSON module was emitted.
        if need_sidecars && !emitted_sidecar_entries.is_empty() {
            let emitted_refs: Vec<JsonModuleArtifactRef<'_>> = emitted_sidecar_entries
                .iter()
                .map(|(file, module)| JsonModuleArtifactRef {
                    module: module.name.as_str(),
                    file: file.as_str(),
                    module_data: module,
                })
                .collect();

            if self.config.emit_oid_index {
                let oid_index = build_oid_index_refs(&metadata, &emitted_refs)?;
                let oid_index_path = self.config.output_dir.join(OID_INDEX_FILENAME);
                atomic_write_file(OID_INDEX_FILENAME, &oid_index_path, &oid_index.bytes)?;
                if !oid_index.warnings.is_empty()
                    && let Some(first_res) = results.first_mut()
                {
                    first_res.warnings.extend(oid_index.warnings);
                }
            }

            if self.config.emit_manifest {
                let oid_index_ref = self.config.emit_oid_index.then_some(OID_INDEX_FILENAME);
                let manifest_bytes = build_manifest_bytes_refs(
                    &metadata,
                    &emitted_refs,
                    oid_index_ref,
                    self.config.permissive,
                )?;
                let manifest_path = self.config.output_dir.join(MANIFEST_FILENAME);
                atomic_write_file(MANIFEST_FILENAME, &manifest_path, &manifest_bytes)?;
            }
        }

        Ok(results)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn compile_files_warns_on_duplicate_module_name() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("tsmi_dup_mod_{stamp}"));
        fs::create_dir_all(&dir).unwrap();
        let first = dir.join("first.mib");
        let second = dir.join("second.mib");
        let body = "DUP-TEST-MIB DEFINITIONS ::= BEGIN\nEND\n";
        fs::write(&first, body).unwrap();
        fs::write(&second, body).unwrap();

        let config = CompilerConfig {
            dry_run: true,
            cache_dir: None,
            ..CompilerConfig::default()
        };
        let compiler = MibCompiler::new(config);
        let results = compiler.compile_files(&[first, second]).unwrap();
        let _ = fs::remove_dir_all(&dir);

        let dup = results.iter().find(|r| r.name == "DUP-TEST-MIB").unwrap();
        assert!(
            dup.warnings
                .iter()
                .any(|w| w.contains("duplicate module 'DUP-TEST-MIB'")),
            "expected duplicate module warning, got: {:?}",
            dup.warnings
        );
    }
}
