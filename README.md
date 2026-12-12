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

Constrained-resource, apples-to-apples benchmarks (**1 vCPU core** via `taskset -c 0`, **512 MiB** memory cap via `prlimit`, 100% offline) on `Intel Xeon 6985P-C` (`rustc 1.100.1`, `Python 3.11.2`):

### Group 1 — Rust API vs Rust Alternatives (`librenms@511b1b6`, 1,768 Real-World MIBs)

| Tool | Resolved / Compiled | Total Time | Max Peak RSS | Comparison |
| --- | ---: | ---: | ---: | ---: |
| **`trishul-smi-rust` (`0.1.0`, permissive)** | **1,766 / 1,768 (99.9%)** | **5.90 s** | **178.8 MB** | 1.0× |
| `mib-rs` (`0.10.0`, permissive) | 1,768 / 1,768 (100%) | 16.28 s | 281.5 MB | **2.76× faster (-36% RSS)** |
| `snmp-mib` (`0.1.0`, OID/name only) | 64 / 1,768 (3.6%) | — | — | 16/20 dirs parse-errored |

### Group 2 — Native CLI vs Industry's Fastest C Tools (`1,768` LibreNMS MIBs, Feature-Wise)

| Feature | `tsmi` Rust (`0.1.0`) | C Industry Standard (`libsmi 0.4.8` / `Net-SNMP 5.9.3`) | Speedup (`tsmi`) |
| --- | ---: | ---: | ---: |
| **CLI Startup** (`--version` / `-V`) | **3.43 ms** (6.2 MB) | `smilint` 3.54 ms · `smidump` 3.72 ms · `snmptranslate` 4.45 ms | **1.03×–1.30×** |
| **Structured Compile** (JSON IR vs XML IR) | **6.56 s** (179.2 MB) | `smidump -f xml` **78.90 s** (48.1 MB) | **12.0× faster** |
| **Compile vs Flat Dump** (JSON IR vs `identifiers`) | **6.56 s** (179.2 MB) | `smidump -f identifiers` **10.63 s** (40.5 MB) | **1.62× faster** |
| **Semantic Linting** (`tsmi lint` vs `smilint -l 3`) | **4.67 s** (140.2 MB) | `smilint -l 3` **7.23 s** (40.3 MB) | **1.55× faster** |
| **Syntax Check vs OID Tree** (`check` vs `snmptranslate`) | **0.91 s** (18.1 MB) | `snmptranslate -Tp` **2.00 s** (25.5 MB) | **2.20× faster** (-29% RSS) |

### Group 3 — CLI & API vs Python `trishul-smi` (`0.6.1`) + PyO3 (`trishul-smi-rs`)

| Workload | Native Rust (`0.1.0`) | PyO3 `trishul_smi_rs` (`0.1.0`) | Pure-Python `trishul-smi` (`0.6.1`) | PyO3 Speedup |
| --- | ---: | ---: | ---: | ---: |
| 1,768 Real-World LibreNMS MIBs | **5.90 s** (178.8 MB) | **6.23 s** (183.8 MB) | 42.63 s (262.4 MB) | **6.84×** (-30% RSS) |
| Real-World Core 10 (`texts=ON`) | **32.76 ms** (9.3 MB) | **31.55 ms** (14.1 MB) | 379.42 ms (27.5 MB) | **12.0×** (-49% RSS) |
| Synthetic 50 MIBs (`texts=ON`) | **23.45 ms** (10.3 MB) | **22.49 ms** (14.9 MB) | 331.99 ms (21.6 MB) | **14.8×** (-31% RSS) |
| Cold CLI (`small` → `large`) | **4.65–29.91 ms** | — | 295.09–571.09 ms | **19.1×–63.5×** (Rust CLI) |

See [docs/benchmarks.md](docs/benchmarks.md) for all 3 groups, full 20-vendor tables, and methodology, and [`crates/trishul-smi-py/`](crates/trishul-smi-py/README.md) for the PyO3 Python bindings.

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
