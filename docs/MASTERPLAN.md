# Master Implementation Plan: `trishul-smi-rust`

**Repository:** `https://github.com/tosumitdhaka/trishul-smi-rust`  
**Upstream Parity Target:** Python `trishul-smi` `v0.6.1` (12,224 LOC / 931 tests)  
**Companion Consumer:** `trishul-snmp-rust` `v0.2.3` (`src/mib/model.rs`, `src/mib/loader.rs`, JSON IR Schema `1.1`)  
**Toolchain Baseline:** Rust Edition `2024`, Cargo Resolver `3`, MSRV `1.88`, License `MIT`

---

## 1. Executive Overview & Design Principles

`trishul-smi-rust` is a pure-Rust, zero-`unsafe` SMIv1/SMIv2 MIB compiler, validator, linter, and PySNMP converter that produces byte-compatible **JSON IR Schema 1.1** artifacts consumed directly by `trishul-snmp-rust` (`v0.2.3+`) and Python `trishul-snmp`.

### 1.1 Goals
1. **Drop-in JSON IR v1.1 Compatibility:** Emit exact schema `1.1` JSON modules (`"generated_by": "trishul-smi"`), `manifest.json`, and `oid_index.json` sidecars that deserialize cleanly into `trishul-snmp-rust/src/mib/model.rs` and `src/mib/loader.rs`, matching the golden fixtures in `trishul-snmp-rust/fixtures/bundles/`.
2. **Strict-by-Default, Rescue-by-Opt-In:** Enforce RFC 2578, RFC 2579, and RFC 2580 by default. Provide explicit `--permissive` mode for real-world vendor MIB quirks (uppercase-initial enum/BITS labels & descriptors, trailing commas in `SEQUENCE`, empty hex literals) while recording `compile_mode` and `parser_warnings` provenance.
3. **Zero-`unsafe`, Lightweight, Deterministic:** Enforce `#![forbid(unsafe_code)]` across the workspace, avoid C FFI (`libnetsnmp`), avoid proc-macro parser tax, and guarantee deterministic output across OSes, thread counts, and runs (`--reproducible` fixes `generated_at` to `"1970-01-01T00:00:00Z"`).
4. **Hand-Written Lexer & Recursive-Descent Parser:** Operate directly on `&[u8]` with 256-byte lookup tables and `memchr` acceleration for deterministic error recovery, `--` dual-terminator ASN.1 comments, quote/comment-safe `MACRO..END` stripping with line-preserving spans, and rich `ParseError` diagnostics.
5. **Full Feature Parity + Rust-Native Speedups:** Port all Python `trishul-smi` capabilities (readers with SSRF/zip-bomb/symlink/TOCTOU defenses, BFS resolver, Kahn/Tarjan dependency graph, O(N) OID resolver, SHA-256/TTL cache, 12-rule linter with local-only `--fix`/`--diff` and SARIF 2.1.0, debounced watch mode, PySNMP converter, `tsmi` CLI) plus optional `rayon` parallel parsing and `postcard` binary cache for sub-millisecond cold loads.
6. **Ecosystem Alignment with `trishul-snmp-rust`:** Mirror `trishul-snmp-rust`'s workspace layout (root `trishul-smi` crate + `crates/tsmi` alias crate), release profile, lint rules, and CI matrix.

### 1.2 Non-Goals
- **No SNMP Wire Protocol / BER-DER Codec:** Network polling and ASN.1 BER/DER live in `trishul-snmp-rust`.
- **No Bundled MIB Files:** Mirrors Python `trishul-smi`; tracks `BASE_MIBS` (10 names) and `WELL_KNOWN_OIDS` (21 roots) without shipping RFC MIB text files in the library binary.
- **No Parser Generators or Unsafe C FFI:** Do not use `pest`, `nom`, `chumsky`, `tree-sitter`, `netsnmp-sys`, or `bincode` (RUSTSEC-2025-0141 unmaintained).
- **No Process-Lifetime String Interning:** Never intern `DESCRIPTION` text; avoid `ustr`.
- **No Remote/Archive Mutation in `--fix`:** Linter auto-fix modifies only local `--mib-dir` files, never HTTP or ZIP sources.

### 1.3 Pairing Contract with `trishul-snmp-rust` (`v0.2.3`)
`trishul-snmp-rust/src/mib/model.rs` and `src/mib/loader.rs` enforce strict structural invariants on compiled MIB JSON:
- `"schema_version"` MUST be `"1.1"`.
- `"generated_by"` MUST be the literal string `"trishul-smi"` (never `"trishul-smi-rust"`).
- `"module"` and `"generated_by"` MUST be non-empty strings.
- `"module_metadata"` MUST be a JSON object (`{}` when empty).
- `"imports"`, `"objects"`, `"notifications"`, and `"types"` MUST be JSON objects (`{}` when empty) — **never `null`**.
- Every node MUST include `object_type`, `class` (via `OBJECT_TYPE_TO_CLASS`), and `oid_path: Vec<u32>`. If `oid` is present, it MUST match `oid_path` joined by `.` exactly; if unresolved, `oid` MUST be omitted and `oid_path` MUST be `[]`.
- Notifications default `nodetype` to `"notification"`; `OBJECT-TYPE` nodes classify `nodetype` as `scalar | table | row | column`.
- `enums` maps `String -> i64`, resolved both inline and through `TEXTUAL-CONVENTION` / type-assignment chains.
- `oid_path` arrays serialize as compact single-line integer arrays (`[1, 3, 6, 1, 2, 1, 1]`).
- `oid_index.json` keys are sorted numerically by OID arc tuple and every entry includes `module`, `object`, `class`, `object_type`, and (for `OBJECT-TYPE`) `nodetype`.

---

## 2. Workspace & Module Architecture

### 2.1 Cargo Workspace Layout
Mirrors `trishul-snmp-rust` without duplicate binary target collisions:

