//! PyO3 Python bindings for `trishul-smi`, the pure-Rust SMIv1/SMIv2 MIB
//! compiler, validator, and linter.

use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

use trishul_smi::{
    CompileMode, CompileStatus, CompilerConfig, FileReader, LintConfig, LintProfile, LintReport,
    MibCompiler, MibResolver, ReaderChain, TrishulError, ZipReader, get_producer_version,
    lint_module,
};

fn trishul_err_to_py(err: TrishulError) -> PyErr {
    match err {
        TrishulError::InvalidConfig { .. }
        | TrishulError::InvalidMibName { .. }
        | TrishulError::InvalidUrl { .. }
        | TrishulError::Parse { .. }
        | TrishulError::MibNotFound { .. }
        | TrishulError::MibSizeLimit { .. }
        | TrishulError::CircularDependency { .. } => PyValueError::new_err(err.to_string()),
        _ => PyRuntimeError::new_err(err.to_string()),
    }
}

const fn compile_status_str(status: CompileStatus) -> &'static str {
    match status {
        CompileStatus::Compiled => "compiled",
        CompileStatus::Cached => "cached",
        CompileStatus::Failed => "failed",
        CompileStatus::Missing => "missing",
    }
}

fn build_reader_chain(
    mib_dirs: &[String],
    max_mib_size: usize,
) -> Result<ReaderChain, TrishulError> {
    let mut readers = ReaderChain::new();
    for dir in mib_dirs {
        let path = PathBuf::from(dir);
        let is_zip = path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
        if is_zip {
            readers.push(ZipReader::new(path, max_mib_size)?);
        } else {
            readers.push(FileReader::new(path, max_mib_size)?);
        }
    }
    Ok(readers)
}

/// Returns the `trishul-smi` producer version string (e.g. `"trishul-smi/0.1.0"`).
#[pyfunction]
fn version() -> String {
    get_producer_version()
}

/// Compiles one or more MIB modules (plus their transitive `IMPORTS` closure)
/// to JSON IR Schema 1.1 artifacts.
#[pyfunction]
#[pyo3(signature = (
    mib_names,
    mib_dirs,
    output_dir = "./mibs-output",
    no_texts = false,
    reproducible = false,
    permissive = false,
    dry_run = false,
    emit_manifest = false,
    emit_oid_index = false,
    cache_dir = None,
    jobs = None,
))]
#[allow(clippy::too_many_arguments)]
fn compile_modules<'py>(
    py: Python<'py>,
    mib_names: Vec<String>,
    mib_dirs: Vec<String>,
    output_dir: &str,
    no_texts: bool,
    reproducible: bool,
    permissive: bool,
    dry_run: bool,
    emit_manifest: bool,
    emit_oid_index: bool,
    cache_dir: Option<String>,
    jobs: Option<usize>,
) -> PyResult<Bound<'py, PyList>> {
    let output_path = PathBuf::from(output_dir);
    let results = py
        .allow_threads(move || {
            let config = CompilerConfig {
                output_dir: output_path,
                no_texts,
                reproducible,
                permissive,
                dry_run,
                emit_manifest,
                emit_oid_index,
                cache_dir: cache_dir.filter(|s| !s.is_empty()).map(PathBuf::from),
                jobs,
                ..CompilerConfig::default()
            };
            config.validate()?;
            let readers = build_reader_chain(&mib_dirs, config.max_mib_size)?;
            let compiler = MibCompiler::new(config).with_reader_chain(readers);
            compiler.compile_modules(&mib_names)
        })
        .map_err(trishul_err_to_py)?;

    let py_list = PyList::empty(py);
    for res in results {
        let dict = PyDict::new(py);
        dict.set_item("name", res.name)?;
        dict.set_item("status", compile_status_str(res.status))?;
        dict.set_item("is_dependency", res.is_dependency)?;
        let first_output = res.output_paths.first().map(|p| p.display().to_string());
        dict.set_item("output_path", first_output)?;
        dict.set_item("error", res.error)?;
        dict.set_item("warnings", res.warnings)?;
        py_list.append(dict)?;
    }

    Ok(py_list)
}

/// Resolves the transitive `IMPORTS` closure and OIDs for one or more MIB modules
/// without emitting JSON output files.
#[pyfunction]
#[pyo3(signature = (mib_names, mib_dirs, permissive = false, jobs = None))]
fn resolve_modules<'py>(
    py: Python<'py>,
    mib_names: Vec<String>,
    mib_dirs: Vec<String>,
    permissive: bool,
    jobs: Option<usize>,
) -> PyResult<Bound<'py, PyDict>> {
    let resolution = py
        .allow_threads(move || {
            let config = CompilerConfig {
                permissive,
                jobs,
                cache_dir: None,
                ..CompilerConfig::default()
            };
            config.validate()?;
            let readers = build_reader_chain(&mib_dirs, config.max_mib_size)?;
            let resolver = MibResolver::new(&readers, &config);
            let root_refs: Vec<&str> = mib_names.iter().map(String::as_str).collect();
            resolver.resolve(&root_refs)
        })
        .map_err(trishul_err_to_py)?;

    let modules = &resolution.context.modules;
    let resolved_names: Vec<String> = modules.keys().cloned().collect();
    let total_objects: usize = modules.values().map(|m| m.objects.len()).sum();
    let total_types: usize = modules.values().map(|m| m.types.len()).sum();
    let total_notifications: usize = modules.values().map(|m| m.notifications.len()).sum();

    let dict = PyDict::new(py);
    dict.set_item("modules_count", modules.len())?;
    dict.set_item("resolved_names", resolved_names)?;
    dict.set_item("total_objects", total_objects)?;
    dict.set_item("total_types", total_types)?;
    dict.set_item("total_notifications", total_notifications)?;
    Ok(dict)
}

