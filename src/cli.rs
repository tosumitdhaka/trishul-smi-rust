//! Layer 7: `tsmi` command-line interface (`#[cfg(feature = "cli")]`).
//!
//! Subcommands:
//! - `tsmi version` / `tsmi -V` / `tsmi --version`
//! - `tsmi compile [MIB_NAMES...]`
//! - `tsmi lint [MIB_NAMES...]`
//! - `tsmi check PATHS...`

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;
use std::sync::Arc;
#[cfg(feature = "watch")]
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};

use crate::compiler::MibCompiler;
use crate::config::{CompilerConfig, default_cache_dir, validate_mib_name};
use crate::error::TrishulError;
use crate::linter::{
    CheckId, FailLevel, FixSource, LintConfig, LintFormat, LintProfile, LintReport, apply_fixes,
    lint_module, read_local_fix_source,
};
use crate::model::{CompileResult, CompileStatus, ValidationResult};
use crate::parser::lexer::decode_bytes_lossy;
use crate::parser::smi_parser::validate_mib;
use crate::parser::sniffer::{extract_declared_module_name, is_mib_file};
#[cfg(feature = "http")]
use crate::reader::HttpReader;
#[cfg(feature = "zip")]
use crate::reader::ZipReader;
use crate::reader::{
    FetchedMib, FileReader, MibReader, ReaderChain, read_bounded_bytes, sha256_hex,
};
use crate::resolver::MibResolver;
use crate::version::get_producer_version;
#[cfg(feature = "watch")]
use crate::watch::{MibWatcher, WatchConfig};

/// Exit code indicating success.
pub const EXIT_SUCCESS: u8 = 0;
/// Exit code indicating compilation, lint, or validation failure.
pub const EXIT_FAILURE: u8 = 1;
/// Exit code indicating CLI usage error or invocation of a disabled Cargo feature.
pub const EXIT_USAGE: u8 = 2;

/// Top-level `tsmi` command-line parser.
#[derive(Parser, Debug)]
#[command(
    name = "tsmi",
    about = "Pure-Rust SMIv1/SMIv2 MIB compiler, validator, and linter",
    disable_version_flag = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Print producer version information and exit.
    #[arg(short = 'V', long = "version", global = true)]
    pub version: bool,

    /// Subcommand to execute.
    #[command(subcommand)]
    pub command: Option<Commands>,
}

/// Supported `tsmi` subcommands.
#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Print producer version information.
    Version,
    /// Compile MIB modules or local files into JSON IR Schema 1.1.
    Compile(CompileArgs),
    /// Run semantic lint checks (and optional mechanical fixes) on MIB modules.
    Lint(LintArgs),
    /// Validate MIB files structurally or via fast header sniff.
    Check(CheckArgs),
}

/// Shared MIB source, cache, network, and parser flags used by `compile` and `lint`.
#[derive(Args, Debug, Clone)]
pub struct SourceArgs {
    /// Local directory containing MIB source files (repeatable).
    #[arg(short = 'd', long = "mib-dir", value_name = "DIR")]
    pub mib_dirs: Vec<PathBuf>,

    /// Local `.zip` archive containing MIB source files (repeatable; requires `zip` feature).
    #[arg(long = "mib-zip", value_name = "ZIP")]
    pub mib_zips: Vec<PathBuf>,

    /// Enable remote HTTP/HTTPS MIB resolution (requires `http` feature).
    #[arg(long)]
    pub online: bool,

    /// Remote MIB URL template with `@mib@` placeholder (repeatable; implies `--online`).
    #[arg(short = 's', long = "source", value_name = "URL")]
    pub sources: Vec<String>,

    /// Disk cache directory (pass an empty string `""` to disable caching).
    #[arg(long = "cache-dir", value_name = "DIR")]
    pub cache_dir: Option<String>,

    /// Cache entry time-to-live in days (`0` never expires).
    #[arg(long = "cache-ttl-days", default_value_t = 7)]
    pub cache_ttl_days: u64,

    /// Maximum allowed MIB file size in bytes.
    #[arg(long = "max-mib-size", default_value_t = 10_485_760)]
    pub max_mib_size: usize,

    /// HTTP request timeout in seconds.
    #[arg(long = "timeout", default_value_t = 30)]
    pub timeout: u64,

    /// Number of HTTP retry attempts on transient errors.
    #[arg(long = "retries", default_value_t = 3)]
    pub retries: u32,

