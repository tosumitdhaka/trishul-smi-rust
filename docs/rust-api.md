# Rust Library API Guide

`trishul-smi` can be embedded directly as a pure-Rust library (`#![forbid(unsafe_code)]`, MSRV `1.88`, Rust Edition `2024`). All core types, parser entry points, readers, resolver, JSON IR v1.1 emitter, linter, and optional watcher are re-exported from the crate root `trishul_smi::*`.

*(A convenience alias crate `tsmi` in `crates/tsmi` also re-exports `trishul_smi::*` with `default-features = false`.)*

---

## Cargo Feature Flags

Add `trishul-smi` to your `Cargo.toml`. For minimal library builds (no CLI parser, no HTTP client, no ZIP), disable default features and enable only what you need:

```toml
[dependencies]
trishul-smi = { version = "0.1", default-features = false, features = ["parallel"] }
```

| Feature | Default? | Optional Dependency | Enables |
| --- | :---: | --- | --- |
| *(none / `default-features = false`)* | — | *(core: `memchr`, `serde`, `serde_json`, `thiserror`)* | Lexer, preprocessor, sniffer, parser, `FileReader`, `ReaderChain`, `MibResolver`, JSON v2 `MibCache`, `JsonFormatter`, sidecars, `MibCompiler`, 12-rule linter & auto-fixer. |
| `cli` | Yes | `clap` (`derive`) | `trishul_smi::cli` module and the `tsmi` binary (`[[bin]]` requires `cli`). |
| `zip` | Yes | `zip` (`deflate`) | `ZipReader`, `MAX_ZIP_DEPTH`, `MAX_NESTED_ZIPS`, `MibCompiler::add_mib_zip`, and `--mib-zip`. |
| `parallel` | Yes | `rayon` | Bounded parallel BFS wave parsing in `MibResolver` (respects `CompilerConfig::jobs`). |
| `watch` | Yes | *(none — std polling)* | `trishul_smi::watch` (`MibWatcher`, `WatchConfig`, `WatchEvent`, `WatchSummary`, `FileStamp`) and `--watch`. |
| `http` | No | `reqwest` (`blocking`, `rustls-tls`) | `HttpReader`, `is_blocked_ip`, and `--online` / `--source`. |
| `binary-cache` | No | `postcard` (`use-std`) | Compact `{name}.bin` (`TSMIBIN\0` magic) cache files alongside `{name}.json` in `MibCache`. |
| `full` | No | All of the above | `["cli", "zip", "parallel", "watch", "http", "binary-cache"]`. |

Default feature set: `default = ["cli", "zip", "parallel", "watch"]`.

---

## Configuration (`CompilerConfig`)

`CompilerConfig` controls source templates, output directory, cache behavior, parser strictness, parallelism, and watch intervals.

```rust
use std::path::PathBuf;
use std::time::Duration;
use trishul_smi::CompilerConfig;

let config = CompilerConfig {
    output_dir: PathBuf::from("./bundle"),
    emit_manifest: true,
    emit_oid_index: true,
    no_texts: false,
    reproducible: true,
    permissive: false,
    cache_dir: None, // Disable disk cache
    max_mib_size: 10 * 1024 * 1024, // 10 MiB default
    jobs: Some(4), // None = default rayon parallelism, Some(1) = sequential
    ..CompilerConfig::default()
};

config.validate()?;
# Ok::<(), trishul_smi::TrishulError>(())
```

### `CompilerConfig` Fields & Defaults

| Field | Type | Default | Validation Rule |
| --- | --- | --- | --- |
| `sources` | `Vec<String>` | `DEFAULT_SOURCES` (`pysnmp.com`, `mibbrowser.online`) | Each URL validated via `validate_source_url` (must be `http`/`https` and contain `@mib@`). |
| `output_dir` | `PathBuf` | `./mibs-output` | Created automatically unless `dry_run == true`. |
| `formats` | `Vec<String>` | `["json"]` | Currently only `"json"` is supported. |
| `http_timeout` | `Duration` | `30s` | Must be `> 0`. |
| `http_retries` | `u32` | `3` | Retry count on transient HTTP errors. |
| `cache_dir` | `Option<PathBuf>` | `$HOME/.cache/trishul-smi` | `None` disables caching. |
| `cache_ttl_days` | `u64` | `7` | `0` never expires. |
| `max_mib_size` | `usize` | `10_485_760` (10 MiB) | Must be `> 0`. |
| `no_texts` | `bool` | `false` | Strips `DESCRIPTION`, `ORGANIZATION`, `CONTACT-INFO`, revision descriptions. |
| `emit_manifest` | `bool` | `false` | Writes `manifest.json` (requires `"json"` format). |
| `emit_oid_index` | `bool` | `false` | Writes `oid_index.json` (requires `"json"` format). |
| `dry_run` | `bool` | `false` | Compiles and formats in memory without writing files to disk. |
| `reproducible` | `bool` | `false` | Pins `generated_at` to `"1970-01-01T00:00:00Z"`. |
| `permissive` | `bool` | `false` | Rescues vendor MIB quirks and records warnings. |
| `poll_interval` | `Duration` | `500ms` | Must be `> 0`. |
| `debounce_window` | `Duration` | `300ms` | Quiet period before incremental watch recompile. |
| `jobs` | `Option<usize>` | `None` | Must not be `Some(0)`. |

