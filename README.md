<div align="center">

# trishul-smi-rust

**Pure-Rust, zero-`unsafe` SMIv1/SMIv2 MIB compiler, structural validator, and semantic linter.**

[![CI](https://img.shields.io/github/actions/workflow/status/tosumitdhaka/trishul-smi-rust/ci.yml?branch=main&style=flat)](https://github.com/tosumitdhaka/trishul-smi-rust/actions/workflows/ci.yml)
[![MSRV](https://img.shields.io/badge/MSRV-1.88-E8792A?style=flat)](Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-16A34A?style=flat)](#security--hardening)
[![JSON IR](https://img.shields.io/badge/JSON%20IR-Schema%201.1-2563EB?style=flat)](https://github.com/tosumitdhaka/trishul-smi)
[![License: MIT](https://img.shields.io/github/license/tosumitdhaka/trishul-smi-rust?style=flat&color=16A34A)](LICENSE)<br/>
[![Python PyO3](https://img.shields.io/badge/Python-3.10%2B%20%28PyO3%29-0EA5E9?style=flat)](#installation)
[![GitHub Stars](https://img.shields.io/github/stars/tosumitdhaka/trishul-smi-rust?style=flat&logo=github&color=F59E0B)](https://github.com/tosumitdhaka/trishul-smi-rust/stargazers)

**21.4× faster** than libsmi · **10.5× faster** than Python · **0 `unsafe`** Rust · **12-rule** SARIF linter

[Why trishul-smi-rust](#why-trishul-smi-rust) · [Benchmarks](#benchmarks) · [Installation](#installation) · [Quickstart](#quickstart) · [Docs](#documentation) · [Python Edition](https://github.com/tosumitdhaka/trishul-smi)

<sub>Part of the <a href="https://www.trishul-dev.com">Trishul Ecosystem</a> · Commercial support: <a href="https://www.trishul-dev.com/hire">trishul-dev.com/hire</a></sub>

</div>

---

## Why `trishul-smi-rust`?

Legacy MIB toolchains force a trade-off between decades-old C parsers (`libsmi`), slow interpreted pipelines, or incomplete OID-only loaders. `trishul-smi-rust` delivers a modern, memory-safe SMIv1/SMIv2 toolchain in one codebase:

- **Compile once, poll everywhere:** Compiles ASN.1 SMIv1/SMIv2 MIBs and their transitive `IMPORTS` closure into deterministic **JSON IR Schema 1.1** files plus optional `manifest.json` and `oid_index.json` sidecars—loaded directly by [`trishul-snmp-rust`](https://github.com/tosumitdhaka/trishul-snmp-rust) (`v0.2.3+`) and Python [`trishul-snmp`](https://github.com/tosumitdhaka/trishul-snmp) with **zero runtime ASN.1 parsing overhead**.
- **Built for real-world enterprise MIBs:** Strict RFC 2578/2579/2580 compliance by default, plus `--permissive` recovery that compiles **99.9% (1,766 / 1,768)** of the real-world LibreNMS multi-vendor enterprise corpus (`cisco`, `huawei`, `nokia`, `comware`, `fortinet`, `hp`, `juniper`, and more).
- **12-rule semantic linter & safe auto-fixer:** Runs `core` (8 rules) or `strict` (12 rules) checks with human text, JSON, and **OASIS SARIF 2.1.0** (GitHub Code Scanning) output, plus fail-closed `--diff` / `--fix` mechanical import repairs.
- **Three first-class interfaces:** Native CLI (`tsmi`), Rust library crate (`trishul-smi`), and GIL-released **PyO3 Python bindings** (`trishul-smi-rust` / `import trishul_smi_rust`).

---

## Benchmarks

Constrained-resource, apples-to-apples benchmarks (**1 vCPU core** via `taskset -c 0`, **512 MiB** memory cap via `prlimit`, 100% offline) across the full **1,768-MIB** real-world LibreNMS corpus (`20` vendor directories) on `Intel Xeon 6985P-C` (`rustc 1.100.1`, `Python 3.11.2`):

| Comparison | Coverage / Quality | Wall-Clock Time | Max Peak RSS | Result (`trishul-smi-rust 0.1.1`) |
| --- | --- | ---: | ---: | --- |
| **Rust API** vs `mib-rs 0.10.0` (resolve-only) | **100.0%** (1,768) · **100%** OIDs | **1.94 s** vs 15.97 s | **104.9 MB** vs 281.1 MB | **8.25× faster, -63% RSS** |
| **CLI Compile** vs `libsmi` `smidump -f xml` | **100.0%** (1,768) vs 96.3% (1,703) | **4.16 s** vs 89.06 s | 105.6 MB vs 48.0 MB | **21.4× faster, +65 MIBs** |
| **CLI Lint** vs `libsmi` `smilint -l 3` | 12 rules + SARIF + `--fix` | **2.76 s** vs 7.57 s | 106.3 MB vs 40.3 MB | **2.74× faster** |
| **PyO3 `trishul-smi-rust`** vs Python `trishul-smi 0.6.1` | **100.0%** (1,768) vs 98.8% (1,747) | **4.03 s** vs 42.44 s | **109.1 MB** vs 258.8 MB | **10.5× faster, -58% RSS, +21 MIBs** |
| **Native Rust API** vs Python `trishul-smi 0.6.1` | 100% JSON IR v1.1 parity (Core 10) | **4.11 s** vs 42.44 s | **105.0 MB** vs 258.8 MB | **10.3× faster, -59% RSS** |

> Full 20-vendor breakdowns, micro-benchmarks, cold CLI timings (**28×–97× faster** than Python `tsmi`), and the deferred `v0.2.0` optimization roadmap live in [**docs/benchmarks.md**](docs/benchmarks.md).

---

## Installation

### Native CLI (`tsmi`)

```bash
# Default features (cli, zip, parallel, watch)
cargo install trishul-smi --locked

# Full build (+ hardened HTTP/HTTPS fetching and postcard binary disk cache)
cargo install trishul-smi --all-features --locked
```

### Rust Library (`Cargo.toml`)

```toml
[dependencies]
trishul-smi = { version = "0.1", default-features = false }
```

### Python Bindings (`trishul-smi-rust` via PyO3 + Maturin)

```bash
cd crates/trishul-smi-py
maturin develop --release   # or: maturin build --release
```

See [`crates/trishul-smi-py/README.md`](crates/trishul-smi-py/README.md) for the complete Python API reference.

---

## Quickstart

### 1. CLI (`tsmi`)

```bash
# Compile IF-MIB and its full IMPORTS closure to deterministic JSON IR + sidecars
tsmi compile IF-MIB \
  -d ./mibs \
  -o ./mibs-output \
  --emit-manifest \
  --emit-oid-index \
  --reproducible

# Compact runtime bundle (strip DESCRIPTION/ORGANIZATION/CONTACT-INFO texts)
tsmi compile IF-MIB SNMPv2-MIB -d ./mibs -o ./mibs-output --no-texts

# Watch a local MIB directory and recompile on edits
tsmi compile IF-MIB -d ./mibs -o ./mibs-output --watch

# Semantic linting (strict 12-rule profile, SARIF 2.1.0 for GitHub Code Scanning)
tsmi lint IF-MIB -d ./mibs --profile strict --format sarif --fail-level all

# Preview or apply safe mechanical import fixes (local --mib-dir files only)
tsmi lint MY-ENTERPRISE-MIB -d ./mibs --diff
tsmi lint MY-ENTERPRISE-MIB -d ./mibs --fix

# Fast structural validation (or zero-parse header sniff with --fast)
tsmi check --permissive ./mibs/IF-MIB.mib
tsmi check --fast -f json ./mibs/
```

<details>
<summary>CLI Exit Codes</summary>

| Code | Meaning |
| :---: | --- |
| `0` | Success (or lint findings below `--fail-level`) |
| `1` | Compilation error, lint findings meeting `--fail-level`, or validation failure |
| `2` | CLI usage error or invocation of a disabled Cargo feature |

</details>

### 2. Rust Library API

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

### 3. Python API (`trishul_smi_rust`)

```python
import trishul_smi_rust

results = trishul_smi_rust.compile_modules(
    ["IF-MIB", "SNMPv2-MIB"],
    mib_dirs=["./mibs"],
    output_dir="./mibs-output",
    reproducible=True,
    emit_manifest=True,
    emit_oid_index=True,
)
for item in results:
    print(item["name"], item["status"], item["output_path"])

report = trishul_smi_rust.lint_modules(["IF-MIB"], mib_dirs=["./mibs"], profile="strict")
print(f"errors={report['error_count']} warnings={report['warning_count']}")
```

---

## JSON IR Schema 1.1 Output

Every compiled module emits a self-contained, deterministic `<MODULE>.json` file (optionally paired with `manifest.json` and `oid_index.json`):

```json
{
  "schema_version": "1.1",
  "generated_by": "trishul-smi",
  "producer_version": "trishul-smi/0.1.0",
  "module": "IF-MIB",
  "language": "SMIv2",
  "objects": {
    "ifOperStatus": {
      "oid": "1.3.6.1.2.1.2.2.1.8",
      "syntax": "INTEGER",
      "enums": { "1": "up", "2": "down", "3": "testing" },
      "access": "read-only",
      "status": "current"
    }
  }
}
```

---

## Feature Flags & Capabilities

| Feature | Default | Description |
| --- | :---: | --- |
| `cli` | Yes | Builds the `tsmi` binary and `trishul_smi::cli` module (`clap`). |
| `zip` | Yes | `.zip` archive MIB loading via `ZipReader` (`--mib-zip`) with zip-bomb budgets. |
| `parallel` | Yes | Parallel MIB wave parsing via `rayon` (`--jobs`). |
| `watch` | Yes | Debounced polling watch mode via `MibWatcher` (`--watch`). |
| `http` | No | Hardened HTTP/HTTPS MIB fetching via `HttpReader` (`--online`, `--source`) with SSRF DNS pinning. |
| `binary-cache` | No | Compact `postcard` binary disk caching alongside JSON cache entries. |
| `full` | No | Enables all features (`cli`, `zip`, `parallel`, `watch`, `http`, `binary-cache`). |

---

## Security & Hardening

- **`#![forbid(unsafe_code)]`** enforced across the entire Rust workspace (zero `unsafe`, zero `unwrap`/`expect`/`panic` in library code).
- **Bounded parsing:** Strict RFC 2578/2579/2580 recursive-descent parser with explicit `MAX_DEPTH = 128` recursion limits and configurable `max_mib_size` caps.
- **Hardened I/O & readers:** Symlink-escape path containment, TOCTOU-safe bounded file reads, nested ZIP entry/compression-ratio budgets, and SSRF IP/DNS pinning for optional remote MIB fetching.
- **MSRV:** Rust **1.88** (Rust 2024 edition).

---

## Documentation

| Guide | Contents |
| --- | --- |
| [**Documentation Index**](docs/index.md) | Overview and learning path across all guides |
| [**CLI Reference (`tsmi`)**](docs/cli.md) | Every subcommand, flag, exit code, and workflow |
| [**Rust Library API Guide**](docs/rust-api.md) | `MibCompiler`, `MibResolver`, custom `ReaderChain`, and embedding |
| [**Linting & Auto-Fix Reference**](docs/linting.md) | All 12 lint rules, `core`/`strict` profiles, SARIF 2.1.0, and `--fix` |
| [**JSON IR Schema 1.1 & Bundles**](docs/json-bundles.md) | Full JSON schema, `manifest.json`, and `oid_index.json` contract |
| [**Architecture & Security**](docs/architecture.md) | Pipeline internals, OID resolution waves, and security model |
| [**Benchmarks & Performance**](docs/benchmarks.md) | Full 3-group, 20-vendor constrained benchmarks and methodology |
| [**Python Bindings (`trishul-smi-rust`)**](crates/trishul-smi-py/README.md) | PyO3 + Maturin installation, API, and pytest suite |

---

## Trishul Ecosystem

- [**`trishul-snmp-rust`**](https://github.com/tosumitdhaka/trishul-snmp-rust) — Pure-Rust async SNMPv1/v2c/v3 client that consumes `trishul-smi-rust` JSON IR bundles natively.
- [**`trishul-smi`**](https://github.com/tosumitdhaka/trishul-smi) — Original Python SMIv1/SMIv2 compiler & reference implementation (`v0.6.1`).
- [**`trishul-snmp`**](https://github.com/tosumitdhaka/trishul-snmp) — Python async SNMP client compatible with JSON IR Schema 1.1 bundles.

## License

MIT — see [LICENSE](LICENSE).