    /// Enable permissive parsing mode for common vendor MIB quirks.
    #[arg(long)]
    pub permissive: bool,
}

/// Arguments for `tsmi compile`.
#[derive(Args, Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct CompileArgs {
    /// MIB module names, local MIB file paths, or directories to compile.
    #[arg(value_name = "MIB_NAMES")]
    pub mib_names: Vec<String>,

    /// Directory where compiled artifacts and sidecars are written.
    #[arg(short = 'o', long = "output-dir", default_value = "./mibs-output")]
    pub output_dir: PathBuf,

    /// Output format(s) to emit (currently `json`).
    #[arg(
        short = 'f',
        long = "format",
        default_value = "json",
        value_delimiter = ','
    )]
    pub formats: Vec<String>,

    /// Print supported output formats and exit.
    #[arg(long = "list-formats")]
    pub list_formats: bool,

    /// Emit `manifest.json` sidecar in the output directory.
    #[arg(long = "emit-manifest")]
    pub emit_manifest: bool,

    /// Emit `oid_index.json` sidecar in the output directory.
    #[arg(long = "emit-oid-index")]
    pub emit_oid_index: bool,

    /// Omit `DESCRIPTION`, `ORGANIZATION`, `CONTACT-INFO`, and revision descriptions.
    #[arg(long = "no-texts")]
    pub no_texts: bool,

    /// Emit deterministic timestamps (`generated_at = 1970-01-01T00:00:00Z`).
    #[arg(long)]
    pub reproducible: bool,

    /// Optional worker thread count (`1` runs sequentially).
    #[arg(short = 'j', long = "jobs")]
    pub jobs: Option<usize>,

    /// Print verbose per-module compilation details and warnings.
    #[arg(short = 'v', long = "verbose")]
    pub verbose: bool,

    /// Watch local MIB files and `--mib-dir` directories for changes (requires `watch` feature).
    #[arg(long)]
    pub watch: bool,

    /// Shared source, cache, network, and parser options.
    #[command(flatten)]
    pub source: SourceArgs,
}

/// Arguments for `tsmi lint`.
#[derive(Args, Debug, Clone)]
pub struct LintArgs {
    /// MIB module names, local MIB file paths, or directories to lint.
    #[arg(value_name = "MIB_NAMES")]
    pub mib_names: Vec<String>,

    /// Output format (`text`, `json`, or `sarif`).
    #[arg(short = 'f', long = "format", default_value = "text")]
    pub format: String,

    /// Built-in lint profile (`core` or `strict`).
    #[arg(long = "profile", default_value = "core")]
    pub profile: String,

    /// Explicit rule allowlist (repeatable or comma-separated).
    #[arg(long = "select", value_delimiter = ',')]
    pub select: Vec<String>,

    /// Explicit rule denylist (repeatable or comma-separated).
    #[arg(long = "ignore", value_delimiter = ',')]
    pub ignore: Vec<String>,

    /// Failure threshold for exit code `1` (`all` or `error`).
    #[arg(long = "fail-level", default_value = "error")]
    pub fail_level: String,

    /// Apply safe mechanical fixes in-place to local MIB files.
    #[arg(long)]
    pub fix: bool,

    /// Print unified diffs for mechanical fixes (dry-run unless `--fix` is also set).
    #[arg(long)]
    pub diff: bool,

    /// Shared source, cache, network, and parser options.
    #[command(flatten)]
    pub source: SourceArgs,
}

/// Arguments for `tsmi check`.
#[derive(Args, Debug, Clone)]
pub struct CheckArgs {
    /// Local MIB files or directories to validate.
    #[arg(required = true, value_name = "PATHS")]
    pub paths: Vec<PathBuf>,

    /// Enable permissive parsing mode for common vendor MIB quirks.
    #[arg(long)]
    pub permissive: bool,

    /// Perform fast structural header sniffing (`is_mib_file`) instead of full parsing.
    #[arg(long)]
    pub fast: bool,

    /// Output format (`text` or `json`).
    #[arg(short = 'f', long = "format", default_value = "text")]
    pub format: String,
}