Validation helpers are also exported directly: `validate_mib_name(&str)`, `validate_url(&str)`, and `validate_source_url(&str)`.

---

## High-Level Compilation (`MibCompiler`)

`MibCompiler` orchestrates `ReaderChain` → `MibResolver` → `JsonFormatter` → atomic file writes → optional `manifest.json` & `oid_index.json` sidecars.

```rust
use std::path::{Path, PathBuf};
use trishul_smi::{CompileStatus, CompilerConfig, MibCompiler};

let config = CompilerConfig {
    output_dir: PathBuf::from("./mibs-output"),
    emit_manifest: true,
    emit_oid_index: true,
    reproducible: true,
    cache_dir: None,
    ..CompilerConfig::default()
};

let compiler = MibCompiler::new(config)
    .add_mib_dir("./mibs")?;

// Option 1: Compile by module name (resolves full IMPORTS closure)
let results = compiler.compile_modules(&["IF-MIB".to_owned()])?;

// Option 2: Compile explicit local files
// let results = compiler.compile_files(&[PathBuf::from("./mibs/IF-MIB.mib")])?;

// Option 3: Scan and compile all MIB files in a directory
// let results = compiler.compile_dir(Path::new("./mibs"))?;

for res in &results {
    match res.status {
        CompileStatus::Compiled | CompileStatus::Cached => {
            println!("{} -> {:?}", res.name, res.output_paths);
        }
        CompileStatus::Failed => {
            eprintln!("{} failed: {:?}", res.name, res.error);
        }
        CompileStatus::Missing => {
            eprintln!("{} missing (dependency: {})", res.name, res.is_dependency);
        }
    }
}
# Ok::<(), trishul_smi::TrishulError>(())
```

### `MibCompiler` Builder & Entry-Point Methods

- `MibCompiler::new(config: CompilerConfig) -> Self`
- `config(&self) -> &CompilerConfig`
- `add_reader<R: MibReader + 'static>(self, reader: R) -> Self`
- `add_reader_boxed(self, reader: Box<dyn MibReader>) -> Self`
- `with_reader_chain(self, readers: ReaderChain) -> Self`
- `add_mib_dir(self, dir: impl Into<PathBuf>) -> Result<Self, TrishulError>`
- `add_mib_zip(self, path: impl Into<PathBuf>) -> Result<Self, TrishulError>` (`#[cfg(feature = "zip")]`)
- `compile_modules(&self, mib_names: &[String]) -> Result<Vec<CompileResult>, TrishulError>`
- `compile_files(&self, paths: &[PathBuf]) -> Result<Vec<CompileResult>, TrishulError>`
- `compile_dir(&self, dir: &Path) -> Result<Vec<CompileResult>, TrishulError>`

---

## Readers (`MibReader`, `ReaderChain`, `FileReader`, `ZipReader`, `HttpReader`)

All sources implement `MibReader: Send + Sync`:

```rust
pub trait MibReader: Send + Sync {
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError>;
    fn source_name(&self) -> &str;
    fn read(&self, name: &str) -> Result<FetchedMib, TrishulError> { self.fetch(name) }
}
```

`ReaderChain` queries readers in registration order. It falls through to the next reader **only** on `TrishulError::MibNotFound`, and short-circuits immediately on size-limit, symlink/SSRF security, network, validation, or I/O errors.

