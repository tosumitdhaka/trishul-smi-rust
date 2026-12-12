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

Constrained-resource, apples-to-apples benchmarks (**1 vCPU core** via `taskset -c 0`, **512 MiB** memory cap via `prlimit`, 100% offline) across the full **1,768-MIB** real-world LibreNMS corpus (`20` vendor directories) on `Intel Xeon 6985P-C` (`rustc 1.100.1`, `Python 3.11.2`):

| Comparison | Coverage / Quality | Wall-Clock Time | Max Peak RSS | Result (`trishul-smi-rust`) |
| --- | --- | ---: | ---: | --- |
| **Rust API** vs `mib-rs 0.10.0` (resolve-only) | **99.9%** (1,766) vs 100% (1,768) | **3.11 s** vs 16.32 s | **124.6 MB** vs 281.1 MB | **5.25× faster, -56% RSS** |
| **CLI Compile** vs `libsmi` `smidump -f xml` | **99.9%** (1,766) vs 96.3% (1,703) | **5.81 s** vs 71.23 s | 179.2 MB vs 45.3 MB | **12.3× faster, +63 MIBs** |
| **CLI Lint** vs `libsmi` `smilint -l 3` | 78 rules + SARIF + `--fix` | **4.08 s** vs 7.13 s | 139.8 MB vs 40.3 MB | **1.75× faster** |
| **PyO3 `trishul-smi-rust`** vs Python `trishul-smi 0.6.1` | **99.9%** (1,766) vs 98.8% (1,747) | **6.03 s** vs 43.61 s | **182.8 MB** vs 263.0 MB | **7.23× faster, -30% RSS, +19 MIBs** |
| **Native Rust API** vs Python `trishul-smi 0.6.1` | 100% JSON IR v1.1 parity (Core 10) | **5.97 s** vs 43.61 s | **178.6 MB** vs 263.0 MB | **7.31× faster, -32% RSS** |

See [docs/benchmarks.md](docs/benchmarks.md) for full 20-vendor breakdowns, micro-benchmarks, cold CLI timings, and quality/memory trade-offs, and [`crates/trishul-smi-py/`](crates/trishul-smi-py/README.md) for the `trishul-smi-rust` PyO3 Python bindings.

## Documentation

- [Documentation Index](docs/index.md)
- [CLI Reference (`tsmi`)](docs/cli.md)
- [Rust Library API Guide](docs/rust-api.md)
- [Linting & Auto-Fix Reference](docs/linting.md)
- [JSON IR Schema 1.1 & Bundles](docs/json-bundles.md)
- [Architecture & Security Guarantees](docs/architecture.md)
- [Benchmarks & Performance Reference](docs/benchmarks.md)

## License

MIT — see [LICENSE](LICENSE).