/// Parses arguments from [`std::env::args_os`] and executes the CLI.
///
/// Includes a zero-overhead fast path for `tsmi version`, `tsmi -V`, and `tsmi --version`.
pub fn run_from_env() -> ExitCode {
    let mut args = std::env::args_os();
    let _bin = args.next();
    if let Some(first) = args.next()
        && args.next().is_none()
        && (first == "version" || first == "-V" || first == "--version")
    {
        println!("{}", get_producer_version());
        return ExitCode::from(EXIT_SUCCESS);
    }

    match Cli::try_parse() {
        Ok(cli) => run(cli),
        Err(err) => {
            let is_err = err.use_stderr();
            let _ = err.print();
            if is_err {
                ExitCode::from(EXIT_USAGE)
            } else {
                ExitCode::from(EXIT_SUCCESS)
            }
        }
    }
}

/// Executes a parsed [`Cli`] command and returns its [`ExitCode`].
pub fn run(cli: Cli) -> ExitCode {
    if cli.version {
        println!("{}", get_producer_version());
        return ExitCode::from(EXIT_SUCCESS);
    }

    match cli.command {
        Some(Commands::Version) => {
            println!("{}", get_producer_version());
            ExitCode::from(EXIT_SUCCESS)
        }
        Some(Commands::Compile(args)) => ExitCode::from(run_compile(&args)),
        Some(Commands::Lint(args)) => ExitCode::from(run_lint(&args)),
        Some(Commands::Check(args)) => ExitCode::from(run_check(&args)),
        None => {
            eprintln!("error: a subcommand is required (try `tsmi --help`)");
            ExitCode::from(EXIT_USAGE)
        }
    }
}

fn build_config_and_readers(
    source: &SourceArgs,
) -> Result<(CompilerConfig, ReaderChain), (u8, String)> {
    #[cfg(not(feature = "zip"))]
    if !source.mib_zips.is_empty() {
        return Err((
            EXIT_USAGE,
            "error: --mib-zip requires the 'zip' Cargo feature (rebuild with `--features zip`)"
                .to_owned(),
        ));
    }

    #[cfg(not(feature = "http"))]
    if source.online || !source.sources.is_empty() {
        return Err((
            EXIT_USAGE,
            "error: --online and --source require the 'http' Cargo feature (rebuild with `--features http`)"
                .to_owned(),
        ));
    }

    let mut config = CompilerConfig {
        http_timeout: Duration::from_secs(source.timeout),
        http_retries: source.retries,
        cache_dir: match source.cache_dir.as_deref() {
            Some("") => None,
            Some(dir) => Some(PathBuf::from(dir)),
            None => default_cache_dir(),
        },
        cache_ttl_days: source.cache_ttl_days,
        max_mib_size: source.max_mib_size,
        permissive: source.permissive,
        ..CompilerConfig::default()
    };

    if !source.sources.is_empty() {
        config.sources.clone_from(&source.sources);
    }

    config
        .validate()
        .map_err(|err| (EXIT_USAGE, format!("error: {err}")))?;

    let mut readers = ReaderChain::new();
    for dir in &source.mib_dirs {
        let reader = FileReader::new(dir, config.max_mib_size)
            .map_err(|err| (EXIT_FAILURE, format!("error: {err}")))?;
        readers.push(reader);
    }

    #[cfg(feature = "zip")]
    for zip_path in &source.mib_zips {
        let reader = ZipReader::new(zip_path, config.max_mib_size)
            .map_err(|err| (EXIT_FAILURE, format!("error: {err}")))?;
        readers.push(reader);
    }

    #[cfg(feature = "http")]
    if source.online || !source.sources.is_empty() {
        let reader = HttpReader::from_config(&config)
            .map_err(|err| (EXIT_FAILURE, format!("error: {err}")))?;
        readers.push(reader);
    }

    Ok((config, readers))
}

fn partition_targets(targets: &[String]) -> (Vec<String>, Vec<PathBuf>, Vec<PathBuf>) {
    let mut module_names = Vec::new();
    let mut file_paths = Vec::new();
    let mut dir_paths = Vec::new();

    for target in targets {
        let p = Path::new(target);
        if p.is_file() {
            file_paths.push(p.to_path_buf());
        } else if p.is_dir() {
            dir_paths.push(p.to_path_buf());
        } else {
            module_names.push(target.clone());
        }
    }

    (module_names, file_paths, dir_paths)
}