```rust
use trishul_smi::{CompilerConfig, FileReader, MibReader, ReaderChain};
#[cfg(feature = "zip")]
use trishul_smi::ZipReader;
#[cfg(feature = "http")]
use trishul_smi::HttpReader;

let config = CompilerConfig::default();
let mut chain = ReaderChain::new();

// 1. Local directory (symlink-contained, TOCTOU-safe, misnamed-file header scan)
chain.push(FileReader::new("./mibs", config.max_mib_size)?);

// 2. Local ZIP archive (feature = "zip")
#[cfg(feature = "zip")]
chain.push(ZipReader::new("./vendor-mibs.zip", config.max_mib_size)?);

// 3. Remote HTTP/HTTPS templates with SSRF DNS pinning (feature = "http")
#[cfg(feature = "http")]
chain.push(HttpReader::from_config(&config)?);

let fetched = chain.fetch("IF-MIB")?;
println!("Loaded {} ({} bytes) from {}", fetched.declared_name.unwrap_or_default(), fetched.content.len(), fetched.origin);
# Ok::<(), trishul_smi::TrishulError>(())
```

---

## Direct Parsing, Validation & Sniffing

For standalone parsing or validation without dependency resolution:

```rust
use std::path::Path;
use trishul_smi::{CompileMode, is_mib_file, is_mib_source, parse_mib, validate_mib};

let source = r#"
DEMO-MIB DEFINITIONS ::= BEGIN
IMPORTS
    MODULE-IDENTITY, OBJECT-TYPE, Integer32, enterprises
        FROM SNMPv2-SMI;

demoRoot OBJECT IDENTIFIER ::= { enterprises 99999 }
demoVal OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Demo scalar."
    ::= { demoRoot 1 }
END
"#;

// Zero-allocation header check
assert!(is_mib_source(source));

// Full parse into MibModule AST
let module = parse_mib(source, CompileMode::Strict)?;
assert_eq!(module.name, "DEMO-MIB");
assert!(module.objects.contains_key("demoVal"));

// Structural validation returning ValidationResult (never panics)
let report = validate_mib(source, /* permissive = */ false);
assert!(report.valid);

// File-level zero-parse header sniff (reads at most 64 KiB)
let _is_mib: bool = is_mib_file(Path::new("./mibs/DEMO-MIB.mib"))?;
# Ok::<(), trishul_smi::TrishulError>(())
```

---

## Lower-Level Resolution (`MibResolver`) & JSON Emission (`JsonFormatter`)

Use `MibResolver` directly when you want the resolved in-memory `ClosureContext` (parsed `MibModule`s with resolved numeric `oid` / `oid_path`, `TopoResult` with Tarjan SCC cycles, and cache status) without writing files:

```rust
use trishul_smi::{
    CompilerConfig, EmitOptions, FileReader, MibResolver, emit_module_json,
};

let config = CompilerConfig {
    cache_dir: None,
    ..CompilerConfig::default()
};
let reader = FileReader::new("./mibs", config.max_mib_size)?;
let resolver = MibResolver::new(&reader, &config);

let resolved = resolver.resolve(&["IF-MIB"])?;
println!("Resolved {} modules in topo order: {:?}", resolved.context.modules.len(), resolved.topo.ordered);

if let Some(if_mib) = resolved.context.modules.get("IF-MIB") {
    let json = emit_module_json(if_mib, &resolved.context, &EmitOptions::default())?;
    println!("IF-MIB JSON IR length: {} bytes", json.len());
}
# Ok::<(), trishul_smi::TrishulError>(())
```

`MibResolver` builder overrides: `.with_cache(Option<MibCache>)`, `.with_compile_mode(CompileMode)`, `.with_include_texts(bool)`, `.with_jobs(Option<usize>)`.

---

## Semantic Linting & Local Auto-Fix

Run the 12-rule linter against a single module (`lint_module`) or a full resolved closure (`lint_closure`), and optionally compute or apply mechanical `IMPORTS` fixes (`apply_fixes`):