```text
trishul-smi-rust/
├── Cargo.toml                    # Workspace root + `trishul-smi` library & sole `tsmi` binary (`required-features = ["cli"]`)
├── Cargo.lock                    # Committed for reproducible CI (`--locked`)
├── deny.toml                     # cargo-deny license/advisory/ban policy
├── LICENSE                       # MIT
├── README.md
├── CHANGELOG.md
├── docs/
│   └── MASTERPLAN.md
├── crates/
│   └── tsmi/
│       ├── Cargo.toml            # Library-only alias crate re-exporting `trishul-smi` (avoids `tsmi` bin collision)
│       └── src/
│           └── lib.rs
├── src/
│   ├── lib.rs                    # `#![forbid(unsafe_code)]`, public API re-exports
│   ├── bin/
│   │   └── tsmi.rs               # Sole `tsmi` binary target, gated on `required-features = ["cli"]`
│   ├── error.rs                  # Flat `TrishulError` hierarchy
│   ├── constants.rs              # `BASE_MIBS` (10), `WELL_KNOWN_OIDS` (21), `OBJECT_TYPE_TO_CLASS`, schema versions
│   ├── config.rs                 # `CompilerConfig`, `validate_mib_name`, `validate_source_url`
│   ├── model.rs                  # `Span`, `MibModule`, `MibObject`, `MibType`, `ClosureContext`, `CompileResult`, `ValidationResult`, `TopoResult`
│   ├── lexer.rs                  # `&[u8]` LUT + `memchr` lexer
│   ├── sniffer.rs                # Zero-parse `is_mib_source`, `is_mib_file`
│   ├── macro_strip.rs            # Quote/comment-safe `MACRO..END` stripper + symbol harvester
│   ├── parser.rs                 # Recursive-descent SMIv1/v2 parser + `validate_mib`
│   ├── reader/
│   │   ├── mod.rs                # `MibReader` trait + `ReaderChain`
│   │   ├── file.rs               # `FileReader` (symlink containment, TOCTOU-safe read, Latin-1 fallback)
│   │   ├── zip.rs                # `ZipReader` (feature = `zip`, nested budget, zip-bomb defense)
│   │   └── http.rs               # `HttpReader` (feature = `http`, SSRF DNS pinning, manual redirects, backoff)
│   ├── dependency.rs             # Kahn's min-heap topo sort + Tarjan's SCC
│   ├── oid_resolver.rs           # O(N) BFS parent-chain OID resolution
│   ├── cache.rs                  # JSON v2 cache (SHA-256 + TTL + atomic replace) + optional `postcard`
│   ├── resolver.rs               # `MibResolver` BFS import closure, alias reconciliation, offline fallback
│   ├── emitter.rs                # JSON IR v1.1 serializer + custom compact-array formatter
│   ├── sidecar.rs                # `manifest.json` and `oid_index.json` emitters
│   ├── linter/
│   │   ├── mod.rs                # Engine, profiles (`core`, `strict`), diagnostic types
│   │   ├── rules.rs              # All 12 lint rules
│   │   ├── fixer.rs              # Local-only `--fix` / `--diff` engine
│   │   └── format.rs             # `text`, `json`, `sarif` (SARIF 2.1.0) formatters
│   ├── convert/
│   │   ├── mod.rs
│   │   └── pysnmp_reader.rs      # Feature = `convert`, pure-Rust PySNMP `.py` -> Schema 1.1 JSON
│   ├── watch.rs                  # Feature = `watch`, debounced `(mtime_ns, size)` polling watcher
│   ├── compiler.rs               # High-level `Compiler` facade
│   └── cli.rs                    # Feature = `cli`, `clap` derive CLI (`version|compile|lint|check|convert`)
├── tests/
│   ├── fixtures/
│   │   ├── golden/               # Golden JSON bundles from `trishul-snmp-rust/fixtures/bundles/`
│   │   └── mibs/                 # Source `.mib` files (golden + transitive deps + strict/permissive/cycle tests)
│   ├── lexer_tests.rs
│   ├── parser_tests.rs
│   ├── reader_security_tests.rs
│   ├── resolver_oid_tests.rs
│   ├── golden_parity_tests.rs
│   ├── linter_tests.rs
│   ├── convert_tests.rs
│   ├── watch_tests.rs
│   ├── cli_tests.rs
│   └── property_tests.rs         # `proptest` invariants
├── benches/
│   └── compile_bench.rs          # Criterion benchmarks (4 corpora × `texts=ON/OFF`)
└── fuzz/                         # Excluded from workspace (`exclude = ["fuzz"]`)
    ├── Cargo.toml
    └── fuzz_targets/
        ├── fuzz_lexer.rs
        ├── fuzz_parser.rs
        ├── fuzz_resolver.rs
        └── fuzz_pysnmp_convert.rs
```

> **Binary Target Design:** Root `Cargo.toml` defines `[[bin]] name = "tsmi"` (`path = "src/bin/tsmi.rs"`, `required-features = ["cli"]`), while `crates/tsmi` is a library-only alias crate (`pub use trishul_smi::*;`) with no `[[bin]]` target. This prevents Cargo `output filename collision` warnings/errors during `cargo build --workspace` and allows `cargo check --workspace --no-default-features` to pass cleanly in Phase 1.

### 2.2 Workspace Settings & Release Profile
```toml
[workspace]
resolver = "3"
members = [".", "crates/tsmi"]
exclude = ["fuzz"]

[workspace.package]
edition = "2024"
rust-version = "1.88"
license = "MIT"
repository = "https://github.com/tosumitdhaka/trishul-smi-rust"