#[allow(clippy::too_many_lines)]
fn run_compile(args: &CompileArgs) -> u8 {
    if args.list_formats {
        println!("json");
        return EXIT_SUCCESS;
    }

    #[cfg(not(feature = "watch"))]
    if args.watch {
        eprintln!(
            "error: --watch requires the 'watch' Cargo feature (rebuild with `--features watch`)"
        );
        return EXIT_USAGE;
    }

    for fmt in &args.formats {
        if !fmt.eq_ignore_ascii_case("json") {
            eprintln!("error: unsupported output format '{fmt}' (supported: json)");
            return EXIT_USAGE;
        }
    }

    if args.mib_names.is_empty() && args.source.mib_dirs.is_empty() {
        eprintln!("error: at least one MIB name, file path, or --mib-dir is required");
        return EXIT_USAGE;
    }

    let (mut config, readers) = match build_config_and_readers(&args.source) {
        Ok(pair) => pair,
        Err((code, msg)) => {
            eprintln!("{msg}");
            return code;
        }
    };

    config.output_dir.clone_from(&args.output_dir);
    config.formats.clone_from(&args.formats);
    config.emit_manifest = args.emit_manifest;
    config.emit_oid_index = args.emit_oid_index;
    config.no_texts = args.no_texts;
    config.reproducible = args.reproducible;
    config.jobs = args.jobs;

    if let Err(err) = config.validate() {
        eprintln!("error: {err}");
        return EXIT_USAGE;
    }

    let (module_names, file_paths, dir_paths) = partition_targets(&args.mib_names);
    let compiler = MibCompiler::new(config.clone()).with_reader_chain(readers);

    #[cfg(feature = "watch")]
    if args.watch {
        let mut watch_dirs = args.source.mib_dirs.clone();
        watch_dirs.extend(dir_paths);
        let watch_cfg = WatchConfig {
            poll_interval: config.poll_interval,
            debounce_window: config.debounce_window,
            watch_dirs,
            initial_files: file_paths,
            initial_modules: module_names,
        };
        let mut watcher = MibWatcher::new(compiler, watch_cfg);
        let stop = Arc::new(AtomicBool::new(false));
        let verbose = args.verbose;
        return match watcher.run(&stop, |event| {
            println!(
                "[watch cycle {}] {} module(s) processed",
                event.cycle,
                event.results.len()
            );
            print_compile_results(&event.results, verbose);
        }) {
            Ok(_) => EXIT_SUCCESS,
            Err(err) => {
                eprintln!("error: {err}");
                EXIT_FAILURE
            }
        };
    }

    let mut all_results: Vec<CompileResult> = Vec::new();

    if !module_names.is_empty() {
        match compiler.compile_modules(&module_names) {
            Ok(results) => all_results.extend(results),
            Err(err) => {
                eprintln!("error: {err}");
                return error_exit_code(&err);
            }
        }
    }

    if !file_paths.is_empty() {
        match compiler.compile_files(&file_paths) {
            Ok(results) => all_results.extend(results),
            Err(err) => {
                eprintln!("error: {err}");
                return error_exit_code(&err);
            }
        }
    }

    let effective_dirs: Vec<PathBuf> = if !dir_paths.is_empty() {
        dir_paths
    } else if args.mib_names.is_empty() {
        args.source.mib_dirs.clone()
    } else {
        Vec::new()
    };

    for dir in &effective_dirs {
        match compiler.compile_dir(dir) {
            Ok(results) => all_results.extend(results),
            Err(err) => {
                eprintln!("error: {err}");
                return error_exit_code(&err);
            }
        }
    }

    print_compile_results(&all_results, args.verbose);

    let failed = all_results.iter().any(|r| {
        !r.is_dependency && matches!(r.status, CompileStatus::Failed | CompileStatus::Missing)
    });

    if failed { EXIT_FAILURE } else { EXIT_SUCCESS }
}

fn print_compile_results(results: &[CompileResult], verbose: bool) {
    let mut compiled = 0usize;
    let mut cached = 0usize;
    let mut failed = 0usize;
    let mut missing = 0usize;

    for r in results {
        match r.status {
            CompileStatus::Compiled => compiled += 1,
            CompileStatus::Cached => cached += 1,
            CompileStatus::Failed => failed += 1,
            CompileStatus::Missing => missing += 1,
        }

        if verbose {
            let status_str = match r.status {
                CompileStatus::Compiled => "compiled",
                CompileStatus::Cached => "cached",
                CompileStatus::Failed => "failed",
                CompileStatus::Missing => "missing",
            };
            println!("{}: {}", r.name, status_str);
            for out in &r.output_paths {
                println!("  -> {}", out.display());
            }
            for warn in &r.warnings {
                eprintln!("  warning ({}): {warn}", r.name);
            }
        }

        if let Some(err) = &r.error {
            eprintln!("error ({}): {err}", r.name);
        } else if !r.is_dependency && r.status == CompileStatus::Missing {
            eprintln!("error ({}): MIB module not found", r.name);
        }
    }

    println!("Summary: {compiled} compiled, {cached} cached, {failed} failed, {missing} missing");
}

