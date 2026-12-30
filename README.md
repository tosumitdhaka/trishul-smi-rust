<div align="center">

# trishul-smi-rust

**Pure-Rust, zero-`unsafe` SMIv1/SMIv2 MIB compiler, validator, and SARIF linter.**

[![crates.io trishul-smi](https://img.shields.io/crates/v/trishul-smi?style=flat&color=E8792A&label=crates.io%20trishul-smi)](https://crates.io/crates/trishul-smi)
[![PyPI trishul-smi-rust](https://img.shields.io/pypi/v/trishul-smi-rust?style=flat&color=E8792A&label=PyPI%20trishul-smi-rust)](https://pypi.org/project/trishul-smi-rust/)
[![docs.rs](https://img.shields.io/docsrs/trishul-smi?style=flat&color=2563EB)](https://docs.rs/trishul-smi)
[![CI](https://img.shields.io/github/actions/workflow/status/tosumitdhaka/trishul-smi-rust/ci.yml?branch=main&style=flat&label=CI)](https://github.com/tosumitdhaka/trishul-smi-rust/actions/workflows/ci.yml)
[![MSRV 1.88+](https://img.shields.io/badge/MSRV-1.88%2B-E8792A?style=flat)](Cargo.toml)
[![License: MIT](https://img.shields.io/github/license/tosumitdhaka/trishul-smi-rust?style=flat&color=16A34A)](LICENSE)
<br/>
[![crates.io downloads](https://img.shields.io/crates/d/trishul-smi?style=flat&label=crates.io%20downloads&color=0EA5E9)](https://crates.io/crates/trishul-smi)
[![PyPI downloads](https://img.shields.io/pypi/dm/trishul-smi-rust?style=flat&label=PyPI%20downloads&color=2563EB)](https://pypistats.org/packages/trishul-smi-rust)
[![GitHub Stars](https://img.shields.io/github/stars/tosumitdhaka/trishul-smi-rust?style=flat&logo=github&color=F59E0B)](https://github.com/tosumitdhaka/trishul-smi-rust/stargazers)
<br/>
[![XERJ Corpus Hub contributor](https://hub.xerj.org/contributors/tosumitdhaka/badge.svg)](https://hub.xerj.org/contributors/tosumitdhaka)

**21.4× faster** than libsmi · **8.25× faster** than mib-rs · **1,768/1,768** LibreNMS MIBs · **0 `unsafe`** Rust

[Why trishul-smi-rust](#why-trishul-smi-rust) · [Architecture](#architecture) · [Benchmarks](#benchmarks) · [Quickstart](#quickstart) · [Features](#feature-flags--capabilities) · [Docs](#documentation)

<sub>Part of the <a href="https://www.trishul-dev.com">Trishul Ecosystem</a> · <a href="https://crates.io/crates/trishul-smi">crates.io</a> · <a href="https://docs.rs/trishul-smi">docs.rs</a> · <a href="https://pypi.org/project/trishul-smi-rust/">PyPI</a> · <a href="https://pypistats.org/packages/trishul-smi-rust">PyPI Stats</a></sub>

</div>

## CLI demo

![Trishul SMI Rust compiles IF-MIB and uses the generated JSON to decode a sample interface status.](docs/media/oid-lookup.gif)

[Download the full walkthrough (MP4, 55 seconds)](docs/media/decode-an-interface.mp4?raw=true)

## Why `trishul-smi-rust`?

Legacy MIB toolchains force a trade-off between decades-old C parsers (`libsmi`), slow interpreted pipelines, or incomplete OID-only loaders. `trishul-smi-rust` delivers a modern, memory-safe SMIv1/SMIv2 toolchain in one workspace:

- **Compile once, poll everywhere:** Resolves SMIv1/SMIv2 modules and their full transitive `IMPORTS` closure into deterministic **JSON IR Schema 1.1** files plus optional `manifest.json` and `oid_index.json` sidecars—loaded directly by [`trishul-snmp-rust`](https://github.com/tosumitdhaka/trishul-snmp-rust) and Python [`trishul-snmp`](https://github.com/tosumitdhaka/trishul-snmp) with **zero runtime ASN.1 parsing**.
- **100% real-world enterprise corpus coverage:** Strict RFC 2578/2579/2580 compliance by default, plus `--permissive` vendor recovery that compiles **1,768 / 1,768 (100.0%)** of the LibreNMS multi-vendor corpus (`cisco`, `huawei`, `nokia`, `comware`, `fortinet`, `hp`, `juniper`, and more) with **250,510 / 250,510 (100.00%)** resolved OIDs.
- **12-rule semantic linter & safe auto-fixer:** Runs `core` (8 rules) or `strict` (12 rules) checks with human text, JSON, and **OASIS SARIF 2.1.0** (GitHub Code Scanning) output, plus fail-closed local `--diff` / `--fix` mechanical `IMPORTS` repairs.
- **Three first-class interfaces:** Native `tsmi` CLI, embeddable Rust library crate (`trishul-smi`, plus the `tsmi` library alias crate), and GIL-released **PyO3 Python wheels** (`trishul-smi-rust` on PyPI, Python 3.10+).

## Architecture

`trishul-smi-rust` is structured as a strict 7-layer pure-Rust pipeline with zero C/FFI dependencies:

```mermaid
flowchart LR
    S["MIB Sources\n(Local Dir · .zip · HTTP/S)"] --> R["Hardened Readers\n& 64 KiB Sniffer"]
    R --> L["SIMD Lexer &\nMACRO Preprocessor"]
    L --> P["Recursive-Descent Parser\n(Strict / Permissive)"]
    P --> D["BFS Import Closure &\nO(N) OID Resolver"]
    D --> C["Disk Cache\n(JSON v3 / Postcard)"]
    D --> O1["JSON IR v1.1\n+ manifest & oid_index"]
    D --> O2["12-Rule Linter\n(Text · JSON · SARIF 2.1.0)"]
    O1 --> I["Interfaces\n(tsmi CLI · Rust API · PyO3)"]
    O2 --> I
```

See [**docs/architecture.md**](docs/architecture.md) for the full 7-layer breakdown, Tarjan SCC cycle handling, and threat-model bounds.

## Benchmarks

The unreleased candidate uses a private Rust cache namespace. See the [cache upgrade notes](docs/cli.md#shared-source-cache-network--parser-flags) before an offline rollout.

All benchmarks execute strictly **apples-to-apples within the same ecosystem** under identical constrained resources (**1 vCPU core** via `taskset -c 0`, **512 MiB** virtual address-space cap via `prlimit`, 100% offline) on `Intel(R) Xeon(R) 6985P-C` (`rustc 1.100.1 --release`, `Python 3.11.2`).

### Native Rust Crate & `tsmi` CLI vs Same-Ecosystem Flagbearers (`v0.1.1`)

Full **1,768-MIB** LibreNMS real-world corpus (`20` vendor directories) comparing native Rust (`trishul-smi-rust 0.1.1`) against [`mib-rs 0.10.0`](https://crates.io/crates/mib-rs) (Rust) and `libsmi 0.4.8` (`smidump` / `smilint` C CLI):

| Workload (vs Native Flagbearer) | v0.1.1 (Current) | Peer Baseline | Peak RSS (tsmi / Peer) | Speedup |
| --- | ---: | ---: | ---: | ---: |
| Rust Crate Resolve vs `mib-rs 0.10.0` | **1.94 s** | 16.0 s | 104.9 / 281.1 MB | **8.25×** |
| CLI Compile vs `libsmi 0.4.8` (`smidump -f xml`) | **4.16 s** | 89.1 s | 105.6 / 48.0 MB | **21.4×** |
| CLI Compile vs `libsmi 0.4.8` (`smidump -f identifiers`) | **4.16 s** | 11.1 s | 105.6 / 40.5 MB | **2.66×** |
| CLI Lint vs `libsmi 0.4.8` (`smilint -l 3`) | **2.76 s** | 7.57 s | 106.3 / 40.3 MB | **2.74×** |
| CLI Cold Startup (`--version` / `-V`) | **2.24 ms** | 2.46–2.62 ms | 0.8 MB | **1.10×–1.17×** |

*Coverage & RSS notes:* `trishul-smi-rust` resolves **1,768/1,768** MIBs (100.0%, 250,510/250,510 OIDs) and uses −63% RSS vs `mib-rs`, while compiling +65 MIBs over `smidump -f xml` (1,703) and +45 over `smidump -f identifiers` (1,723). `tsmi lint` runs 12 rules with SARIF 2.1.0 and `--fix`; CLI startup is a 5-run median.

> C `libsmi` keeps lower peak RSS (`40–48 MB`) on 250+ MIB enterprise batches, whereas `tsmi` emits full JSON IR across **100.0%** of the corpus without `libsmi`'s `SIGSEGV` crashes on vendor MIBs. Per-vendor breakdowns and synthetic benchmarks live in [**docs/benchmarks.md**](docs/benchmarks.md).

### Python Bindings (`trishul-smi-rust` PyO3) vs Python Ecosystem

Apples-to-apples Python-to-Python JSON compilation comparing legacy **`pysmi 2.0.1`** (`JsonCodeGen`), pure-Python [**`trishul-smi 0.6.1`**](https://github.com/tosumitdhaka/trishul-smi), and the **`trishul-smi-rust 0.1.1` PyO3 wheel** (isolated subprocesses, 1 warmup + 5-run median on a 50-MIB / 2,500-object SMIv2 batch; single cold batch per vendor dir on the 1,768-MIB LibreNMS corpus):

| Workload (JSON Compilation from Python) | pysmi 2.0.1 | [trishul-smi 0.6.1](https://github.com/tosumitdhaka/trishul-smi) (Pure Python) | PyO3 v0.1.1 (Current) | PyO3 vs pysmi | PyO3 vs Pure Python |
| --- | ---: | ---: | ---: | ---: | ---: |
| 50-MIB Cold Batch (2,500 objects) | 571 ms | 384 ms | **15.6 ms** | **36.6×** | **24.6×** |
| 50-MIB Warm Compiler (2,500 objects) | 383 ms | 227 ms | **15.9 ms** | **24.1×** | **14.3×** |
| 50-MIB Cached Recompile (2,500 objects) | 281 ms | 37.5 ms | **15.6 ms** | **18.0×** | **2.4×** |
| LibreNMS Corpus (1,768 MIBs, 20 vendors) | — | 42.4 s | **4.03 s** | — | **10.5×** |

*Pure-Python flagbearer & Peak RSS:* Pure-Python [**`trishul-smi 0.6.1`**](https://github.com/tosumitdhaka/trishul-smi) already outperforms `pysmi 2.0.1` by 1.5× cold, 1.7× warm, and 7.5× cached while cutting Peak RSS by 29–39% (24.1–24.4 MB vs 34.3–39.6 MB), and PyO3 accelerates it another 2.4×–24.6× at 17.0–17.1 MB Peak RSS. On the full LibreNMS corpus, PyO3 uses 109.1 MB vs 258.8 MB (−58% RSS) and compiles 1,768/1,768 vs 1,747/1,768 (+21 MIBs).

## Installation

### Native CLI (`tsmi`)

Requires Rust **1.88+**. The [`trishul-smi`](https://crates.io/crates/trishul-smi) crate provides the `tsmi` executable (the separate [`tsmi`](https://crates.io/crates/tsmi) crate is a library alias):

```sh
# Default features (cli, zip, parallel, watch)
cargo install trishul-smi --locked

# Full build (+ hardened HTTP/HTTPS fetching and postcard binary disk cache)
cargo install trishul-smi --all-features --locked

tsmi --version
# trishul-smi/0.1.1
```

### Rust Library (`Cargo.toml`)

```toml
[dependencies]
trishul-smi = { version = "0.1", default-features = false }
```

### Python Bindings (`trishul-smi-rust` via PyO3)

Pre-built wheels for Python **3.10+** are published on [PyPI](https://pypi.org/project/trishul-smi-rust/):

```sh
python -m pip install trishul-smi-rust
python -c "import trishul_smi_rust as smi; print(smi.version())"
# trishul-smi/0.1.1
```

To build from source with Maturin instead, see [`crates/trishul-smi-py/README.md`](crates/trishul-smi-py/README.md). For the pure-Python reference compiler, see [`trishul-smi`](https://github.com/tosumitdhaka/trishul-smi).

## Quickstart

### 1. CLI (`tsmi`)

Try it immediately on the [bundled test fixture](tests/fixtures/mibs/TEST-E2E-MIB.mib) with zero external MIB downloads:

```sh
git clone --depth 1 --branch v0.1.1 https://github.com/tosumitdhaka/trishul-smi-rust.git
cd trishul-smi-rust
tsmi compile TEST-E2E-MIB -d tests/fixtures/mibs -o ./mibs-output \
  --emit-manifest --emit-oid-index --reproducible --no-texts
```

Common workflows against your own `./mibs` directory (strict RFC mode by default; pass `--permissive` for vendor syntax recovery):

```sh
# Compile IF-MIB and its full transitive IMPORTS closure
tsmi compile IF-MIB -d ./mibs -o ./mibs-output --emit-manifest --emit-oid-index --reproducible

# Watch a MIB directory and recompile on edits
tsmi compile IF-MIB -d ./mibs -o ./mibs-output --watch

# Run strict 12-rule semantic linting and emit SARIF 2.1.0 for GitHub Code Scanning
tsmi lint IF-MIB -d ./mibs --profile strict --format sarif --fail-level all

# Preview and apply safe, local-only mechanical IMPORTS fixes
tsmi lint MY-ENTERPRISE-MIB -d ./mibs --diff
tsmi lint MY-ENTERPRISE-MIB -d ./mibs --fix

# Fast structural validation (or zero-parse 64 KiB header sniff with --fast)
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

## JSON IR Schema 1.1 Output

Each compiled module produces a deterministic `<MODULE>.json` file (optionally paired with `manifest.json` and `oid_index.json`). Excerpt from [`tests/fixtures/golden/IF-MIB.json`](tests/fixtures/golden/IF-MIB.json):

```json
{
  "module": "IF-MIB",
  "language": "SMIv2",
  "schema_version": "1.1",
  "producer_version": "trishul-smi/0.1.1",
  "generated_by": "trishul-smi",
  "objects": {
    "ifOperStatus": {
      "oid": "1.3.6.1.2.1.2.2.1.8",
      "syntax": "INTEGER",
      "enums": { "up": 1, "down": 2, "testing": 3 },
      "max_access": "read-only",
      "status": "current",
      "nodetype": "column"
    }
  }
}
```

See [**docs/json-bundles.md**](docs/json-bundles.md) for the complete schema, `manifest.json`, and `oid_index.json` contract.

## Feature Flags & Capabilities

| Feature | Default | Description |
| --- | :---: | --- |
| `cli` | Yes | Builds the `tsmi` binary and `trishul_smi::cli` module (`clap`). |
| `zip` | Yes | `.zip` archive MIB loading via `ZipReader` (`--mib-zip`) with zip-bomb budgets. |
| `parallel` | Yes | Parallel MIB wave parsing via `rayon` (`--jobs`). |
| `watch` | Yes | Debounced polling watch mode via `MibWatcher` (`--watch`). |
| `http` | No | Hardened HTTP/HTTPS MIB fetching via `HttpReader` (`--online`, `--source`) with SSRF DNS pinning. |
| `binary-cache` | No | Compact `postcard` binary disk caching alongside JSON v3 cache entries. |
| `full` | No | Enables all features (`cli`, `zip`, `parallel`, `watch`, `http`, `binary-cache`). |

## Security & Hardening

- **`#![forbid(unsafe_code)]`** enforced across the entire Rust workspace, with `clippy::unwrap_used`, `clippy::expect_used`, and `clippy::panic` denied in [`Cargo.toml`](Cargo.toml).
- **Bounded parsing:** Strict RFC 2578/2579/2580 recursive-descent parser with `MAX_DEPTH = 128`, O(N) BFS OID resolution with cycle termination, and configurable `max_mib_size` caps.
- **Hardened I/O & readers:** Canonicalized symlink-escape containment and TOCTOU-safe bounded reads (`FileReader`), nested ZIP depth (`MAX_ZIP_DEPTH = 5`) and `4×` aggregate byte budgets (`ZipReader`), SSRF IP blocklists with per-hop DNS pinning (`HttpReader`), and fail-closed local-only `--fix` rewrites with atomic writes.
- **MSRV:** Rust **1.88** (Rust 2024 edition).

## Documentation

| Guide | Contents |
| --- | --- |
| [**Documentation Index**](docs/index.md) | Overview and learning path across all guides |
| [**CLI Reference (`tsmi`)**](docs/cli.md) | Every subcommand, flag, exit code, and workflow |
| [**Rust Library API Guide**](docs/rust-api.md) | `MibCompiler`, `MibResolver`, custom `ReaderChain`, and embedding |
| [**Linting & Auto-Fix Reference**](docs/linting.md) | All 12 lint rules, `core`/`strict` profiles, SARIF 2.1.0, and `--fix` |
| [**JSON IR Schema 1.1 & Bundles**](docs/json-bundles.md) | Full JSON schema, `manifest.json`, and `oid_index.json` contract |
| [**Architecture & Security**](docs/architecture.md) | 7-layer pipeline internals, OID resolution waves, and security model |
| [**Benchmarks & Performance**](docs/benchmarks.md) | Full 3-group, 20-vendor constrained benchmarks and methodology |
| [**Python Bindings (`trishul-smi-rust`)**](crates/trishul-smi-py/README.md) | PyO3 + Maturin installation, API, and pytest suite |
| [**Changelog**](CHANGELOG.md) | Release history, fixes, and Criterion A/B benchmark summaries |

## Commercial Support & Consulting

Need enterprise MIB onboarding, custom vendor parser packs, Rust/Python SNMP telemetry architecture, or dedicated SLA support? Visit [**trishul-dev.com/hire**](https://www.trishul-dev.com/hire) or reach out directly at **[sumit.dhaka@trishul-dev.com](mailto:sumit.dhaka@trishul-dev.com)**.

## Trishul Ecosystem

- [**`trishul-snmp-rust`**](https://github.com/tosumitdhaka/trishul-snmp-rust) — Pure-Rust async SNMPv1/v2c/v3 client that loads `trishul-smi-rust` JSON IR bundles natively.
- [**`trishul-smi`**](https://github.com/tosumitdhaka/trishul-smi) — Pure-Python SMIv1/SMIv2 MIB compiler, validator, and linter (`v0.6.1`).
- [**`trishul-snmp`**](https://github.com/tosumitdhaka/trishul-snmp) — Async Python SNMP client compatible with JSON IR Schema 1.1 bundles.
- [**`trishul-snmp-suite`**](https://github.com/tosumitdhaka/trishul-snmp-suite) — Container-native MIB manager and SNMP lab workbench.
- [**`trishul-ram`**](https://github.com/tosumitdhaka/trishul-ram) — Container-native telecom telemetry mediation engine.

## License

MIT — see [LICENSE](LICENSE).

---

<div align="center">
  <sub>Built with care by <a href="https://www.trishul-dev.com">Trishul Developers</a> · <a href="https://www.trishul-dev.com/hire">Commercial Support</a> · <a href="mailto:sumit.dhaka@trishul-dev.com">sumit.dhaka@trishul-dev.com</a></sub>
</div>
