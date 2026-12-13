<div align="center">

# trishul-smi-rust

**Compile vendor MIBs into JSON before your SNMP application starts.**

[![crates.io trishul-smi](https://img.shields.io/crates/v/trishul-smi?style=flat&color=E8792A)](https://crates.io/crates/trishul-smi)
[![Rust 1.88+](https://img.shields.io/badge/Rust-1.88%2B-2563EB?style=flat)](Cargo.toml)
[![CI](https://img.shields.io/github/actions/workflow/status/tosumitdhaka/trishul-smi-rust/ci.yml?branch=main&style=flat&label=CI)](https://github.com/tosumitdhaka/trishul-smi-rust/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/github/license/tosumitdhaka/trishul-smi-rust?style=flat&color=16A34A)](LICENSE)

[![crates.io downloads](https://img.shields.io/crates/d/trishul-smi?style=flat&label=crates%20downloads&color=0EA5E9)](https://crates.io/crates/trishul-smi)
[![GitHub Stars](https://img.shields.io/github/stars/tosumitdhaka/trishul-smi-rust?style=flat&logo=github&color=F59E0B)](https://github.com/tosumitdhaka/trishul-smi-rust/stargazers)

**[1,768/1,768 LibreNMS MIBs](docs/benchmarks.md)** · **4.16 s** for CLI JSON export (v0.1.1)

[Quick start](#quickstart) · [Installation](#installation) · [Benchmarks](#benchmarks) · [Docs](#documentation)

<sub>Part of the <a href="https://www.trishul-dev.com/">Trishul Ecosystem</a></sub>

</div>

The Rust compiler resolves SMIv1 and SMIv2 imports and object identifiers (OIDs), so
your application can load the result without parsing ASN.1 at runtime.

Use the [CLI](docs/cli.md) to check MIBs in CI, embed the [Rust library](docs/rust-api.md),
or call the same compiler from [Python](https://pypi.org/project/trishul-smi-rust/).

## Quickstart

Install the CLI with Rust 1.88 or later. The [`trishul-smi` crate](https://crates.io/crates/trishul-smi)
provides the `tsmi` executable. The separate `tsmi` crate is a library alias.

```sh
cargo install trishul-smi --version 0.1.1 --locked
tsmi --version
# trishul-smi/0.1.1
```

To try the [bundled test MIB](tests/fixtures/mibs/TEST-E2E-MIB.mib), clone the repository
or start in an existing checkout and skip the first two commands. The compile
step needs no device or external MIB download.

```sh
git clone --depth 1 --branch v0.1.1 https://github.com/tosumitdhaka/trishul-smi-rust.git
cd trishul-smi-rust
tsmi compile TEST-E2E-MIB -d tests/fixtures/mibs -o ./mibs-output \
  --emit-manifest --emit-oid-index --reproducible --no-texts
```

Open `mibs-output/TEST-E2E-MIB.json` to see the compiled module.
`manifest.json` lists the modules in the bundle, and `oid_index.json` indexes
the objects by OID. Omit `--no-texts` to keep descriptions.

## Installation

### Rust library

Add the compiler to your project's `Cargo.toml` without the CLI and other default features:

```toml
[dependencies]
trishul-smi = { version = "0.1", default-features = false }
```

### Python bindings

In a Python 3.10+ virtual environment, install the
[PyO3 package from PyPI](https://pypi.org/project/trishul-smi-rust/):

```sh
python -m pip install trishul-smi-rust==0.1.1
python -c "import trishul_smi_rust as smi; print(smi.version())"
```

To build from source with Maturin instead, see the [bindings guide](crates/trishul-smi-py/README.md).
For the pure Python implementation, see [`trishul-smi`](https://github.com/tosumitdhaka/trishul-smi).

### Optional CLI features

For HTTP fetching and the binary disk cache, install the CLI with all features
instead of the default build:

```sh
cargo install trishul-smi --version 0.1.1 --all-features --locked
```

## Working with your MIBs

The examples below use `./mibs` for your MIBs and their imports. From a
checkout, you can use `tests/fixtures/mibs` instead for the IF-MIB examples.
Parsing is strict by default; use `--permissive` when you need to recover
from common vendor syntax errors.

### CLI

```sh
# Compile IF-MIB and its imports
tsmi compile IF-MIB -d ./mibs -o ./mibs-output --reproducible

# Validate a single file
tsmi check ./mibs/IF-MIB.mib

# Emit SARIF for CI and fail on warnings as well as errors
tsmi lint IF-MIB -d ./mibs --profile strict --format sarif --fail-level all
```

The [linter](docs/linting.md) runs eight rules in the default `core` profile
and twelve in `strict`. Preview import repairs with `--diff` before using
`--fix` to modify local files. See the [CLI reference](docs/cli.md) for
watch mode, ZIP input, and batch checks.

<details>
<summary>CLI Exit Codes</summary>

| Code | Meaning |
| :---: | --- |
| `0` | Success (or lint findings below `--fail-level`) |
| `1` | Compilation error, lint findings meeting `--fail-level`, or validation failure |
| `2` | CLI usage error or invocation of a disabled Cargo feature |

</details>

### Rust library API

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

### Python API (`trishul_smi_rust`)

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

Each module gets a `<MODULE>.json` file. This excerpt from the
[IF-MIB fixture](tests/fixtures/golden/IF-MIB.json) shows how to read the
operational state of an interface: `enums` maps labels to integer values,
and `max_access` records the object's access level.

```json
{
  "module": "IF-MIB",
  "language": "SMIv2",
  "schema_version": "1.1",
  "objects": {
    "ifOperStatus": {
      "oid": "1.3.6.1.2.1.2.2.1.8",
      "syntax": "INTEGER",
      "enums": { "up": 1, "down": 2, "testing": 3 },
      "max_access": "read-only",
      "status": "current"
    }
  }
}
```

See the [bundle reference](docs/json-bundles.md) for the complete schema
and optional manifest and OID index.

## Benchmarks

On the project's LibreNMS corpus, [v0.1.0](https://github.com/tosumitdhaka/trishul-smi-rust/blob/v0.1.0/docs/benchmarks.md)
compiled 1,766 of 1,768 MIBs. [v0.1.1](https://github.com/tosumitdhaka/trishul-smi-rust/releases/tag/v0.1.1)
compiled all 1,768. This is coverage of a specific corpus, not a guarantee
that every vendor file will pass strict validation.

The v0.1.1 runs used one CPU core and a 512 MiB address-space limit, offline.
Times are totals for one cold batch per vendor directory across 20 directories.
Each pair lists Trishul first, then the comparison tool.

| Workload | Wall time | MIBs processed successfully | Peak RSS | Speedup |
| --- | ---: | ---: | ---: | ---: |
| CLI: `tsmi compile` (JSON) vs libsmi 0.4.8 `smidump -f xml` | 4.16 s vs 89.06 s | 1,768 vs 1,703 | 105.6 MB vs 48.0 MB | 21.4× |
| Python API: PyO3 vs pure Python `trishul-smi` 0.6.1 (JSON with descriptions) | 4.03 s vs 42.44 s | 1,768 vs 1,747 | 109.1 MB vs 258.8 MB | 10.5× |
| Rust API: in-memory resolution vs `mib-rs` 0.10.0 (no JSON writes) | 1.94 s vs 15.97 s | 1,768 vs 1,768 | 104.9 MB vs 281.1 MB | 8.25× |

The CLI comparison uses different output formats. The Rust CLI completed
more modules in less time but used more peak memory than `smidump`.
The [benchmark report](docs/benchmarks.md) includes per-vendor results,
lint timings, native Rust JSON compilation, and methodology.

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

- The Rust workspace [forbids unsafe code](Cargo.toml) and sets a minimum Rust version of 1.88.
- The parser limits nesting depth and supports a configurable maximum MIB size.
- The [architecture guide](docs/architecture.md) describes local file handling, ZIP limits, and optional HTTP fetching.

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

- [`trishul-snmp-rust`](https://github.com/tosumitdhaka/trishul-snmp-rust) and [`trishul-snmp`](https://github.com/tosumitdhaka/trishul-snmp) load compiled JSON bundles in Rust and Python.
- [`trishul-smi`](https://github.com/tosumitdhaka/trishul-smi) is the pure Python MIB compiler.

[Trishul ecosystem](https://www.trishul-dev.com) · [Commercial support](https://www.trishul-dev.com/hire)

## License

MIT. See [LICENSE](LICENSE).