fn error_exit_code(err: &TrishulError) -> u8 {
    match err {
        TrishulError::InvalidConfig { .. }
        | TrishulError::InvalidUrl { .. }
        | TrishulError::InvalidMibName { .. } => EXIT_USAGE,
        _ => EXIT_FAILURE,
    }
}

struct PreloadedCliReader<'a> {
    modules: BTreeMap<String, FetchedMib>,
    fallback: &'a ReaderChain,
}

impl MibReader for PreloadedCliReader<'_> {
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError> {
        validate_mib_name(mib_name)?;
        if let Some(fetched) = self.modules.get(mib_name) {
            return Ok(fetched.clone());
        }
        self.fallback.fetch(mib_name)
    }

    fn source_name(&self) -> &'static str {
        "PreloadedCliReader"
    }
}

fn read_local_mib_for_lint(
    path: &Path,
    max_mib_size: usize,
) -> Result<(String, FetchedMib), TrishulError> {
    let file = File::open(path).map_err(|err| TrishulError::Writer {
        module: path.display().to_string(),
        path: path.to_path_buf(),
        source: Arc::new(err),
    })?;
    let bytes = read_bounded_bytes(file, max_mib_size)
        .map_err(|err| TrishulError::Writer {
            module: path.display().to_string(),
            path: path.to_path_buf(),
            source: Arc::new(err),
        })?
        .ok_or_else(|| TrishulError::MibSizeLimit {
            name: path.display().to_string(),
            limit_bytes: max_mib_size as u64,
            actual_bytes: None,
        })?;
    let content = decode_bytes_lossy(&bytes).into_owned();
    let declared_name =
        extract_declared_module_name(&content).ok_or_else(|| TrishulError::Parse {
            module: None,
            line: 1,
            column: 1,
            token: path.display().to_string(),
            expected: vec!["<NAME> DEFINITIONS ::= BEGIN".to_owned()],
            hint: Some(
                "ensure the file is an SMIv1/SMIv2 MIB module starting with `<NAME> DEFINITIONS ::= BEGIN`"
                    .to_owned(),
            ),
            excerpt: content.lines().next().unwrap_or_default().to_owned(),
        })?;
    validate_mib_name(&declared_name)?;
    let fingerprint = sha256_hex(content.as_bytes());
    let fetched = FetchedMib {
        content,
        source_path: Some(path.to_path_buf()),
        origin: path.display().to_string(),
        declared_name: Some(declared_name.clone()),
        fingerprint,
        is_local_file: true,
    };
    Ok((declared_name, fetched))
}

