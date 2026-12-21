# `trishul-smi-rust` Documentation

Welcome to the documentation for **`trishul-smi`** (repository: `trishul-smi-rust`, CLI binary: `tsmi`) — a pure-Rust SMIv1/SMIv2 MIB compiler, structural validator, and 12-rule semantic linter emitting deterministic **JSON IR Schema 1.1** bundles.

`trishul-smi` is built with `#![forbid(unsafe_code)]`, zero C/FFI dependencies, and strict workspace clippy lints (`unwrap_used`, `expect_used`, and `panic` denied). It compiles both standard IETF/IEEE RFC MIBs and real-world vendor MIBs into self-contained JSON artifacts ready for runtime SNMP tooling.

---

## Documentation Guides

| Guide | What it covers |
| --- | --- |
| **[CLI Reference (`tsmi`)](./cli.md)** | Complete reference for `version`, `compile`, `lint`, and `check`, every flag, default, Cargo feature gate, watch mode, local auto-fix (`--fix` / `--diff`), exit codes (`0`/`1`/`2`), and practical recipes. |
| **[Rust Library API](./rust-api.md)** | Cargo feature matrix (`default-features = false` through `full`), `CompilerConfig`, `MibCompiler`, `MibResolver`, hardened readers (`ReaderChain`, `FileReader`, `ZipReader`, `HttpReader`), parsing/validation helpers, linter & fixer APIs, `MibWatcher`, and `TrishulError`. |
| **[Semantic Linting & Auto-Fix](./linting.md)** | Complete reference for all 12 lint rules (8 `core` + 4 `strict`), rule IDs, severities, `--select`/`--ignore`/`--fail-level`, `text`/`json`/SARIF 2.1.0 outputs, and local-only fail-closed `--fix`/`--diff` semantics. |
| **[JSON IR Schema 1.1 & Bundles](./json-bundles.md)** | Exact Schema 1.1 module specification, compact single-line `oid_path` formatting, `--no-texts`, `--reproducible`, `manifest.json`, numerically sorted `oid_index.json`, and runtime integration notes. |
| **[Architecture & Security](./architecture.md)** | 7-layer compiler architecture from core data models to the `tsmi` CLI, plus security guarantees (`#![forbid(unsafe_code)]`, `MAX_DEPTH = 128`, SSRF DNS pinning, ZIP bomb/symlink defenses, TOCTOU-safe bounded I/O). |
| **[Benchmarks & Performance](./benchmarks.md)** | Constrained-resource benchmarks comparing `trishul-smi-rust` against Rust (`mib-rs`), C (`libsmi`), and pure-Python (`trishul-smi`), plus Criterion A/B microbenchmarks. |

---

## Key Capabilities

- **Full SMIv1 & SMIv2 Support**: Hand-written recursive-descent parser with automatic dialect detection (`SMIv1` / `SMIv2`), quote- and comment-safe `MACRO ::= BEGIN ... END` preprocessing, and strict RFC 2578/2579/2580 enforcement plus `--permissive` rescues for legacy vendor quirks.
- **Deterministic JSON IR Schema 1.1**: Emits `generated_by: "trishul-smi"`, `schema_version: "1.1"`, compact single-line `oid_path` arrays, TC-chain enum resolution, normalized ISO-8601 dates, and optional `manifest.json` + numerically sorted `oid_index.json` sidecars.
- **Hardened Multi-Source Resolution**: Composable `ReaderChain` combining local directories (`FileReader`), `.zip` archives (`ZipReader`, including bounded nested ZIPs), and remote HTTP/HTTPS URL templates (`HttpReader` with SSRF IP blocklists and per-hop DNS pinning).
- **12-Rule Semantic Linter & Local Auto-Fix**: 8 `core` rules + 4 `strict` rules with `text`, `json`, and OASIS SARIF 2.1.0 output for GitHub Code Scanning, plus local-only fail-closed `--fix` / `--diff` for `IMPORTS` cleanup.
- **Incremental Watch Mode & Disk Cache**: SHA-256 + TTL disk cache (`JSON v2` + optional `postcard` binary cache) and dependency-free debounced `(mtime_ns, size)` polling watch mode (`--watch`).

---

## Ecosystem Pairing

`trishul-smi-rust` is designed as the compile-time MIB pipeline for the Trishul SNMP ecosystem:

- **[`trishul-snmp-rust`](https://github.com/tosumitdhaka/trishul-snmp-rust) (`v0.2.3+`)**: Consumes JSON IR Schema 1.1 module files, `manifest.json`, and `oid_index.json` directly via its MIB loader. `generated_by: "trishul-smi"`, compact `oid_path` arrays, non-null `{}` collections, and numerically sorted `oid_index.json` keys match its runtime contract.
- **Python [`trishul-snmp`](https://github.com/tosumitdhaka/trishul-snmp)**: Shares the identical JSON IR Schema 1.1 contract with Python `trishul-smi`, allowing Rust-compiled MIB bundles to be dropped straight into Python `trishul-snmp` deployments without changing runtime code.

---

## Quick Start

Install the `tsmi` CLI from a checkout (requires Rust `1.88+`, Edition 2024):

```bash
# Default features: cli, zip, parallel, watch
cargo install --path .

# Include remote HTTP/HTTPS fetching and postcard binary cache
cargo install --path . --features full
```

Compile a local MIB directory into a reproducible JSON IR Schema 1.1 bundle with sidecars:

```bash
tsmi compile -d ./mibs -o ./bundle --emit-manifest --emit-oid-index --reproducible
```

Run semantic linting with SARIF 2.1.0 output for CI:

```bash
tsmi lint --profile strict --format sarif -d ./mibs MY-ENTERPRISE-MIB > results.sarif
```

Validate local MIB files without compiling:

```bash
tsmi check ./mibs
```