[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 1
strip = "symbols"
panic = "unwind"

[workspace.lints.rust]
unsafe_code = "forbid"
missing_docs = "warn"

[workspace.lints.clippy]
pedantic = { level = "warn", priority = -1 }
unwrap_used = "deny"
expect_used = "deny"
panic = "deny"
```
*(Test modules may allow `unwrap_used`/`expect_used` via `#[cfg_attr(test, allow(...))]` where ergonomic, while production library and CLI code remain strictly panic-free.)*

### 2.3 Feature Flags
| Feature | Default | Dependencies Enabled | Purpose |
| --- | --- | --- | --- |
| `cli` | Yes | `clap` | `tsmi` CLI binary and argument parser |
| `zip` | Yes | `zip` (pure-Rust deflate) | `ZipReader` for `.zip` MIB archives |
| `parallel` | Yes | `rayon` | Parallel file parsing prior to deterministic sequential resolution |
| `watch` | Yes | *(std only)* | Debounced `(mtime_ns, size)` polling watch mode |
| `convert` | Yes | *(std only)* | Pure-Rust PySNMP `.py` to Schema 1.1 JSON converter |
| `http` | No | `reqwest` (rustls, blocking, no defaults) | `HttpReader` with `@mib@` URL templates & SSRF defense |
| `binary-cache` | No | `postcard` | Optional sub-millisecond compact binary cache alongside JSON v2 cache |
| `full` | No | All of the above | Convenience meta-feature for CI & power users |

- `--no-default-features` compiles cleanly as a minimal core library (lexer, parser, file reader, resolver, OID resolver, JSON IR v1.1 emitter, linter).
- When `tsmi` is built with `--no-default-features --features cli`, subcommands/flags requiring disabled optional features (`--watch`, `convert`, `--online`, `--mib-zip`) are cleanly gated via `#[cfg(feature = "...")]` and return a clear exit-code `2` message explaining which Cargo feature to enable.

### 2.4 Dependencies & Rationale
| Crate | Version | Scope | Rationale |
| --- | --- | --- | --- |
| `memchr` | `2` | Core | SIMD-accelerated scanning for `DESCRIPTION` quotes and `--` comments |
| `serde` | `1` (`derive`) | Core | Serialization of JSON IR v1.1, cache, SARIF, sidecars |
| `serde_json` | `1` | Core | Schema 1.1 JSON emission & custom compact integer-array formatter |
| `thiserror` | `2` | Core | Ergonomic flat `TrishulError` hierarchy |
| `sha2` | `0.10` | Core | SHA-256 `source_fingerprint` for cache invalidation |
| `foldhash` | `0.1` | Core | Fast internal hash maps (`BTreeMap` used wherever deterministic JSON order is needed) |
| `smallvec` | `1` (`serde`) | Core | Compact inline storage for short OID paths / token scratch buffers |
| `clap` | `4` (`derive`) | `cli` | CLI matching `trishul-snmp-rust` (`disable_version_flag = true` + `version` subcommand) |
| `zip` | `2` (`deflate`, no default features) | `zip` | Pure-Rust ZIP archive reading without C dependencies |
| `reqwest` | `0.12` (`blocking`, `rustls-tls`, no default features) | `http` | Pure-Rust TLS HTTP client with `reqwest::dns::Resolve` pinning & manual redirects |
| `rayon` | `1` | `parallel` | Bounded parallel file parsing |
| `postcard` | `1` (`use-std`) | `binary-cache` | Safe, maintained compact binary cache (replaces unmaintained `bincode`) |
| `criterion` | `0.5` | Dev | Benchmarks matching Python `docs/benchmarks.md` 4 corpora |
| `proptest` | `1` | Dev | Property-based testing (OID round-trip, parser no-panic, topo determinism) |
| `tempfile` | `3` | Dev | Hermetic temp dirs for file/cache/watch/fixer tests |

### 2.5 Acyclic Module Dependency DAG
Every layer may only import from strictly lower layers (zero cycles):

```text
Layer 0: error, constants, config
Layer 1: model (includes ClosureContext, TopoResult, ValidationResult, EmitOptions)
Layer 2: lexer, sniffer, macro_strip
Layer 3: parser, reader (file, zip, http)
Layer 4: dependency, oid_resolver, cache
Layer 5: resolver, emitter, sidecar
Layer 6: linter (rules, fixer, format), convert, compiler, watch
Layer 7: cli (src/bin/tsmi.rs)
```
*(Notice: `emitter` and `sidecar` in Layer 5 depend only on Layers 0–4 and `model::ClosureContext`, never on `resolver`. `linter` and `convert` in Layer 6 can freely call `resolver`, `emitter`, and `oid_resolver` from Layers 4–5 without any cycle.)*

---

## 3. Core Constants, Data Model & JSON IR v1.1 Contract

### 3.1 Verified Constants (`src/constants.rs`)
Exact parity with `trishul_smi/parser/_constants.py` and `trishul_smi/resolver/oid_resolver.py`:

- **`BASE_MIBS` (10 modules):**
  1. `"SNMPv2-SMI"`
  2. `"SNMPv2-TC"`
  3. `"SNMPv2-CONF"`
  4. `"SNMPv2-MIB"`
  5. `"SNMPv2-SMI-v1"`
  6. `"SNMPv2-TC-v1"`
  7. `"RFC1155-SMI"`
  8. `"RFC1213-MIB"`
  9. `"RFC-1212"`
  10. `"RFC-1215"`

- **`WELL_KNOWN_OIDS` (21 roots):**
  ```rust
  pub const WELL_KNOWN_OIDS: &[(&str, &[u32])] = &[
      ("iso", &[1]),
      ("ccitt", &[0]),
      ("joint-iso-ccitt", &[2]),
      ("org", &[1, 3]),
      ("dod", &[1, 3, 6]),
      ("internet", &[1, 3, 6, 1]),
      ("directory", &[1, 3, 6, 1, 1]),
      ("mgmt", &[1, 3, 6, 1, 2]),
      ("mib-2", &[1, 3, 6, 1, 2, 1]),
      ("transmission", &[1, 3, 6, 1, 2, 1, 10]),
      ("experimental", &[1, 3, 6, 1, 3]),
      ("private", &[1, 3, 6, 1, 4]),
      ("enterprises", &[1, 3, 6, 1, 4, 1]),
      ("security", &[1, 3, 6, 1, 5]),
      ("snmpV2", &[1, 3, 6, 1, 6]),
      ("snmpDomains", &[1, 3, 6, 1, 6, 1]),
      ("snmpProxys", &[1, 3, 6, 1, 6, 2]),
      ("snmpModules", &[1, 3, 6, 1, 6, 3]),
      ("snmpMIB", &[1, 3, 6, 1, 6, 3, 1]),
      ("snmpMIBObjects", &[1, 3, 6, 1, 6, 3, 1, 1]),
      ("snmpTraps", &[1, 3, 6, 1, 6, 3, 1, 1, 5]),
  ];
  ```

- **Schema & Reproducibility Constants:**
  - `JSON_IR_SCHEMA_VERSION = "1.1"`
  - `GENERATED_BY = "trishul-smi"`
  - `CACHE_SCHEMA_VERSION = 2`
  - `REPRODUCIBLE_GENERATED_AT = "1970-01-01T00:00:00Z"`

### 3.2 `CompilerConfig` (`src/config.rs`)
Exact defaults matching `trishul_smi/config.py`:
- `sources: Vec<String>` — default: `["https://mibs.pysnmp.com/asn1/@mib@", "https://mibbrowser.online/mibs/@mib@.mib"]`
- `output_dir: PathBuf` — default: `"./mibs-output"`
- `formats: Vec<String>` — default: `["json"]`
- `http_timeout: Duration` — default: `Duration::from_secs(30)` (must be > 0)
- `http_retries: u32` — default: `3`
- `cache_dir: Option<PathBuf>` — default: `Some($HOME/.cache/trishul-smi)`
- `cache_ttl_days: u64` — default: `7` (`0` = never expire)
- `max_mib_size: usize` — default: `10 * 1024 * 1024` (10 MiB, must be > 0)
- `no_texts: bool` — default: `false`
- `emit_manifest: bool` — default: `false`
- `emit_oid_index: bool` — default: `false`
- `dry_run: bool` — default: `false`
- `reproducible: bool` — default: `false`
- `permissive: bool` — default: `false`
- `poll_interval: Duration` — default: `Duration::from_millis(500)`
- `debounce_window: Duration` — default: `Duration::from_millis(300)`
- `jobs: Option<usize>` — default: `None` (uses `rayon` default or sequential if 1)

### 3.3 Core Rust Types (`src/model.rs` & `src/error.rs`)
- **`Span`:** `#[derive(Copy, Clone, Debug, PartialEq, Eq)] pub struct Span { pub start: u32, pub end: u32 }` (8 bytes).
- **`TrishulError`** (`src/error.rs`):
  - `MibNotFound { name: String, searched: Vec<String> }`
  - `MibSizeLimit { name: String, limit_bytes: u64, actual_bytes: Option<u64> }`
  - `Parse { module: Option<String>, line: usize, column: usize, token: String, expected: Vec<String>, hint: Option<String>, excerpt: String }`
  - `CircularDependency { cycle: Vec<String> }`
  - `Network { url: String, status: Option<u16>, message: String }`
  - `CodeGen { module: String, message: String }`
  - `Writer { module: String, path: PathBuf, source: std::io::Error }`
  - `MibCache { path: PathBuf, message: String }`
  - `InvalidMibName { name: String, reason: String }`
  - `InvalidUrl { url: String, reason: String }`
- **`MibLanguage`:** `SmiV1` (`"SMIv1"`) | `SmiV2` (`"SMIv2"`).
- **`CompileMode`:** `Strict` (`"strict"`) | `Permissive` (`"permissive"`).
- **`Revision`:** `{ date: String, description: Option<String> }`.
- **`IndexItem`:** `{ object: String, implied: bool }`.
- **`MibModule`:**
  - `name: String`, `language: MibLanguage`, `imports: BTreeMap<String, Vec<String>>`, `objects: BTreeMap<String, MibObject>`, `types: BTreeMap<String, MibType>`, `notifications: BTreeMap<String, MibObject>`, `organization: Option<String>`, `contactinfo: Option<String>`, `lastupdated: Option<String>`, `revisions: Vec<Revision>`, `description: Option<String>`, `warnings: Vec<String>`, `parser_warnings: Vec<String>`, `aliases: BTreeMap<String, String>`, `macro_body_symbols: BTreeSet<String>`, `referenced_symbols: BTreeSet<String>`.
- **`MibObject`:**
  - `name: String`, `oid: Option<String>`, `oid_path: Vec<u32>`, `object_type: String`, `nodetype: Option<String>`, `syntax: Option<String>`, `max_access: Option<String>`, `status: Option<String>`, `description: Option<String>`, `reference: Option<String>`, `index: Vec<IndexItem>`, `augments: Option<String>`, `oid_parent: Option<String>`, `oid_subids: Vec<u32>`, `constraints: Vec<Constraint>`, `enums: BTreeMap<String, i64>`, `units: Option<String>`, `members: Vec<String>`, `enterprise: Option<String>`, `trap_number: Option<u32>`, `defval: Option<String>`, `span: Span`.
- **`MibType`:**
  - `name: String`, `base_type: Option<String>`, `constraints: Vec<Constraint>`, `enums: BTreeMap<String, i64>`, `description: Option<String>`, `display_hint: Option<String>`, `status: Option<String>`, `is_textual_convention: bool`, `span: Span`.
  - Emitted JSON `"class"` is `"textualconvention"` when `is_textual_convention == true`, and `"typeassignment"` otherwise.
- **`Constraint`:** `{ kind: String, data: serde_json::Value }` (`size`, `range`, `subtype`).
- **`ClosureContext`:** `{ modules: BTreeMap<String, MibModule>, aliases: BTreeMap<String, String> }`.
- **`TopoResult`:** `{ ordered: Vec<String>, cycles: Vec<Vec<String>> }`.
- **`ValidationResult`:** `{ valid: bool, path: PathBuf, module_name: Option<String>, dialect: Option<MibLanguage>, warnings: Vec<String>, error: Option<String>, hint: Option<String> }`.
- **`EmitOptions`:** `{ include_texts: bool, reproducible: bool, compile_mode: CompileMode, producer_version: String }`.
- **`CompileResult`:** `name`, `status` (`Compiled | Cached | Failed | Missing`), `output_paths: Vec<PathBuf>`, `warnings: Vec<String>`, `error: Option<String>`, `is_dependency: bool`, `missing_dependencies: Vec<String>`, `source_path: Option<String>`.

### 3.4 `OBJECT_TYPE_TO_CLASS` Mapping (`src/constants.rs`)
| SMI `object_type` | JSON IR `class` | Default `nodetype` |
| --- | --- | --- |
| `OBJECT-TYPE` | `objecttype` | `scalar` / `table` / `row` / `column` |
| `MODULE-IDENTITY` | `moduleidentity` | *(omitted)* |
| `OBJECT-IDENTITY` | `objectidentity` | *(omitted)* |
| `NOTIFICATION-TYPE` | `notificationtype` | `notification` |
| `TRAP-TYPE` | `traptype` | `notification` |
| `OBJECT-GROUP` | `objectgroup` | *(omitted)* |
| `NOTIFICATION-GROUP` | `notificationgroup` | *(omitted)* |
| `MODULE-COMPLIANCE` | `modulecompliance` | *(omitted)* |
| `AGENT-CAPABILITIES` | `agentcapabilities` | *(omitted)* |
| `OBJECT IDENTIFIER` | `objectidentifier` | *(omitted)* |

### 3.5 JSON IR v1.1 Serialization Rules (`src/emitter.rs`)
1. **Non-null collections:** `module_metadata`, `imports`, `objects`, `notifications`, `types` always serialize as `{}` when empty.
2. **Deterministic `imports`:** Sort and deduplicate each module's imported symbol list in `emitter.rs` before serialization.
3. **Compact `oid_path`:** Custom `serde_json::ser::Formatter` (`CompactIntArrayFormatter`) keeps arrays of integers on a single line (`[1, 3, 6, 1, 2, 1]`) while pretty-printing objects with 2-space indentation.
4. **SMI Date Conversion:** Convert 10-digit (`YYMMDDHHMMZ`, pivot `>= 70` -> `19YY`, `< 70` -> `20YY`) and 12-digit (`YYYYMMDDHHMMZ`) SMI timestamps to ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`); preserve unparseable strings verbatim with a warning.
5. **Description Normalization:** Collapse runs of whitespace/newlines into single spaces and trim edges. When `include_texts = false` (`--no-texts`), omit `description`, `organization`, `contact_info`, and revision `description` fields.
6. **TC-Chain Enum Resolution:** If an object's `syntax` references a local or imported `TEXTUAL-CONVENTION` / type assignment (transitively, cycle-guarded) that defines `enums`, populate `enums` on the emitted object node as well.
7. **Permissive Provenance:** When compiled in permissive mode or when warnings exist, include `"compile_mode": "permissive"` and `"warnings": [...]`.

### 3.6 Sidecars (`src/sidecar.rs`)
Verified against `trishul_smi/output/json_bundle.py` and `trishul-snmp-rust/src/mib/loader.rs`:
- **`manifest.json`:** Contains `schema_version: "1.1"`, `producer_version`, `generated_by: "trishul-smi"`, `generated_at`, `modules: [{ "module": "<NAME>", "file": "<SAFE_FILENAME>.json" }]` (containment-verified: no `/`, `\`, `..`; optional `compile_mode`/`warning_count` when permissive), and optional `sidecars: { "oid_index": "oid_index.json" }`.
- **`oid_index.json`:**
  - Top-level object: `schema_version`, `producer_version`, `generated_by`, `generated_at`, `oids`.
  - **Key ordering:** Keys in `oids` are sorted **numerically by OID arc tuple** (`Vec<u32>`), NOT lexicographically (e.g. `"1.3.6.1.2.1.2"` sorts before `"1.3.6.1.2.1.10"`).
  - **`OidIndexEntry` schema:**
    ```json
    {
      "module": "IF-MIB",
      "object": "ifNumber",
      "class": "objecttype",
      "object_type": "OBJECT-TYPE",
      "nodetype": "scalar"
    }
    ```
    (`nodetype` is included when `object_type == "OBJECT-TYPE"` and omitted for notifications/other nodes; duplicate OIDs across modules are dropped from the index with an explicit warning).

---

## 4. Phased Implementation Roadmap

### Phase 1: Workspace Scaffold, Config, Constants, Errors & Core Models
**Files to create:**
- `Cargo.toml`, `crates/tsmi/Cargo.toml`, `crates/tsmi/src/lib.rs`
- `src/lib.rs`, `src/error.rs`, `src/constants.rs`, `src/config.rs`, `src/model.rs`
- `deny.toml`, `.gitignore`

**Concrete Deliverables & APIs:**
- Workspace configured with `resolver = "3"`, `edition = "2024"`, `rust-version = "1.88"`, `#![forbid(unsafe_code)]`, `clippy::pedantic`, `unwrap_used = "deny"`.
- `[[bin]] name = "tsmi"` (`required-features = ["cli"]`) on root crate only; `crates/tsmi` is a library-only alias crate.
- `validate_mib_name(&str) -> Result<(), TrishulError>` enforcing `^[A-Za-z0-9][A-Za-z0-9._-]*$` and `len <= 250`, rejecting path separators, NUL bytes, and `..`.
- `validate_source_url(&str) -> Result<(), TrishulError>` validating scheme (`http`/`https`), host presence, and `@mib@` template placeholder.
- Exact `BASE_MIBS` (10), `WELL_KNOWN_OIDS` (21), `OBJECT_TYPE_TO_CLASS`, `JSON_IR_SCHEMA_VERSION = "1.1"`, `CACHE_SCHEMA_VERSION = 2`, `REPRODUCIBLE_GENERATED_AT = "1970-01-01T00:00:00Z"`.
- Full `CompilerConfig` with verified defaults and all Layer 1 models (`MibModule`, `MibObject`, `MibType`, `ClosureContext`, `TopoResult`, `ValidationResult`, `EmitOptions`, `CompileResult`).

**Acceptance Criteria & Verification:**
```bash
cargo fmt --all -- --check
cargo check --workspace --no-default-features
cargo check --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --no-default-features
```
Unit tests cover all 21 `WELL_KNOWN_OIDS` paths, all 10 `BASE_MIBS`, `validate_mib_name` edge cases (empty, leading dot/hyphen, 250 vs 251 chars, `../etc`, NUL byte), and `CompilerConfig` validation.

**Adversarial Review Focus:**
- Verify zero `unsafe` anywhere and zero `unwrap()`/`expect()`/`panic!()` in `src/`.
- Verify `--no-default-features` pulls in zero CLI/HTTP/ZIP/rayon crates and passes `cargo check --workspace --no-default-features`.
- Verify `validate_mib_name` rejects Windows reserved tricks (`..`, `/`, `\`, control chars).

---

### Phase 2: High-Speed Lexer, Structural Sniffer & `MACRO..END` Preprocessor
**Files to create:**
- `src/lexer.rs`
- `src/sniffer.rs`
- `src/macro_strip.rs`
- `tests/lexer_tests.rs`

**Concrete Deliverables & APIs:**
- `Lexer<'src>` operating on `&'src [u8]` with `usize` cursor, 256-byte ASCII classification LUT (`const CHAR_CLASS: [u8; 256]`), and `memchr::memchr` / `memchr::memchr2`:
  - ASN.1 `--` dual-terminator comments (ends at newline OR next `--` on the same line).
  - Double-quoted strings (`"..."`) spanning multiple lines with fast `memchr(b'"', ...)` scan.
  - Hex (`'0A1B'H`/`'0A1B'h`) and binary (`'0101'B`/`'0101'b`) string literals, including empty `''H` detection.
  - Punctuation: `::=`, `..`, `{`, `}`, `(`, `)`, `[`, `]`, `,`, `;`, `:`, `|`.
  - Identifiers (preserving hyphenated SMI identifiers like `MODULE-IDENTITY`, `mib-2`, `ifEntry`), signed/unsigned integers.
  - Line/column offset index for O(log L) span-to-`(line, col)` resolution and source excerpt generation.
- `sniffer::is_mib_source(bytes: &[u8]) -> bool` and `sniffer::is_mib_file(path: &Path) -> Result<bool, TrishulError>`.
- `macro_strip::strip_macros(src: &str) -> MacroStripResult { cleaned: Cow<'_, str>, macro_body_symbols: BTreeSet<String> }`: strips `MACRO ::= BEGIN ... END` bodies while replacing non-newline bytes with spaces so every line number and byte offset after a `MACRO` block is preserved identically.

**Acceptance Criteria & Verification:**
```bash
cargo test --test lexer_tests
cargo clippy --workspace --all-targets -- -D warnings
```
- Dual-terminator comment tests: `-- comment -- IDENTIFIER`, `-- comment to EOL\n`, `----` (4 hyphens = empty comment), `--` inside `"..."` string.
- `MACRO..END` tests: line numbers of tokens after `MACRO` match original source 1-for-1; `END` inside a quoted string or comment inside a `MACRO` does not terminate the macro early.
- Sniffer rejects Python/JSON/HTML/binary files and accepts SMIv1/SMIv2 modules with leading comments.

**Adversarial Review Focus:**
- UTF-8 safety: verify slicing `&src[span.start..span.end]` can never panic on multi-byte UTF-8 characters inside `DESCRIPTION` strings or comments.
- Unterminated string literals, unterminated `MACRO` blocks, trailing `--` at EOF without newline.

---

### Phase 3: Recursive-Descent SMIv1/SMIv2 Parser & Diagnostics
**Files to create:**
- `src/parser.rs`
- `tests/parser_tests.rs`
- `tests/fixtures/mibs/` (unit test fixtures covering SMIv1, SMIv2, permissive vendor quirks, syntax errors)

**Concrete Deliverables & APIs:**
- `parse_mib(source: &str, mode: CompileMode) -> Result<MibModule, TrishulError>`
- `validate_mib(source: &str, mode: CompileMode) -> ValidationResult` (parse-only structural validation).
- Complete SMIv1 + SMIv2 recursive-descent grammar with explicit `depth: usize` guarded by `const MAX_DEPTH: usize = 128`:
  - Module header: `<Name> DEFINITIONS ::= BEGIN ... END`, `EXPORTS`, `IMPORTS <sym, ...> FROM <Mod>;`.
  - Dialect auto-detection (`SMIv1` vs `SMIv2`).
  - Definitions: `MODULE-IDENTITY`, `OBJECT-IDENTITY`, `OBJECT-TYPE`, `NOTIFICATION-TYPE`, `TEXTUAL-CONVENTION`, `OBJECT-GROUP`, `NOTIFICATION-GROUP`, `MODULE-COMPLIANCE`, `AGENT-CAPABILITIES`, `TRAP-TYPE`, `OBJECT IDENTIFIER`, `SEQUENCE { ... }`, `CHOICE { ... }`, type assignments.
  - Clauses: `SYNTAX` (`INTEGER { ... }`, `BITS { ... }`, `SEQUENCE OF`, `OCTET STRING`, `SIZE`, range/union constraints), `MAX-ACCESS`/`ACCESS`, `STATUS`, `DESCRIPTION`, `REFERENCE`, `UNITS`, `DISPLAY-HINT`, `INDEX { [IMPLIED] ... }`, `AUGMENTS { ... }`, `DEFVAL { ... }`, `OBJECTS { ... }`, `NOTIFICATIONS { ... }`, `ENTERPRISE`, `VARIABLES`, `REVISION`, `LAST-UPDATED`, `ORGANIZATION`, `CONTACT-INFO`.
  - Strict vs Permissive mode: strict rejects uppercase-initial enum/BITS labels & descriptors, trailing commas in `SEQUENCE`, and empty hex literals `''H`; permissive rescues them and records `parser_warnings`.
  - `referenced_symbols` harvesting and rich `ParseError` formatting (`line`, `column`, `token`, `expected`, 3-line `excerpt`, `hint`).

**Acceptance Criteria & Verification:**
```bash
cargo test --test parser_tests
cargo clippy --workspace --all-targets -- -D warnings
```
- Parses standard SMIv1/SMIv2 MIBs cleanly in strict mode.
- Strict mode rejects each vendor quirk with accurate line/col and `--permissive` hint; permissive mode parses them with populated `parser_warnings`.
- Deeply nested parentheses/braces (`depth > 128`) return `Err(TrishulError::Parse)` without stack overflow.

**Adversarial Review Focus:**
- Ambiguous OID assignments (`{ iso org(3) dod(6) 1 }`, `{ mib-2 2 }`, `{ 1 3 6 1 }`).
- `TRAP-TYPE` SMIv1 syntax (`ENTERPRISE`, `VARIABLES`, `::= 6`) vs `NOTIFICATION-TYPE` SMIv2 syntax.
- `DEFVAL` with nested braces `{ { flag1, flag2 } }` or negative integers `{ -1 }`.
- Zero panics on truncated files at every grammar production.

---

### Phase 4: Hardened Readers (`FileReader`, `ZipReader`, `HttpReader`) & `ReaderChain`
**Files to create:**
- `src/reader/mod.rs`
- `src/reader/file.rs`
- `src/reader/zip.rs`
- `src/reader/http.rs`
- `tests/reader_security_tests.rs`

**Concrete Deliverables & APIs:**
- `MibSource { content: String, origin: String, fingerprint: String, is_local_file: bool, local_path: Option<PathBuf> }`
- `trait MibReader: Send + Sync { fn read(&self, name: &str) -> Result<MibSource, TrishulError>; }`
- `ReaderChain`: tries readers in configured order; continues on `MibNotFound`, short-circuits on `MibSizeLimit` / `Network` / security errors.
- **`FileReader`:**
  - Probes extensions `["", ".mib", ".txt", ".my"]`.
  - Canonicalizes root directory and target path; rejects any symlink escaping the configured `--mib-dir` root.
  - TOCTOU-safe read: opens file handle once, reads via `.take(max_size + 1)`; if `buf.len() > max_size`, returns `TrishulError::MibSizeLimit`.
  - Decoding: `String::from_utf8(buf)` with lossless Latin-1 (`ISO-8859-1`) fallback.
- **`ZipReader` (`#[cfg(feature = "zip")]`):**
  - Searches archive entries matching MIB name + extensions, plus recursive nested `.zip` archives.
  - Enforces per-entry `.take(max_size + 1)` (ignoring spoofed headers), `MAX_NESTED_ZIPS = 32`, `MAX_ZIP_DEPTH = 5`, and **4x aggregate nested scan budget** (`4 * max_size`).
  - Rejects path-traversal entry names (`..`, absolute paths).
- **`HttpReader` (`#[cfg(feature = "http")]`):**
  - Supports `@mib@` URL templates (with URL-encoded validated MIB name).
  - **SSRF Defense & DNS Pinning:** Implements a custom `reqwest::dns::Resolve` resolver that resolves host DNS explicitly, validates every resolved IP against the blocklist (loopback, RFC 1918, ULA, link-local, multicast, unspecified, documentation, CGNAT `100.64.0.0/10`, IPv4-mapped `::ffff:0:0/96`, 6to4 `2002::/16`, Teredo `2001:0000::/32`, NAT64 `64:ff9b::/96`), and pins the validated IP for the connection so DNS rebinding cannot occur.
  - **Manual Redirect Validation:** Disables automatic redirects in `reqwest`, follows up to `MAX_REDIRECTS = 5` manually, re-validating scheme and SSRF IP/DNS pinning on every hop (including redirects to different hosts).
  - Exponential backoff retries on transient 5xx / transport errors.
  - Maps HTTP 404/410 -> `TrishulError::MibNotFound`; 5xx/timeout/TLS/transport -> `TrishulError::Network`; body streaming capped at `max_size + 1`.

**Acceptance Criteria & Verification:**
```bash
cargo test --all-features --test reader_security_tests
cargo clippy --workspace --all-targets --all-features -- -D warnings
```
- Symlink escape test, `max_size + 1` TOCTOU test, Latin-1 fallback test.
- Zip-bomb test (exceeding `max_size`, `MAX_NESTED_ZIPS`, `MAX_ZIP_DEPTH = 5`, and 4x aggregate budget).
- SSRF unit tests verify all blocked IPv4/IPv6 ranges and redirect-to-localhost blocking against a local mock `TcpListener`.

**Adversarial Review Focus:**
- DNS rebinding across redirects to different hostnames (custom `reqwest::dns::Resolve` validates every hop).
- Zip entry `size()` header spoofing (always bounded by `.take(max_size + 1)`).
- Windows `\\?\` prefix normalization in symlink containment checks.

---

### Phase 5: Dependency Graph, OID Resolver, Cache & `MibResolver`
**Files to create:**
- `src/dependency.rs`
- `src/oid_resolver.rs`
- `src/cache.rs`
- `src/resolver.rs`
- `tests/resolver_oid_tests.rs`

**Concrete Deliverables & APIs:**
- **`dependency.rs`:**
  - `topological_sort(graph: &BTreeMap<String, BTreeSet<String>>) -> TopoResult`: Kahn's algorithm using `BinaryHeap<Reverse<String>>` for 100% deterministic lexicographical ordering.
  - `find_cycles(graph: &BTreeMap<String, BTreeSet<String>>) -> Vec<Vec<String>>`: Tarjan's SCC detecting multi-node cycles and self-loops without aborting compilation.
- **`oid_resolver.rs`:**
  - O(N) BFS parent-chain resolution across the loaded module closure with strict precedence: (1) local definition -> (2) explicit `IMPORTS` via alias map -> (3) `WELL_KNOWN_OIDS` -> (4) unique closure provider (ambiguous left unresolved).
- **`cache.rs`:**
  - Layout: `{cache_dir}/compiled/{name}.json`, `CACHE_SCHEMA_VERSION = 2`.
  - Validates `cache_schema_version == 2`, SHA-256 `source_fingerprint`, `compile_mode`, `include_texts`, and optional TTL expiration.
  - Atomic write: temp file in same directory + atomic rename with Windows transient sharing-violation retry loop (up to 5 attempts).
  - Optional `#[cfg(feature = "binary-cache")]`: `{cache_dir}/compiled/{name}.bin` via `postcard` with magic header + schema version + fingerprint.
- **`resolver.rs` (`MibResolver`):**
  - BFS import closure starting from requested root modules.
  - Bounded parallel parsing when `feature = "parallel"` is enabled (`rayon`), followed by deterministic sequential graph/OID resolution.
  - Offline cache fallback: if a reader returns `TrishulError::MibNotFound`, check cache before marking `missing`; **never** fall back to stale cache on `TrishulError::Network`.
  - Misnamed file alias reconciliation (`requested -> declared`).
  - Non-aborting cycle handling.

**Acceptance Criteria & Verification:**
```bash
cargo test --all-features --test resolver_oid_tests
cargo clippy --workspace --all-targets --all-features -- -D warnings
```
- Deterministic topo sort, Tarjan SCC cycle detection (2-node, 3-node, self-loop), 10+ hop OID chains, misnamed-file aliases, cache invalidation on SHA-256/TTL/mode changes.

**Adversarial Review Focus:**
- Infinite loop prevention when an OID parent forms a cycle.
- Cache path traversal via module name (must re-validate `validate_mib_name`).
- Strict `MibNotFound` vs `Network` fallback distinction.

---

### Phase 6: JSON IR v1.1 Emitter, Sidecars & Golden `trishul-snmp-rust` Parity
**Files to create:**
- `src/emitter.rs`
- `src/sidecar.rs`
- `src/compiler.rs`
- `tests/fixtures/golden/` (`IF-MIB.json`, `SNMPv2-MIB.json`, `IPV6-TC.json`, `TEST-E2E-MIB.json` fetched from `trishul-snmp-rust/fixtures/bundles/`)
- `tests/fixtures/mibs/` (source `.mib` files for `IF-MIB`, `SNMPv2-MIB`, `IPV6-TC`, `TEST-E2E-MIB`, plus all transitive imports: `SNMPv2-SMI`, `SNMPv2-TC`, `SNMPv2-CONF`, `IANAifType-MIB`, etc., so `golden_parity_tests` runs 100% offline in CI)
- `tests/golden_parity_tests.rs`

**Concrete Deliverables & APIs:**
- `emitter::emit_module_json(module: &MibModule, closure: &ClosureContext, opts: &EmitOptions) -> Result<String, TrishulError>`:
  - Enforces `"schema_version": "1.1"`, `"generated_by": "trishul-smi"`, non-null `{}` collections, sorted/deduplicated `imports`, `OBJECT_TYPE_TO_CLASS`, `nodetype` inference (`scalar|table|row|column|notification`), TC-chain enum resolution, SMI date -> ISO-8601 conversion, description whitespace collapsing, `--reproducible` timestamp, permissive provenance, and `CompactIntArrayFormatter`.
- `sidecar::emit_manifest(...)` and `sidecar::emit_oid_index(...)` (numeric OID arc-tuple sorting, `OidIndexEntry` with `module`, `object`, `class`, `object_type`, `nodetype`, duplicate OIDs dropped with warning, containment-safe filenames).
- `compiler::Compiler`: unified high-level API (`compile_modules`, `compile_files`, `compile_dir`). Note: `compile_files` and `compile_dir` read local paths directly and run `validate_mib_name` on the declared `<Name>` parsed from `DEFINITIONS ::= BEGIN`, not on the filesystem path.

**Acceptance Criteria & Verification:**
```bash
cargo test --all-features --test golden_parity_tests
```
- **Offline CI Parity Gate:** Compiles the 4 source `.mib` bundles from `tests/fixtures/mibs/` completely offline and compares structurally (every object OID, `oid_path`, `class`, `nodetype`, `syntax`, `max_access`, `status`, `enums`, `constraints`, `types`, `notifications`, `imports`) against `tests/fixtures/golden/`.
- **Schema Gate:** Deserializes every emitted JSON module, `manifest.json`, and `oid_index.json` using a strict Rust schema validator modeled directly on `trishul-snmp-rust/src/mib/model.rs` and `loader.rs`.

**Adversarial Review Focus:**
- Multi-hop `TEXTUAL-CONVENTION` `enums` resolution (cycle-guarded).
- `nodetype` classification for `AUGMENTS` rows and forward-referenced `SEQUENCE` types.
- `oid` omitted (not `""` or `null`) when `oid_path` is empty.

---

### Phase 7: 12-Rule Linter, Auto-Fixer & Watch Mode *(PySNMP `convert` omitted per owner decision)*
**Files to create:**
- `src/linter/mod.rs`, `src/linter/rules.rs`, `src/linter/fixer.rs`, `src/linter/format.rs`
- `src/watch.rs`
- `src/convert/mod.rs`, `src/convert/pysnmp_reader.rs`
- `tests/linter_tests.rs`, `tests/watch_tests.rs`, `tests/convert_tests.rs`

**Concrete Deliverables & APIs:**
- **12-Rule Linter (`src/linter/`):**
  - **`core` profile (8 rules):**
    1. `missing-import`: `error` (TYPE position: `SYNTAX` / base type) | `warning` (MEMBER/OID position: notification `OBJECTS`, `INDEX`, `AUGMENTS`, OID parent, `TRAP-TYPE ENTERPRISE`)
    2. `undefined-type`: `error`
    3. `unresolvable-oid`: `error`
    4. `unused-import`: `warning`
    5. `duplicate-oid-arc`: `warning`
    6. `missing-status`: `warning`
    7. `missing-description`: `warning`
    8. `duplicate-enum-label`: `error`
  - **`strict` profile (`CORE_CHECKS | STRICT_ONLY_CHECKS`, +4 rules; does NOT alter severities of the 8 core rules):**
    9. `invalid-named-number-label`: `warning`
    10. `identifier-length` (> 64 chars): `warning`
    11. `duplicate-enum-value`: `warning`
    12. `invalid-index-reference`: `error`
  - **Auto-Fixer (`fixer.rs`):** `--fix` and `--diff` strictly on local `--mib-dir` files for type-role `missing-import` (unique closure provider) and `unused-import`; never modifies HTTP or ZIP sources.
  - **Formatters (`format.rs`):** `text`, `json`, and `sarif` (SARIF 2.1.0).
- **Watch Mode (`src/watch.rs`, `#[cfg(feature = "watch")]`):**
  - Debounced `(mtime_ns, size)` polling loop (`poll_interval`, `debounce_window`), cumulative import closure tracking, automatic adoption of new files.
- **PySNMP Converter *(Intentionally Omitted)*:** Per owner directive, the PySNMP `.py` converter (`src/convert/` and the `convert` Cargo feature) is intentionally omitted from `trishul-smi-rust`.
  - ~~Original scope (`src/convert/pysnmp_reader.rs`):~~
  - Pure-Rust focused Python subset parser extracting `mibBuilder.importSymbols(...)`, `MibIdentifier`, `MibScalar`, `MibTable`, `MibTableRow`, `MibTableColumn`, `NotificationType`, `ModuleIdentity`, `ObjectIdentity`, `TextualConvention`, `SingleValueConstraint`, `ValueRangeConstraint`, `ValueSizeConstraint`, `NamedValues`, `mibBuilder.exportSymbols(...)` and emitting Schema 1.1 JSON via `emitter.rs`.

**Acceptance Criteria & Verification:**
```bash
cargo test --all-features --test linter_tests --test watch_tests --test convert_tests
cargo clippy --workspace --all-targets --all-features -- -D warnings
```
- Positive + negative tests for all 12 rules, exact severity assertions, `--profile strict` vs `--profile core` assertions, `--fix`/`--diff` round-trip, SARIF 2.1.0 validation, watch mode modify/create tests, and PySNMP conversion tests.

**Adversarial Review Focus:**
- Auto-fixer preserving comments and formatting when removing the last symbol in an `IMPORTS ... FROM Mod` clause.
- Watch mode handling deleted files or rapid successive writes without panicking.
- PySNMP converter failing gracefully with `ParseError` on arbitrary/malformed Python syntax.

---

### Phase 8: `tsmi` CLI, Benchmarks, Fuzzing, CI/CD & Release Readiness
**Files to create:**
- `src/cli.rs`, `src/bin/tsmi.rs`
- `tests/cli_tests.rs`, `tests/property_tests.rs`
- `benches/compile_bench.rs`
- `fuzz/Cargo.toml` + 4 fuzz targets (`fuzz_lexer`, `fuzz_parser`, `fuzz_resolver`, `fuzz_pysnmp_convert`)
- `.github/workflows/ci.yml`, `.github/workflows/release.yml`
- `README.md`, `CHANGELOG.md`

**Concrete Deliverables & APIs:**
- **CLI (`tsmi`):**
  - `clap` derive with `disable_version_flag = true` + explicit `version` subcommand (matching `trishul-snmp-rust`).
  - Subcommands with full flag parity to Python `trishul-smi`:
    - `tsmi version`
    - `tsmi compile <MIBS...> [--output-dir/-o <DIR>] [--format/-f <FMT>] [--emit-manifest] [--emit-oid-index] [--mib-dir/-d <DIR>]... [--mib-zip <ZIP>]... [--online] [--source/-s <URL>]... [--cache-dir <DIR>] [--cache-ttl-days <N>] [--max-mib-size <BYTES>] [--timeout <SECS>] [--retries <N>] [--no-texts] [--reproducible] [--permissive] [--verbose/-v] [--watch] [--list-formats] [--jobs <N>]`
    - `tsmi lint <MIBS...> [--format/-f text|json|sarif] [--profile core|strict] [--select <ID>]... [--ignore <ID>]... [--fail-level all|error] [--fix] [--diff] [--mib-dir/-d <DIR>]... [--mib-zip <ZIP>]... [--online] [--source/-s <URL>]... [--cache-dir <DIR>] [--cache-ttl-days <N>] [--max-mib-size <BYTES>] [--timeout <SECS>] [--retries <N>] [--permissive]`
    - `tsmi check <PATHS...> [--permissive] [--fast] [--format/-f text|json]`
    - `tsmi convert <INPUT_FILE> [--output-dir/-o <DIR>] [--no-texts] [--reproducible]`
  - Feature-gated CLI behavior: when built with `--no-default-features --features cli`, invoking disabled capabilities (`--watch`, `convert`, `--online`, `--mib-zip`) prints a clear message naming the required Cargo feature and exits with code `2`.
- **Property Tests (`tests/property_tests.rs`):** no-panic fuzzing invariants on `Lexer`, `strip_macros`, `is_mib_source`, `parse_mib`; OID round-trip; topo sort determinism.
- **Criterion Benchmarks (`benches/compile_bench.rs`):** 4 corpora (`Small 1/25`, `Medium 10/250`, `Large 50/2500`, `Heavy Single 1/500`) × `texts=ON/OFF`.
- **CI Workflow (`.github/workflows/ci.yml`):** `fmt`, `clippy --locked -- -D warnings`, cross-OS (`ubuntu`, `macos`, `windows`), feature matrix (`--no-default-features`, `--no-default-features --features cli`, default, `--all-features`), MSRV `1.88`, `cargo doc -D warnings`, `cargo audit`, `cargo deny check`.

**Acceptance Criteria & Verification:**
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo test --workspace --no-default-features
cargo test --workspace --all-features
cargo check --bin tsmi --no-default-features --features cli
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
cargo bench --no-run
```

---

## 5. Security, Performance & Quality Gates

### 5.1 Security Hardening Matrix
| Threat | Mitigation | Verification |
| --- | --- | --- |
| **SSRF / Internal Network Probing** | `reqwest::dns::Resolve` DNS pinning + IP blocklist (loopback, RFC1918, ULA, link-local, CGNAT, multicast, unspecified, IPv4-mapped, 6to4, Teredo, NAT64) + manual redirect re-validation (max 5 hops) | `tests/reader_security_tests.rs` |
| **Zip Bombs / Nested Zip DoS** | Per-entry `.take(max_size + 1)` (ignoring spoofed headers), `MAX_NESTED_ZIPS = 32`, `MAX_ZIP_DEPTH = 5`, 4x aggregate nested scan budget | `tests/reader_security_tests.rs` |
| **Symlink Escape / Path Traversal** | Canonicalized root containment check in `FileReader`, `validate_mib_name()` rejecting `/`, `\`, `..`, NUL, and containment-checked `manifest.json` filenames | `tests/reader_security_tests.rs`, `tests/golden_parity_tests.rs` |
| **TOCTOU File Size Bypass** | Open once + `.take(max_size + 1)` bounded read instead of `stat()` then `read()` | `tests/reader_security_tests.rs` |
| **Stack Overflow via Malformed MIB** | Explicit `MAX_DEPTH = 128` recursion counter on all recursive parser rules | `tests/parser_tests.rs`, `fuzz_parser` |
| **Memory Safety / UB** | `#![forbid(unsafe_code)]` workspace-wide + pure-Rust deps (`rustls`, pure-Rust `zip`) | Compiler-enforced |
| **Supply Chain / Unmaintained Crates** | `cargo-audit` + `cargo-deny` in CI; explicit ban on `bincode` (RUSTSEC-2025-0141) | CI gate |

### 5.2 Mandatory Quality Gates (Per Phase & Pre-Merge)
1. `cargo fmt --all -- --check` — zero diffs.
2. `cargo clippy --workspace --all-targets --all-features -- -D warnings` — zero warnings.
3. `cargo test --workspace --no-default-features` and `cargo test --workspace --all-features` — 100% pass.
4. `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features` — zero doc warnings.
5. Golden parity tests against `tests/fixtures/golden/` (from `trishul-snmp-rust/fixtures/bundles/`) — 100% schema & structural match offline.
6. Adversarial critic review pass at the end of every phase before advancing.

---

## 6. Repository & PR Strategy

1. **Repository Creation:** Create public `tosumitdhaka/trishul-smi-rust` (`--license mit`).
2. **Branch & PR Workflow:** Initialize `main` with `LICENSE`, `README.md`, `.gitignore`, and `docs/MASTERPLAN.md`. Land Phases 1–8 cleanly on an integration PR branch (`feat/initial-port`) or stacked phase PRs with Conventional Commits, gated on full cross-OS CI, MSRV `1.88`, `cargo-deny`, and offline golden parity.
3. **Initial Release (`v0.1.0`):** Tag `v0.1.0` after all 8 phases pass every gate, publish Linux/macOS/Windows `tsmi` binaries, and prepare `trishul-smi` + `tsmi` for crates.io.