fn collect_dir_mib_files(dir: &Path) -> Result<Vec<PathBuf>, TrishulError> {
    let entries = fs::read_dir(dir).map_err(|err| TrishulError::Writer {
        module: dir.display().to_string(),
        path: dir.to_path_buf(),
        source: Arc::new(err),
    })?;
    let mut paths = Vec::new();
    for entry_res in entries {
        let entry = entry_res.map_err(|err| TrishulError::Writer {
            module: dir.display().to_string(),
            path: dir.to_path_buf(),
            source: Arc::new(err),
        })?;
        let path = entry.path();
        if path.is_file() && is_mib_file(&path).unwrap_or(false) {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

#[allow(clippy::too_many_lines)]
fn run_lint(args: &LintArgs) -> u8 {
    let lint_format = match LintFormat::from_str(&args.format) {
        Ok(f) => f,
        Err(err) => {
            eprintln!("error: {err}");
            return EXIT_USAGE;
        }
    };
    let profile = match LintProfile::from_str(&args.profile) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("error: {err}");
            return EXIT_USAGE;
        }
    };
    let fail_level = match FailLevel::from_str(&args.fail_level) {
        Ok(fl) => fl,
        Err(err) => {
            eprintln!("error: {err}");
            return EXIT_USAGE;
        }
    };

    let mut select = BTreeSet::new();
    for raw in &args.select {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        match CheckId::from_str(trimmed) {
            Ok(id) => {
                select.insert(id);
            }
            Err(err) => {
                eprintln!("error: {err}");
                return EXIT_USAGE;
            }
        }
    }

    let mut ignore = BTreeSet::new();
    for raw in &args.ignore {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        match CheckId::from_str(trimmed) {
            Ok(id) => {
                ignore.insert(id);
            }
            Err(err) => {
                eprintln!("error: {err}");
                return EXIT_USAGE;
            }
        }
    }

    if args.mib_names.is_empty() && args.source.mib_dirs.is_empty() {
        eprintln!("error: at least one MIB name, file path, or --mib-dir is required");
        return EXIT_USAGE;
    }

    let (config, readers) = match build_config_and_readers(&args.source) {
        Ok(pair) => pair,
        Err((code, msg)) => {
            eprintln!("{msg}");
            return code;
        }
    };

    let (module_names, mut file_paths, dir_paths) = partition_targets(&args.mib_names);

    let effective_dirs: Vec<PathBuf> = if !dir_paths.is_empty() {
        dir_paths
    } else if args.mib_names.is_empty() {
        args.source.mib_dirs.clone()
    } else {
        Vec::new()
    };

    for dir in &effective_dirs {
        match collect_dir_mib_files(dir) {
            Ok(found) => file_paths.extend(found),
            Err(err) => {
                eprintln!("error: {err}");
                return EXIT_FAILURE;
            }
        }
    }

    for name in &module_names {
        if let Err(err) = validate_mib_name(name) {
            eprintln!("error: {err}");
            return EXIT_USAGE;
        }
    }

    let mut preloaded = BTreeMap::new();
    let mut target_modules: Vec<String> = module_names;
    let mut explicit_file_parents: Vec<PathBuf> = Vec::new();

    for path in &file_paths {
        match read_local_mib_for_lint(path, config.max_mib_size) {
            Ok((declared_name, fetched)) => {
                if !target_modules.contains(&declared_name) {
                    target_modules.push(declared_name.clone());
                }
                if let Some(parent) = path.parent() {
                    let parent_buf = if parent.as_os_str().is_empty() {
                        PathBuf::from(".")
                    } else {
                        parent.to_path_buf()
                    };
                    if !explicit_file_parents.contains(&parent_buf) {
                        explicit_file_parents.push(parent_buf);
                    }
                }
                preloaded.insert(declared_name, fetched);
            }
            Err(err) => {
                eprintln!("error: {err}");
                return EXIT_FAILURE;
            }
        }
    }

    if target_modules.is_empty() {
        eprintln!("error: no MIB modules found to lint");
        return EXIT_FAILURE;
    }

    let mut resolve_result = {
        let combined = PreloadedCliReader {
            modules: preloaded,
            fallback: &readers,
        };
        let resolver = MibResolver::new(&combined, &config);
        let root_refs: Vec<&str> = target_modules.iter().map(String::as_str).collect();
        match resolver.resolve(&root_refs) {
            Ok(res) => res,
            Err(err) => {
                eprintln!("error: {err}");
                return error_exit_code(&err);
            }
        }
    };

    if args.fix || args.diff {
        let mut allowed_dirs: Vec<PathBuf> = args.source.mib_dirs.clone();
        for dir in explicit_file_parents {
            if !allowed_dirs.contains(&dir) {
                allowed_dirs.push(dir);
            }
        }

        let mut any_written = false;
        let mut seen_fix_modules: BTreeSet<String> = BTreeSet::new();
        for target in &target_modules {
            let resolved = resolve_result
                .context
                .aliases
                .get(target)
                .map_or(target.as_str(), String::as_str);
            let Some(module) = resolve_result.context.modules.get(resolved) else {
                continue;
            };
            if !seen_fix_modules.insert(module.name.clone()) {
                continue;
            }
            let origin = resolve_result
                .source_paths
                .get(&module.name)
                .or_else(|| resolve_result.source_paths.get(target))
                .cloned()
                .unwrap_or_default();
            let candidate_path = PathBuf::from(&origin);
            let fix_source = if candidate_path.is_file() {
                match read_local_fix_source(&candidate_path) {
                    Ok(src) => src,
                    Err(err) => {
                        eprintln!("warning: could not read '{origin}' for fix: {err}");
                        continue;
                    }
                }
            } else {
                FixSource {
                    content: String::new(),
                    local_path: None,
                    is_local_file: false,
                    origin,
                }
            };

            match apply_fixes(
                module,
                &resolve_result.context,
                &fix_source,
                &allowed_dirs,
                args.fix,
            ) {
                Ok(fix_res) => {
                    if let Some(reason) = &fix_res.skipped_reason {
                        eprintln!("warning ({}): {reason}", fix_res.module);
                    }
                    if args.diff && !fix_res.diff.is_empty() {
                        if lint_format == LintFormat::Text {
                            print!("{}", fix_res.diff);
                        } else {
                            eprint!("{}", fix_res.diff);
                        }
                    }
                    if fix_res.written {
                        any_written = true;
                    }
                }
                Err(err) => {
                    eprintln!("error applying fixes to '{target}': {err}");
                    return EXIT_FAILURE;
                }
            }
        }

        if args.fix && any_written {
            // Re-read any modified local files and re-resolve so diagnostics reflect post-fix state.
            let mut reloaded = BTreeMap::new();
            for path in &file_paths {
                if let Ok((declared_name, fetched)) =
                    read_local_mib_for_lint(path, config.max_mib_size)
                {
                    reloaded.insert(declared_name, fetched);
                }
            }
            let combined = PreloadedCliReader {
                modules: reloaded,
                fallback: &readers,
            };
            let resolver = MibResolver::new(&combined, &config);
            let root_refs: Vec<&str> = target_modules.iter().map(String::as_str).collect();
            match resolver.resolve(&root_refs) {
                Ok(res) => resolve_result = res,
                Err(err) => {
                    eprintln!("error: {err}");
                    return error_exit_code(&err);
                }
            }
        }
    }

    let lint_config = LintConfig {
        profile,
        select,
        ignore,
        fail_level,
    };

    // Load source text one target module at a time (skipping non-target transitive dependencies)
    // so byte-offset -> line/col mapping does not retain the entire closure's source files in RAM.
    let mut report = LintReport::default();
    let mut seen_lint_modules: BTreeSet<String> = BTreeSet::new();
    for target in &target_modules {
        let resolved = resolve_result
            .context
            .aliases
            .get(target)
            .map_or(target.as_str(), String::as_str);
        let Some(module) = resolve_result.context.modules.get(resolved) else {
            continue;
        };
        if !seen_lint_modules.insert(module.name.clone()) {
            continue;
        }
        report.modules_checked.push(module.name.clone());
        let file = resolve_result
            .source_paths
            .get(&module.name)
            .or_else(|| resolve_result.source_paths.get(target))
            .map(String::as_str);
        let source_text = file.and_then(|origin| {
            let p = Path::new(origin);
            if p.is_file()
                && let Ok(f) = File::open(p)
                && let Ok(Some(bytes)) = read_bounded_bytes(f, config.max_mib_size)
            {
                Some(decode_bytes_lossy(&bytes).into_owned())
            } else {
                None
            }
        });
        let diags = lint_module(
            module,
            &resolve_result.context,
            &lint_config,
            file,
            source_text.as_deref(),
        );
        report.diagnostics.extend(diags);
    }

    match report.format(lint_format) {
        Ok(formatted) => {
            if !formatted.is_empty() {
                if formatted.ends_with('\n') {
                    print!("{formatted}");
                } else {
                    println!("{formatted}");
                }
            }
        }
        Err(err) => {
            eprintln!("error formatting lint report: {err}");
            return EXIT_FAILURE;
        }
    }

    let mut had_load_error = false;
    for (mod_name, err) in &resolve_result.errors {
        if target_modules.contains(mod_name) {
            eprintln!("error ({mod_name}): {err}");
            had_load_error = true;
        }
    }
    for target in &target_modules {
        if resolve_result.missing.contains(target) {
            eprintln!("error ({target}): MIB module not found");
            had_load_error = true;
        }
    }

    if had_load_error || report.has_failures(fail_level) {
        EXIT_FAILURE
    } else {
        EXIT_SUCCESS
    }
}

fn run_check(args: &CheckArgs) -> u8 {
    let json_output = match args.format.trim().to_ascii_lowercase().as_str() {
        "text" => false,
        "json" => true,
        other => {
            eprintln!("error: unknown check format '{other}' (expected 'text' or 'json')");
            return EXIT_USAGE;
        }
    };

    let max_size = CompilerConfig::default().max_mib_size;
    let mut expanded_paths: Vec<PathBuf> = Vec::new();
    let mut results: Vec<ValidationResult> = Vec::new();

    for path in &args.paths {
        if path.is_dir() {
            match fs::read_dir(path) {
                Ok(entries) => {
                    let mut dir_files = Vec::new();
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.is_file() {
                            dir_files.push(p);
                        }
                    }
                    dir_files.sort();
                    expanded_paths.extend(dir_files);
                }
                Err(err) => {
                    results.push(ValidationResult {
                        valid: false,
                        path: path.clone(),
                        module_name: None,
                        dialect: None,
                        warnings: Vec::new(),
                        error: Some(err.to_string()),
                        hint: None,
                    });
                }
            }
        } else {
            expanded_paths.push(path.clone());
        }
    }

    for path in expanded_paths {
        let res = if args.fast {
            check_file_fast(&path, max_size)
        } else {
            check_file_full(&path, max_size, args.permissive)
        };
        results.push(res);
    }

    if json_output {
        match serde_json::to_string_pretty(&results) {
            Ok(rendered) => println!("{rendered}"),
            Err(err) => {
                eprintln!("error serializing check results: {err}");
                return EXIT_FAILURE;
            }
        }
    } else {
        for r in &results {
            if r.valid {
                let name = r.module_name.as_deref().unwrap_or("unknown");
                if let Some(dialect) = r.dialect {
                    println!("OK: {} ({name} [{dialect}])", r.path.display());
                } else {
                    println!("OK: {} ({name})", r.path.display());
                }
                for warn in &r.warnings {
                    eprintln!("  warning ({}): {warn}", r.path.display());
                }
            } else {
                let err = r.error.as_deref().unwrap_or("invalid MIB");
                eprintln!("FAIL: {}: {err}", r.path.display());
            }
        }
    }

    if !results.is_empty() && results.iter().all(|r| r.valid) {
        EXIT_SUCCESS
    } else {
        EXIT_FAILURE
    }
}