/// Parses an SMIv1/SMIv2 MIB source string into summary metadata.
#[pyfunction]
#[pyo3(signature = (source, permissive = false))]
fn parse_mib<'py>(py: Python<'py>, source: &str, permissive: bool) -> PyResult<Bound<'py, PyDict>> {
    let mode = if permissive {
        CompileMode::Permissive
    } else {
        CompileMode::Strict
    };
    let module = py
        .allow_threads(|| trishul_smi::parse_mib(source, mode))
        .map_err(trishul_err_to_py)?;

    let dict = PyDict::new(py);
    dict.set_item("name", module.name)?;
    dict.set_item("language", module.language.as_str())?;
    dict.set_item("imports_count", module.imports.len())?;
    dict.set_item("objects_count", module.objects.len())?;
    dict.set_item("types_count", module.types.len())?;
    dict.set_item("notifications_count", module.notifications.len())?;
    dict.set_item("warnings", module.parser_warnings)?;
    Ok(dict)
}

/// Validates an SMIv1/SMIv2 MIB source string without raising on syntax errors.
#[pyfunction]
#[pyo3(signature = (source, permissive = false))]
fn validate_mib<'py>(
    py: Python<'py>,
    source: &str,
    permissive: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let res = py.allow_threads(|| trishul_smi::validate_mib(source, permissive));

    let errors: Vec<String> = res.error.into_iter().collect();
    let dict = PyDict::new(py);
    dict.set_item("valid", res.valid)?;
    dict.set_item("module_name", res.module_name)?;
    dict.set_item("warnings", res.warnings)?;
    dict.set_item("errors", errors)?;
    Ok(dict)
}

/// Fast zero-parse header check determining whether a file path is an SMI MIB file.
#[pyfunction]
fn is_mib_file(py: Python<'_>, path: &str) -> PyResult<bool> {
    py.allow_threads(|| trishul_smi::is_mib_file(Path::new(path)))
        .map_err(trishul_err_to_py)
}

/// Runs the semantic MIB linter across one or more modules and their import closure.
#[pyfunction]
#[pyo3(signature = (mib_names, mib_dirs, profile = "core", permissive = false))]
fn lint_modules<'py>(
    py: Python<'py>,
    mib_names: Vec<String>,
    mib_dirs: Vec<String>,
    profile: &str,
    permissive: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let profile_owned = profile.to_owned();
    let report = py
        .allow_threads(move || {
            let lint_profile = LintProfile::from_str(&profile_owned)?;
            let lint_config = LintConfig::new(lint_profile);
            let config = CompilerConfig {
                permissive,
                cache_dir: None,
                ..CompilerConfig::default()
            };
            config.validate()?;
            let readers = build_reader_chain(&mib_dirs, config.max_mib_size)?;
            let resolver = MibResolver::new(&readers, &config);
            let root_refs: Vec<&str> = mib_names.iter().map(String::as_str).collect();
            let resolution = resolver.resolve(&root_refs)?;

            // Stream source text one target module at a time, skipping transitive dependencies.
            let mut report = LintReport::default();
            let mut seen_modules: BTreeSet<String> = BTreeSet::new();
            for target in &mib_names {
                let resolved = resolution
                    .context
                    .aliases
                    .get(target)
                    .map_or(target.as_str(), String::as_str);
                let Some(module) = resolution.context.modules.get(resolved) else {
                    continue;
                };
                if !seen_modules.insert(module.name.clone()) {
                    continue;
                }
                report.modules_checked.push(module.name.clone());
                let file = resolution
                    .source_paths
                    .get(&module.name)
                    .map(String::as_str);
                let source_text = file.and_then(|origin| {
                    let p = Path::new(origin);
                    if !p.is_file() {
                        return None;
                    }
                    let f = File::open(p).ok()?;
                    let bytes =
                        trishul_smi::reader::read_bounded_bytes(f, config.max_mib_size).ok()??;
                    Some(trishul_smi::parser::lexer::decode_bytes_lossy(&bytes).into_owned())
                });
                let diags = lint_module(
                    module,
                    &resolution.context,
                    &lint_config,
                    file,
                    source_text.as_deref(),
                );
                report.diagnostics.extend(diags);
            }

            Ok::<_, TrishulError>(report)
        })
        .map_err(trishul_err_to_py)?;

    let error_count = report.error_count();
    let warning_count = report.warning_count();
    let py_diags = PyList::empty(py);
    for d in report.diagnostics {
        let item = PyDict::new(py);
        item.set_item("module", d.module)?;
        item.set_item("check", d.check.as_str())?;
        item.set_item("severity", d.severity.as_str())?;
        item.set_item("symbol", d.symbol)?;
        item.set_item("message", d.message)?;
        item.set_item("file", d.file)?;
        item.set_item("line", d.line)?;
        item.set_item("column", d.column)?;
        py_diags.append(item)?;
    }

    let dict = PyDict::new(py);
    dict.set_item("diagnostics", py_diags)?;
    dict.set_item("error_count", error_count)?;
    dict.set_item("warning_count", warning_count)?;
    Ok(dict)
}

/// Native Python module `trishul_smi_rust` powered by `trishul-smi`.
#[pymodule]
fn trishul_smi_rust(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add_function(wrap_pyfunction!(compile_modules, m)?)?;
    m.add_function(wrap_pyfunction!(resolve_modules, m)?)?;
    m.add_function(wrap_pyfunction!(parse_mib, m)?)?;
    m.add_function(wrap_pyfunction!(validate_mib, m)?)?;
    m.add_function(wrap_pyfunction!(is_mib_file, m)?)?;
    m.add_function(wrap_pyfunction!(lint_modules, m)?)?;
    Ok(())
}
