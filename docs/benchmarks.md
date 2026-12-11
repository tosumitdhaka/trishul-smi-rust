# SMI Compiler & Parser Benchmarks

End-to-end benchmarks comparing **`trishul-smi-rust` (`0.1.0`)** against:

- **Rust SMI ecosystem crates:** [`mib-rs`](https://crates.io/crates/mib-rs) (`0.10.0`), [`snmp-mib`](https://crates.io/crates/snmp-mib) (`0.1.0`)
- **Python `trishul-smi` (`0.6.1`)** (same JSON IR Schema 1.1 specification)
- **Python `pysmi` (`2.0.1`)** (`JsonCodeGen` and `PySnmpCodeGen`) and **`pysnmp` (`7.1.32`)** (`MibBuilder.load_modules`)

## Test Environment

| Component | Details |
| --- | --- |
| **CPU** | 2 × `Intel(R) Xeon(R) 6985P-C` (`x86_64`) |
| **OS** | Linux `6.12.105+` |
| **Rust** | `rustc 1.100.1 (2026-11-25)`, `--release` |
| **Python** | `Python 3.11.2` |
| **Methodology** | 1 warmup + 5 measured runs (3 runs on `large_50x2500`), disk cache disabled, median wall-clock time (ms) |

## Scope Differences (Important for Apples-to-Apples Reading)

1. **Full Compilers (`trishul-smi-rust`, Python `trishul-smi`, `pysmi`):** Read MIB files from disk, parse ASN.1 SMIv1/v2, resolve `IMPORTS` closures and numeric OIDs, and emit compiled JSON IR (or Python classes for `PySnmpCodeGen`) to an output directory on disk.
2. **In-Memory Resolver (`trishul-smi-rust` resolve-only, `mib-rs`):** Read MIB files from disk, parse SMIv1/v2, and build a resolved in-memory MIB model without serializing JSON files to disk.
3. **Minimalist OID/Name Translator (`snmp-mib`):** Uses a lightweight `pest` grammar to extract OID assignments into an in-memory registry; does not parse/validate full SMIv1/v2 types, textual conventions, `NOTIFICATION-TYPE`, `MODULE-COMPLIANCE`, or `SNMPv2-CONF` `MACRO` blocks.
4. **Runtime MIB Loader (`pysnmp`):** `MibBuilder.load_modules()` executes pre-compiled `.py` MIB modules produced by `PySnmpCodeGen` (excluding `pysmi` compilation time).

## Corpora

| Corpus | Modules | Objects | Description |
| --- | --- | --- | --- |
| `small_1x25` | 1 | 25 | Single MIB (`25` `OBJECT-TYPE`s) + `SNMPv2-SMI` |
| `medium_10x250` | 10 | 250 | 10 MIBs (`25` objects each) + `SNMPv2-SMI` |
| `large_50x2500` | 50 | 2,500 | 50 MIBs (`50` objects each) + `SNMPv2-SMI` |
| `heavy_single_1x500` | 1 | 500 | Single large MIB (`500` `OBJECT-TYPE`s) + `SNMPv2-SMI` |
| `real_world_bundle` | 4 root (12 total) | — | `IF-MIB`, `SNMPv2-MIB`, `IPV6-TC`, `TEST-E2E-MIB` + base SMIv2 MIBs |

## Results: Full Compile vs In-Memory Parse/Resolve (Median ms)

Lower is faster.

| Tool / Mode | `small_1x25` | `medium_10x250` | `large_50x2500` | `heavy_single_1x500` | `real_world_bundle` |
| --- | ---: | ---: | ---: | ---: | ---: |
| **`trishul-smi-rust` (resolve-only, 1t)** | **0.209** | **0.989** | **9.177** | **1.546** | **1.543** |
| **`trishul-smi-rust` (resolve-only, par)** | **0.192** | **0.952** | 9.635 | **1.524** | **1.529** |
| **`trishul-smi-rust` (compile `texts=ON`, 1t)** | 0.395 | 2.539 | 19.994 | 3.122 | 3.190 |
| **`trishul-smi-rust` (compile `texts=OFF`, 1t)** | 0.345 | 2.470 | 19.643 | 3.041 | 2.819 |
| **`trishul-smi-rust` (compile `texts=ON`, par)** | 0.350 | 2.504 | 19.647 | 3.137 | 3.108 |
| `mib-rs 0.10.0` (1t) | 1.009 | 3.112 | 25.241 | 4.199 | 3.498 |
| `mib-rs 0.10.0` (par) | 0.967 | 2.896 | 27.201 | 4.211 | 3.518 |
| `snmp-mib 0.1.0` (OID/name only) | 0.337 | 1.320 | 10.681 | 2.156 | *Parse error*[^1] |
| Python `trishul-smi 0.6.1` (`texts=ON`) | 4.473 | 31.511 | 267.851 | 45.938 | 30.538 |
| Python `trishul-smi 0.6.1` (`texts=OFF`) | 4.187 | 30.778 | 254.454 | 47.244 | 29.111 |
| `pysnmp 7.1.32` (`MibBuilder.load_modules`, pre-compiled `.py`) | 23.088 | 52.035 | 324.136 | 86.219 | 39.186 |
| `pysmi 2.0.1` (`JsonCodeGen`) | 214.706 | 258.208 | 742.927 | 284.310 | 276.060 |
| `pysmi 2.0.1` (`PySnmpCodeGen`) | 269.546 | 730.159 | 2,991.557 | 364.886 | 517.590 |

[^1]: `snmp-mib 0.1.0` failed to parse `SNMPv2-CONF.mib` (`expected Exports, Imports, or Assignment` on `END` / `MACRO` definitions).

## Speedup Summary (`trishul-smi-rust` vs Alternatives)

| Comparison | `small_1x25` | `medium_10x250` | `large_50x2500` | `heavy_single_1x500` | `real_world_bundle` |
| --- | ---: | ---: | ---: | ---: | ---: |
| **Resolve-only vs `mib-rs 0.10.0` (1t)** | **4.8×** | **3.1×** | **2.8×** | **2.7×** | **2.3×** |
| **Full compile vs `mib-rs 0.10.0` (resolve-only)** | **2.6×** | **1.2×** | **1.3×** | **1.3×** | **1.1×** |
| **Full compile vs Python `trishul-smi 0.6.1`** | **11.3×** | **12.4×** | **13.4×** | **14.7×** | **9.6×** |
| **Full compile vs `pysmi 2.0.1` (`JsonCodeGen`)** | **543.6×** | **101.7×** | **37.2×** | **91.1×** | **86.5×** |
| **Full compile vs `pysmi 2.0.1` (`PySnmpCodeGen`)** | **682.4×** | **287.6×** | **149.6×** | **116.9×** | **162.3×** |
| **Full compile vs `pysnmp 7.1.32` (`.py` load only)** | **58.5×** | **20.5×** | **16.2×** | **27.6×** | **12.3×** |

## Cold CLI Invocation (`tsmi compile --cache-dir ""`)

Measures full subprocess startup, argument parsing, MIB compilation, and JSON output to disk:

| CLI Binary | `small_1x25` (ms) | `medium_10x250` (ms) |
| --- | ---: | ---: |
| **`tsmi` (Rust `0.1.0`)** | **1.931** | **3.840** |
| `tsmi` (Python `0.6.1`) | 236.677 | 276.961 |
| **Rust CLI Speedup** | **122.6×** | **72.1×** |

## Key Takeaways

- **Fastest full SMIv1/v2 resolver in Rust:** In resolve-only mode, `trishul-smi-rust` is **2.3×–4.8× faster** than `mib-rs 0.10.0`, and even **with full JSON IR serialization + atomic disk writes enabled**, `trishul-smi-rust` still beats `mib-rs` in-memory resolution across all 5 corpora.
- **Order-of-magnitude faster than Python `trishul-smi`:** Across all corpora, `trishul-smi-rust` compiles JSON IR **9.6×–14.7× faster** in-process and **72×–123× faster** on cold CLI invocations.
- **37×–544× faster than `pysmi` / 12×–58× faster than `pysnmp`:** Full Rust JSON IR compilation takes **3.19 ms** for the real-world `IF-MIB` + `SNMPv2-MIB` + `IPV6-TC` + `TEST-E2E-MIB` bundle, versus **276.06 ms** for `pysmi` JSON, **517.59 ms** for `pysmi` PySNMP codegen, and **39.19 ms** just to import pre-compiled `.py` modules in `pysnmp`.
