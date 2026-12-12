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

Constrained-resource benchmarks (**1 vCPU core** via `taskset -c 0`, **512 MiB** memory cap via `prlimit`, 100% offline, median in-process ms & Peak RSS) on `Intel Xeon 6985P-C` (`rustc 1.100.1`, `Python 3.11.2`):

| Tool / Mode | Real-World Core 10 MIBs (`librenms@511b1b6`) | Real-World Nokia 35 MIBs (`librenms@511b1b6`) | Synthetic 50 MIBs (2,500 obj) |
| --- | ---: | ---: | ---: |
| **`trishul-smi-rust` (resolve-only)** | **15.15 ms** (7.4 MB) | — | **9.19 ms** (7.7 MB) |
| **`trishul-smi-rust` (compile JSON)** | **31.79 ms** (9.4 MB) | **1,018.1 ms** (143.5 MB, 35/35) | **20.35 ms** (10.2 MB) |
| `mib-rs 0.10.0` (resolve-only) | 231.03 ms (14.9 MB) | 1,440.5 ms (234.0 MB, 35/35) | 24.04 ms (13.7 MB) |
| `snmp-mib 0.1.0` (OID/name only) | *Parse error* (`RFC-1212`) | — | 11.38 ms (7.7 MB) |
| Python `trishul-smi 0.6.1` (compile JSON) | 370.77 ms (27.9 MB) | 5,514.8 ms (112.9 MB, 35/35) | 334.14 ms (21.7 MB) |
| `pysnmp 7.1.32` (`.py` load only) | 192.76 ms (26.4 MB) | — | 312.88 ms (28.3 MB) |
| `pysmi 2.0.1` (`JsonCodeGen`) | 847.87 ms (34.1 MB) | 13,144.4 ms (162.7 MB, 35/35) | 762.07 ms (34.0 MB) |
| `pysmi 2.0.1` (`PySnmpCodeGen`) | 1,653.32 ms (38.8 MB) | — | 3,179.47 ms (39.9 MB) |

- **312 real-world LibreNMS MIBs (`standard` + `arista` + `mimosa` + `juniper` + `nokia`):** `trishul-smi-rust --permissive` compiled **311/312 (99.7%)** in **1.54 s** vs Python `trishul-smi 0.6.1` **310/312 (99.4%)** in **9.55 s** (**6.2× faster**).
- **CLI startup & cold compile:** `tsmi --help` runs in **3.83 ms** (7.4 MB RSS) vs **71.63 ms** (Python `tsmi`) and **164.49 ms** (`pysmi mibdump`); cold CLI compilation is **20.7×–56.4× faster** with **70%–78% lower Peak RSS**.

See [docs/benchmarks.md](docs/benchmarks.md) for the complete constrained-resource methodology, all 312 LibreNMS MIBs, synthetic corpora, and warm-cache results.

## License

MIT — see [LICENSE](LICENSE).