fn check_file_fast(path: &Path, max_size: usize) -> ValidationResult {
    match is_mib_file(path) {
        Ok(true) => {
            let sniff_limit = max_size.min(64 * 1024);
            let module_name = File::open(path).ok().and_then(|f| {
                let mut buf = Vec::new();
                f.take(sniff_limit as u64).read_to_end(&mut buf).ok()?;
                let decoded = decode_bytes_lossy(&buf);
                extract_declared_module_name(&decoded)
            });
            ValidationResult {
                valid: true,
                path: path.to_path_buf(),
                module_name,
                dialect: None,
                warnings: Vec::new(),
                error: None,
                hint: None,
            }
        }
        Ok(false) => ValidationResult {
            valid: false,
            path: path.to_path_buf(),
            module_name: None,
            dialect: None,
            warnings: Vec::new(),
            error: Some(
                "file does not contain a valid SMI DEFINITIONS ::= BEGIN header".to_owned(),
            ),
            hint: None,
        },
        Err(err) => ValidationResult {
            valid: false,
            path: path.to_path_buf(),
            module_name: None,
            dialect: None,
            warnings: Vec::new(),
            error: Some(err.to_string()),
            hint: None,
        },
    }
}

fn check_file_full(path: &Path, max_size: usize, permissive: bool) -> ValidationResult {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(err) => {
            return ValidationResult {
                valid: false,
                path: path.to_path_buf(),
                module_name: None,
                dialect: None,
                warnings: Vec::new(),
                error: Some(err.to_string()),
                hint: None,
            };
        }
    };

    let bytes = match read_bounded_bytes(file, max_size) {
        Ok(Some(b)) => b,
        Ok(None) => {
            return ValidationResult {
                valid: false,
                path: path.to_path_buf(),
                module_name: None,
                dialect: None,
                warnings: Vec::new(),
                error: Some(format!("file exceeds max_mib_size ({max_size} bytes)")),
                hint: None,
            };
        }
        Err(err) => {
            return ValidationResult {
                valid: false,
                path: path.to_path_buf(),
                module_name: None,
                dialect: None,
                warnings: Vec::new(),
                error: Some(err.to_string()),
                hint: None,
            };
        }
    };

    let decoded = decode_bytes_lossy(&bytes);
    let mut res = validate_mib(&decoded, permissive);
    res.path = path.to_path_buf();
    res
}
