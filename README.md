# trishul-smi-rust

Pure-Rust, zero-`unsafe` SMIv1/SMIv2 MIB compiler, structural validator, and 12-rule semantic linter emitting deterministic **JSON IR Schema 1.1** (`"generated_by": "trishul-smi"`).

## Pairing with `trishul-snmp-rust`

`trishul-smi-rust` compiles ASN.1 SMIv1/SMIv2 MIB modules into **JSON IR Schema 1.1** module files plus optional `manifest.json` and `oid_index.json` sidecars that are loaded directly by [`trishul-snmp-rust`](https://github.com/tosumitdhaka/trishul-snmp-rust) (`v0.2.3+`) and Python [`trishul-snmp`](https://github.com/tosumitdhaka/trishul-snmp) — with zero runtime ASN.1 parsing overhead on SNMP pollers.

## Installation

### CLI (`tsmi`)

```bash
# Default features (cli, zip, parallel, watch)
cargo install trishul-smi --locked

# With remote HTTP/HTTPS fetching and postcard binary cache
cargo install trishul-smi --all-features --locked
```

### Library (`Cargo.toml`)

```toml
[dependencies]
trishul-smi = { version = "0.1", default-features = false }
```

## CLI Usage (`tsmi`)

### Print version

```bash
tsmi version
tsmi --version
```

### Compile MIBs to JSON IR Schema 1.1

```bash
# Compile IF-MIB and its transitive IMPORTS closure from a local directory
tsmi compile IF-MIB \
  -d ./mibs \
  -o ./mibs-output \
  --emit-manifest \
  --emit-oid-index \
  --reproducible

# Strip DESCRIPTION/ORGANIZATION/CONTACT-INFO texts for compact runtime bundles
tsmi compile IF-MIB SNMPv2-MIB -d ./mibs -o ./mibs-output --no-texts

# Watch local MIB directories for edits and newly added MIB files
tsmi compile IF-MIB -d ./mibs -o ./mibs-output --watch

# List supported output formats
tsmi compile --list-formats
```

### Semantic Linting & Auto-Fix (`tsmi lint`)

```bash
# Run the 8-rule core profile (human-readable text)
tsmi lint IF-MIB -d ./mibs

# Run all 12 rules (strict profile) with SARIF 2.1.0 output for GitHub Code Scanning
tsmi lint IF-MIB -d ./mibs --profile strict --format sarif --fail-level all

# Preview mechanical fixes (unused/missing imports) as a unified diff
tsmi lint MY-ENTERPRISE-MIB -d ./mibs --diff

# Apply safe mechanical fixes in-place (local --mib-dir files only)
tsmi lint MY-ENTERPRISE-MIB -d ./mibs --fix
```

### Structural Validation (`tsmi check`)

```bash
# Full SMIv1/SMIv2 parse validation
tsmi check ./mibs/IF-MIB.mib ./mibs/SNMPv2-MIB.mib

# Fast header sniff (zero full parse) with JSON output
tsmi check --fast -f json ./mibs/

# Permissive mode for common vendor MIB quirks
tsmi check --permissive ./vendor-mibs/CUSTOM-MIB.mib
```

### Exit Codes

| Code | Meaning |
| --- | --- |
| `0` | Success (or lint findings below `--fail-level`) |
| `1` | Compilation error, lint findings meeting `--fail-level`, or validation failure |
| `2` | CLI usage error or invocation of a disabled Cargo feature |

## Rust Library Quickstart

```rust
use std::path::PathBuf;
use trishul_smi::{CompilerConfig, MibCompiler};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = CompilerConfig {
        output_dir: PathBuf::from("./mibs-output"),
        emit_manifest: true,
        emit_oid_index: true,
        reproducible: true,
        ..CompilerConfig::default()
    };

    let compiler = MibCompiler::new(config).add_mib_dir("./mibs")?;
    let results = compiler.compile_modules(&["IF-MIB".to_owned()])?;

    for res in results {
        println!("{}: {:?}", res.name, res.status);
    }
    Ok(())
}
```

## Feature Flags

| Feature | Default | Description |
| --- | --- | --- |
| `cli` | Yes | Builds the `tsmi` binary and `trishul_smi::cli` module (`clap`). |
| `zip` | Yes | Enables `.zip` archive MIB loading via `ZipReader` (`--mib-zip`) with zip-bomb budgets. |
| `parallel` | Yes | Enables parallel MIB wave parsing via `rayon` (`--jobs`). |
| `watch` | Yes | Enables debounced polling watch mode via `MibWatcher` (`--watch`). |
| `http` | No | Enables hardened HTTP/HTTPS MIB fetching via `HttpReader` (`--online`, `--source`) with SSRF DNS pinning. |
| `binary-cache` | No | Enables compact `postcard` binary disk caching alongside JSON cache entries. |
| `full` | No | Enables all features (`cli`, `zip`, `parallel`, `watch`, `http`, `binary-cache`). |

## Security & Quality Guarantees

- `#![forbid(unsafe_code)]` workspace-wide
- Strict-by-default RFC 2578/2579/2580 parsing with explicit `MAX_DEPTH = 128` recursion bounds
- Symlink-escaped path containment, TOCTOU-safe bounded reads, nested ZIP budgets, and SSRF IP/DNS pinning
- Minimum Supported Rust Version (MSRV): **1.88** (Rust 2024 edition)

## Benchmarks

Median wall-clock time (ms, lower is faster; cache disabled) on 2 × Intel Xeon 6985P-C (`rustc 1.100.1`, `Python 3.11.2`):

| Tool / Mode | 1 MIB (25 obj) | 10 MIBs (250 obj) | 50 MIBs (2,500 obj) | Real-World Bundle (`IF-MIB`, `SNMPv2-MIB`, `IPV6-TC`, `TEST-E2E-MIB`) |
| --- | ---: | ---: | ---: | ---: |
| **`trishul-smi-rust` (resolve-only, 1t)** | **0.21 ms** | **0.99 ms** | **9.18 ms** | **1.54 ms** |
| **`trishul-smi-rust` (compile JSON, 1t)** | 0.40 ms | 2.54 ms | 19.99 ms | 3.19 ms |
| `mib-rs 0.10.0` (resolve-only, 1t) | 1.01 ms | 3.11 ms | 25.24 ms | 3.50 ms |
| `snmp-mib 0.1.0` (OID/name only) | 0.34 ms | 1.32 ms | 10.68 ms | *Parse error* |
| Python `trishul-smi 0.6.1` (compile JSON) | 4.47 ms | 31.51 ms | 267.85 ms | 30.54 ms |
| `pysnmp 7.1.32` (`.py` load only) | 23.09 ms | 52.04 ms | 324.14 ms | 39.19 ms |
| `pysmi 2.0.1` (`JsonCodeGen`) | 214.71 ms | 258.21 ms | 742.93 ms | 276.06 ms |
| `pysmi 2.0.1` (`PySnmpCodeGen`) | 269.55 ms | 730.16 ms | 2,991.56 ms | 517.59 ms |

Cold CLI (`tsmi compile --cache-dir ""`): **1.93 ms** (Rust) vs **236.68 ms** (Python `0.6.1`) on 1 MIB (**122.6× faster**). See [docs/benchmarks.md](docs/benchmarks.md) for full methodology, all 5 corpora, and scope notes.

## License

MIT — see [LICENSE](LICENSE).
