# Benchmarks & Performance Reference

End-to-end, constrained-resource benchmarks comparing **`trishul-smi-rust` (`0.1.0`)** against:

- **Rust SMI ecosystem crates:** [`mib-rs`](https://crates.io/crates/mib-rs) (`0.10.0`), [`snmp-mib`](https://crates.io/crates/snmp-mib) (`0.1.0`)
- **Python `trishul-smi` (`0.6.1`)** (identical JSON IR Schema 1.1 specification)
- **Python `pysmi` (`2.0.1`)** (`JsonCodeGen`, `PySnmpCodeGen`, `mibdump`) and **`pysnmp` (`7.1.32`)** (`MibBuilder.load_modules`)

## 1. Constrained Resource Envelope & Fairness Contract

Mirroring the fairness contract in Python `trishul-smi`'s `docs/benchmarks.md` and `scripts/test_vendor_corpus.py`, every benchmark run executes under strict, reproducible resource constraints:

| Parameter | Value |
| --- | --- |
| **CPU Constraint** | `taskset -c 0` (pinned to **1 vCPU core**) + `RAYON_NUM_THREADS=1` |
| **Memory Constraint** | `prlimit --as=536870912` (**512 MiB** virtual address space cap) |
| **Peak RSS Metric** | Exact per-subprocess `ru_maxrss` via `os.wait4` (MiB) |
| **Process Isolation** | Fresh subprocess per run, isolated Python venv, `PYTHONPATH` unset, **100% offline** |
| **Statistics** | 1 warmup + **5-run median** (3-run median on `large_50x2500` and LibreNMS vendor corpora) |
| **Host Hardware** | `Intel(R) Xeon(R) 6985P-C` (`x86_64`), Linux `6.12.105+`, `rustc 1.100.1` (`--release`), `Python 3.11.2` |
| **Real-World Corpus** | Shallow sparse checkout of [`librenms/librenms`](https://github.com/librenms/librenms) at commit `511b1b6` (**312 real-world MIBs**) |

### Scope Differences (Apples-to-Apples Notes)

1. **Full Compilers (`trishul-smi-rust`, Python `trishul-smi`, `pysmi`):** Read MIB files from disk, parse ASN.1 SMIv1/v2, resolve `IMPORTS` closures and numeric OIDs, and emit compiled JSON IR (or Python modules for `PySnmpCodeGen`) to disk.
2. **In-Memory Resolvers (`trishul-smi-rust` resolve-only, `mib-rs`):** Read MIB files from disk, parse SMIv1/v2, and construct a resolved in-memory MIB model without serializing JSON to disk. Note that `mib-rs` (`source::dir`) indexes all files in the search directory up front, whereas `trishul-smi-rust` (`FileReader`) resolves requested modules directly by filename.
3. **Minimalist OID/Name Translator (`snmp-mib`):** Uses a lightweight `pest` grammar to extract OID↔name mappings without full SMIv1/v2 type/macro validation.
4. **Runtime MIB Loader (`pysnmp`):** `MibBuilder.load_modules()` imports pre-compiled `.py` modules emitted by `PySnmpCodeGen` (excluding `pysmi` compilation time).

## 2. CLI Startup Latency & Peak RSS (1 vCPU / 512 MiB)

| Command | `tsmi` Rust (`0.1.0`) | `tsmi` Python (`0.6.1`) | `pysmi` `mibdump` (`2.0.1`) | Speedup vs Python `tsmi` | Speedup vs `pysmi` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `--help` | **3.83 ms** (7.39 MB) | 71.63 ms (9.75 MB) | 164.49 ms (20.59 MB) | **18.7×** | **42.9×** (-64% RSS) |
| `--version` | **3.52 ms** (7.39 MB) | 22.21 ms (7.39 MB) | 164.90 ms (20.59 MB) | **6.3×** | **46.8×** (-64% RSS) |

## 3. Real-World Core Network Bundle (`librenms/librenms@511b1b6`)

Compiles/loads **10 production IETF/IEEE MIBs** (`IF-MIB`, `IP-MIB`, `TCP-MIB`, `UDP-MIB`, `SNMPv2-MIB`, `HOST-RESOURCES-MIB`, `ENTITY-MIB`, `BRIDGE-MIB`, `LLDP-MIB`, `BGP4-MIB`) and their full transitive `IMPORTS` closure directly from LibreNMS `mibs/` (252 files on disk), cache disabled:

| Tool / Mode | In-Process Median (ms) | Wall-Clock Median (ms) | Peak RSS (MB) | Resolved / Compiled | Speedup (`trishul-smi-rust` compile) |
| --- | ---: | ---: | ---: | ---: | ---: |
| **`trishul-smi-rust` (resolve-only)** | **15.15** | **19.75** | **7.40** | 10/10 | — |
| **`trishul-smi-rust` (compile `texts=ON`)** | **31.79** | **36.45** | **9.35** | 10/10 | 1.0× |
| **`trishul-smi-rust` (compile `texts=OFF`)** | **28.27** | **33.08** | **9.23** | 10/10 | 1.1× |
| `mib-rs 0.10.0` (resolve-only) | 231.03 | 238.22 | 14.88 | 10/10 | **7.3×** (15.2× resolve-only) |
| `snmp-mib 0.1.0` (OID/name only) | 11.58 | 15.65 | 7.40 | *0/10*[^1] | — |
| `pysnmp 7.1.32` (`.py` load only) | 192.76 | 266.82 | 26.37 | 10/10 | **6.1×** (-65% RSS) |
| Python `trishul-smi 0.6.1` (`texts=ON`) | 370.77 | 443.09 | 27.85 | 10/10 | **11.7×** (-66% RSS) |
| Python `trishul-smi 0.6.1` (`texts=OFF`) | 371.98 | 448.88 | 27.52 | 10/10 | **11.7×** (-66% RSS) |
| `pysmi 2.0.1` (`JsonCodeGen`) | 847.87 | 980.11 | 34.13 | 10/10 | **26.7×** (-73% RSS) |
| `pysmi 2.0.1` (`PySnmpCodeGen`) | 1,653.32 | 1,781.21 | 38.83 | 10/10 | **52.0×** (-76% RSS) |

[^1]: `snmp-mib 0.1.0` failed to parse `RFC-1212` (`expected Exports, Imports, or Assignment` on `END` / `MACRO` definitions).

## 4. Real-World LibreNMS Vendor Corpora (312 MIBs, Dry-Run, 1 vCPU / 512 MiB)

Mirrors Python `trishul-smi`'s `scripts/test_vendor_corpus.py` across LibreNMS `standard` (`252` IETF/IANA MIBs) plus 4 real-world vendor directories (`arista`, `mimosa`, `juniper`, `nokia`), comparing strict vs `--permissive` pass rates, in-process median latency, and Peak RSS:

| Vendor Corpus | `trishul-smi-rust` (Strict) | `trishul-smi-rust` (Permissive) | `mib-rs 0.10.0` | Python `trishul-smi 0.6.1` (Permissive) | `pysmi 2.0.1` (`JsonCodeGen`) |
| --- | ---: | ---: | ---: | ---: | ---: |
| `standard` (252) | 227/252 · **474.3 ms** (86.0 MB) | **251/252 (99.6%)** · **501.9 ms** (94.6 MB) | *0/252*[^2] · 1,083.7 ms (156.4 MB) | 250/252 (99.2%) · 3,609.6 ms (78.1 MB) | *omitted* |
| `arista` (8) | 8/8 · **9.8 ms** (7.5 MB) | **8/8 (100%)** · **9.7 ms** (7.5 MB) | 8/8 · 213.4 ms (9.2 MB) | 8/8 · 142.7 ms (21.6 MB) | 8/8 · 491.8 ms (34.0 MB) |
| `mimosa` (4) | 4/4 · **5.6 ms** (7.5 MB) | **4/4 (100%)** · **5.5 ms** (7.5 MB) | 4/4 · 213.9 ms (9.3 MB) | 4/4 · 136.9 ms (24.3 MB) | 4/4 · 374.2 ms (33.9 MB) |
| `juniper` (13) | 13/13 · **9.1 ms** (7.5 MB) | **13/13 (100%)** · **9.1 ms** (7.5 MB) | 13/13 · 236.1 ms (9.2 MB) | 13/13 · 148.9 ms (22.4 MB) | 13/13 · 457.9 ms (34.0 MB) |
| `nokia` (35) | 17/35 · 195.4 ms (21.7 MB) | **35/35 (100%)** · **1,018.1 ms** (143.5 MB) | 35/35 · 1,440.5 ms (234.0 MB) | 35/35 · 5,514.8 ms (112.9 MB) | 35/35 · 13,144.4 ms (162.7 MB) |
| **TOTAL (312)** | **269/312 (86.2%)** · **694.2 ms** | **311/312 (99.7%)** · **1,544.3 ms** | 60/312 · 3,187.6 ms | 310/312 (99.4%) · 9,552.9 ms | — |

[^2]: `mib-rs 0.10.0` aborted `standard` (252 MIBs) with `diagnostic threshold exceeded` under its default diagnostic config.

- Across all **312 real-world LibreNMS MIBs**, `trishul-smi-rust --permissive` achieves a **99.7% pass rate (`311/312`)** in **1.54 s** total on 1 vCPU core — **6.2× faster** than Python `trishul-smi 0.6.1` (`310/312` in `9.55 s`).
- On the massive `nokia` (35 TIMETRA MIBs) vendor bundle, `trishul-smi-rust --permissive` is **1.4× faster than `mib-rs 0.10.0` with 39% lower Peak RSS** (143.5 MB vs 234.0 MB), **5.4× faster** than Python `trishul-smi 0.6.1`, and **12.9× faster** than `pysmi 2.0.1`.

## 5. Identical 4 Synthetic Corpora (1 vCPU / 512 MiB)

Matches the exact 4 synthetic SMIv2 corpora from Python `trishul-smi`'s `docs/benchmarks.md` (`Small`: 1 MIB / 25 `OBJECT-TYPE` + 2 `TC` + 1 `NOTIFICATION-TYPE`; `Medium`: 10 MIBs / 250 `OT` + 20 `TC`; `Large`: 50 MIBs / 2,500 `OT` + 100 `TC`; `Heavy Single`: 1 MIB / 500 `OT` + 50 `TC`). Values are **in-process median ms (Peak RSS MB)**:

| Tool / Mode | `small_1x25` | `medium_10x250` | `large_50x2500` | `heavy_single_1x500` |
| --- | ---: | ---: | ---: | ---: |
| **`trishul-smi-rust` (resolve-only)** | **0.61 ms** (7.7 MB) | **1.60 ms** (7.7 MB) | **9.19 ms** (7.7 MB) | **2.49 ms** (7.7 MB) |
| **`trishul-smi-rust` (compile `texts=ON`)** | **1.16 ms** (7.7 MB) | **3.56 ms** (7.7 MB) | **20.35 ms** (10.2 MB) | **4.98 ms** (7.7 MB) |
| **`trishul-smi-rust` (compile `texts=OFF`)** | **0.98 ms** (7.7 MB) | **3.42 ms** (7.7 MB) | **19.36 ms** (10.2 MB) | **4.72 ms** (7.7 MB) |
| `mib-rs 0.10.0` (resolve-only) | 1.32 ms (7.7 MB) | 3.64 ms (7.7 MB) | 24.04 ms (13.7 MB) | 5.68 ms (7.7 MB) |
| `snmp-mib 0.1.0` (OID/name only) | 0.62 ms (7.7 MB) | 1.68 ms (7.7 MB) | 11.38 ms (7.7 MB) | 2.98 ms (7.7 MB) |
| Python `trishul-smi 0.6.1` (`texts=ON`) | 67.86 ms (20.2 MB) | 95.02 ms (20.3 MB) | 334.14 ms (21.7 MB) | 111.03 ms (21.4 MB) |
| Python `trishul-smi 0.6.1` (`texts=OFF`) | 68.00 ms (20.1 MB) | 94.45 ms (20.3 MB) | 336.06 ms (21.8 MB) | 111.15 ms (20.9 MB) |
| `pysnmp 7.1.32` (`.py` load only) | 35.33 ms (17.0 MB) | 58.97 ms (17.0 MB) | 312.88 ms (28.3 MB) | 92.47 ms (32.7 MB) |
| `pysmi 2.0.1` (`JsonCodeGen`) | 306.87 ms (33.5 MB) | 367.26 ms (33.5 MB) | 762.07 ms (34.0 MB) | 392.46 ms (33.4 MB) |
| `pysmi 2.0.1` (`PySnmpCodeGen`) | 363.78 ms (35.9 MB) | 825.68 ms (35.5 MB) | 3,179.47 ms (39.9 MB) | 450.77 ms (35.1 MB) |

## 6. CLI End-to-End Compilation (Cold & Warm Disk Cache, 1 vCPU / 512 MiB)

Full subprocess wall-clock median (ms) and Peak RSS (MB) for `tsmi compile -j 1`:

| Workload | `tsmi` Rust (`0.1.0`) | `tsmi` Python (`0.6.1`) | Speedup | RSS Delta |
| --- | ---: | ---: | ---: | ---: |
| Cold `small_1x25` | **5.64 ms** (7.70 MB) | 317.92 ms (33.96 MB) | **56.4×** | **-77%** |
| Cold `medium_10x250` | **6.72 ms** (7.70 MB) | 281.48 ms (33.81 MB) | **41.9×** | **-77%** |
| Warm Disk Cache `medium_10x250` | **6.40 ms** (7.70 MB) | 197.58 ms (29.16 MB) | **30.9×** | **-74%** |
| Cold `large_50x2500` | **26.21 ms** (10.67 MB) | 542.04 ms (35.21 MB) | **20.7×** | **-70%** |
| Warm Disk Cache `large_50x2500` | **28.07 ms** (10.95 MB) | 276.63 ms (33.29 MB) | **9.9×** | **-67%** |
| Cold `heavy_single_1x500` | **8.46 ms** (7.70 MB) | 316.53 ms (34.66 MB) | **37.4×** | **-78%** |