```rust
use std::collections::BTreeMap;
use std::path::PathBuf;
use trishul_smi::{
    CompilerConfig, FailLevel, FileReader, LintConfig, LintFormat, LintProfile,
    MibResolver, apply_fixes, lint_closure, lint_module, read_local_fix_source,
};

let config = CompilerConfig { cache_dir: None, ..CompilerConfig::default() };
let reader = FileReader::new("./mibs", config.max_mib_size)?;
let resolved = MibResolver::new(&reader, &config).resolve(&["MY-APP-MIB"])?;

let lint_cfg = LintConfig::new(LintProfile::Strict);

// Lint a single module
if let Some(module) = resolved.context.modules.get("MY-APP-MIB") {
    let diags = lint_module(module, &resolved.context, &lint_cfg, None, None);
    println!("Single-module diagnostics: {}", diags.len());
}

// Lint across the closure and format as SARIF 2.1.0
let report = lint_closure(
    &resolved.context,
    &["MY-APP-MIB".to_owned()],
    &lint_cfg,
    &resolved.source_paths,
    &BTreeMap::new(),
);
if report.has_failures(FailLevel::Error) {
    let sarif = report.format(LintFormat::Sarif)?;
    println!("{sarif}");
}

// Dry-run mechanical IMPORTS auto-fix (write = false; fail-closed unless inside allowed_dirs)
if let Some(module) = resolved.context.modules.get("MY-APP-MIB") {
    let path = PathBuf::from("./mibs/MY-APP-MIB.mib");
    let fix_source = read_local_fix_source(&path)?;
    let allowed_dirs = vec![PathBuf::from("./mibs")];
    let fix_res = apply_fixes(module, &resolved.context, &fix_source, &allowed_dirs, false)?;
    if !fix_res.diff.is_empty() {
        println!("{}", fix_res.diff);
    }
}
# Ok::<(), trishul_smi::TrishulError>(())
```

---

## Watch Mode (`MibWatcher`)

Available when the `watch` Cargo feature is enabled (on by default):

```rust
#[cfg(feature = "watch")]
{
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use trishul_smi::{CompilerConfig, MibCompiler, MibWatcher, WatchConfig};

    let compiler = MibCompiler::new(CompilerConfig::default()).add_mib_dir("./mibs")?;
    let watch_cfg = WatchConfig {
        poll_interval: Duration::from_millis(500),
        debounce_window: Duration::from_millis(300),
        watch_dirs: vec![PathBuf::from("./mibs")],
        initial_files: Vec::new(),
        initial_modules: vec!["MY-APP-MIB".to_owned()],
    };

    let mut watcher = MibWatcher::new(compiler, watch_cfg);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);

    // Stop from a signal handler or another thread:
    // stop_clone.store(true, Ordering::Release);
    let _summary = watcher.run(&stop, |event| {
        println!("Cycle {}: {} module(s), {} changed", event.cycle, event.results.len(), event.changed_paths.len());
    })?;
}
# Ok::<(), trishul_smi::TrishulError>(())
```

For manual step-by-step control (e.g., in tests or custom event loops), `MibWatcher` also exposes `run_initial_compile()`, `scan_for_changes()`, `recompile(changed, adopted)`, and `tracked_files()`.

---

## Error Handling (`TrishulError`)

All fallible APIs return `Result<T, TrishulError>`. `TrishulError` is `#[non_exhaustive]`, `Clone`, `Send`, `Sync`, `Debug`, and implements `std::error::Error` via `thiserror`:

| Variant | Key Fields | When Returned |
| --- | --- | --- |
| `MibNotFound` | `name`, `searched` | Requested MIB not found in any configured reader or cache. |
| `MibSizeLimit` | `name`, `limit_bytes`, `actual_bytes` | Source file, ZIP entry/aggregate scan, or HTTP body exceeded `max_mib_size`. |
| `Parse` | `module`, `line`, `column`, `token`, `expected`, `hint`, `excerpt` | Lexer or parser syntax error, or recursion depth exceeding `MAX_DEPTH` (`128`). |
| `CircularDependency` | `cycle` | Circular `IMPORTS` cycle representation. |
| `Network` | `url`, `status`, `message` | HTTP/TLS error, non-2xx/404 status, redirect limit exceeded, or SSRF IP block. |
| `CodeGen` | `module`, `message` | JSON IR, sidecar, or linter report serialization error, or unsafe sidecar filename. |
| `Writer` | `module`, `path`, `source: Arc<io::Error>` | Filesystem I/O error, symlink escape rejection, or ZIP path/symlink rejection. |
| `MibCache` | `path`, `message` | Cache directory creation, serialization, or atomic replace failure. |
| `InvalidMibName` | `name`, `reason` | Name failed `validate_mib_name` (empty, `> 250` bytes, path separators, `..`, NUL/control chars). |
| `InvalidUrl` | `url`, `reason` | URL failed `validate_url` or `validate_source_url` (bad scheme, userinfo, port, missing `@mib@`). |
| `InvalidConfig` | `field`, `reason` | Invalid `CompilerConfig`, unknown lint rule/profile/format, or zero timeout/size/jobs. |
