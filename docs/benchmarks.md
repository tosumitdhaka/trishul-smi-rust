# Benchmarks & Performance Reference

Constrained-resource, apples-to-apples benchmarks comparing **`trishul-smi-rust` (`0.1.0`)** against:

- **[`mib-rs`](https://crates.io/crates/mib-rs) (`0.10.0`)** — pure-Rust SMIv1/SMIv2 parser and resolver
- **[`snmp-mib`](https://crates.io/crates/snmp-mib) (`0.1.0`)** — lightweight Rust `pest`-based OID↔name loader
- **Python [`trishul-smi`](https://github.com/tosumitdhaka/trishul-smi) (`0.6.1`)** — reference JSON IR Schema 1.1 compiler

## 1. Constrained Resource Envelope & Apples-to-Apples Contract

Every benchmark runs inside an identical constrained execution envelope with zero network access:

| Parameter | Value |
| --- | --- |
| **CPU Constraint** | `taskset -c 0` (pinned to **1 vCPU core**) + `RAYON_NUM_THREADS=1` |
| **Memory Constraint** | `prlimit --as=536870912` (**512 MiB** virtual address space cap) |
| **Peak RSS Metric** | Exact per-subprocess `ru_maxrss` via `os.wait4` (MiB) |
| **Process Isolation** | Fresh subprocess per run, isolated Python venv, `PYTHONPATH` unset, **100% offline** |
| **Statistics** | 1 warmup + **5-run median** on CLI, Core 10 bundle, and 4 synthetic corpora; single cold batch per vendor directory on the 1,768-MIB LibreNMS corpus |
| **Host Hardware** | `Intel(R) Xeon(R) 6985P-C` (`x86_64`), Linux `6.12.105+`, `rustc 1.100.1` (`--release`), `Python 3.11.2` |
| **Real-World Corpus** | Shallow sparse checkout of [`librenms/librenms`](https://github.com/librenms/librenms) at commit `511b1b6` (**1,768 real-world MIBs** across 20 directories) |

### Apples-to-Apples Pairing

To keep comparisons strictly fair, each table groups tools by equivalent work performed:

1. **Full JSON IR Compilation (`trishul-smi-rust` vs Python `trishul-smi 0.6.1`):** Identical JSON IR Schema 1.1 compilation to disk (`texts=ON` and `texts=OFF`), CLI startup, cold CLI end-to-end, and warm disk cache.
2. **In-Memory Parse + Resolve (`trishul-smi-rust` resolve-only vs `mib-rs 0.10.0` vs `snmp-mib 0.1.0`):** Pure in-memory MIB loading and OID resolution without JSON serialization to disk. For real-world vendor MIBs, `mib-rs` is configured with `DiagnosticConfig::silent()` and `ResolverStrictness::Permissive` to match `trishul-smi --permissive` fairly. Note that `mib-rs` (`source::dir`) indexes all files in search directories up front, while `trishul-smi-rust` (`FileReader`) resolves requested modules directly by filename.

## 2. Real-World 1,768-MIB Enterprise Corpus (`librenms/librenms@511b1b6`)

All 20 standard + enterprise vendor directories (**1,768 MIB files**, dry-run / resolve, permissive mode, 1 vCPU / 512 MiB):

| Vendor Corpus | MIBs | `trishul-smi-rust` (`0.1.0`, Permissive) | `mib-rs` (`0.10.0`, Permissive) | `snmp-mib` (`0.1.0`) | Python `trishul-smi` (`0.6.1`, Permissive) |
| --- | ---: | ---: | ---: | ---: | ---: |
| `standard` | 252 | 251 · **408.7 ms** (94.6 MB) | 252 · 1,070.7 ms (156.6 MB) | 0 | 250 · 3,496.1 ms (77.6 MB) |
| `cisco` | 286 | 286 · **1,247.1 ms** (178.8 MB) | 286 · 1,518.7 ms (276.6 MB) | 0 | 276 · 7,954.0 ms (185.6 MB) |
| `comware` | 271 | 271 · **621.3 ms** (93.1 MB) | 271 · 1,201.5 ms (145.0 MB) | 0 | 271 · 3,611.9 ms (77.4 MB) |
| `huawei` | 243 | 243 · **1,103.3 ms** (178.4 MB) | 243 · 1,928.9 ms (281.5 MB) | 0 | 240 · 8,969.4 ms (262.4 MB) |
| `enterasys` | 119 | 119 · **191.1 ms** (38.4 MB) | 119 · 685.7 ms (61.6 MB) | 0 | 119 · 1,388.6 ms (41.2 MB) |
| `hp` | 99 | 99 · **378.8 ms** (81.4 MB) | 99 · 921.7 ms (128.3 MB) | 0 | 99 · 2,943.7 ms (62.8 MB) |
| `ciena` | 85 | 85 · **202.2 ms** (44.7 MB) | 85 · 725.0 ms (73.2 MB) | 0 | 85 · 1,575.4 ms (44.5 MB) |
| `dlink` | 82 | 81 · **95.5 ms** (22.0 MB) | 82 · 577.1 ms (34.9 MB) | 0 | 77 · 1,692.9 ms (76.9 MB) |
| `dell` | 62 | 62 · **179.2 ms** (38.8 MB) | 62 · 745.4 ms (59.4 MB) | 0 | 62 · 1,582.5 ms (43.6 MB) |
| `extreme` | 51 | 51 · **67.8 ms** (17.8 MB) | 51 · 533.6 ms (28.4 MB) | 0 | 51 · 616.7 ms (28.9 MB) |
| `brocade` | 46 | 46 · **86.6 ms** (22.8 MB) | 46 · 569.2 ms (34.7 MB) | 0 | 46 · 794.8 ms (30.6 MB) |
| `fortinet` | 39 | 39 · **67.8 ms** (20.4 MB) | 39 · 542.8 ms (32.5 MB) | 39 | 39 · 700.0 ms (34.2 MB) |
| `arubaos-cx` | 35 | 35 · **52.1 ms** (14.2 MB) | 35 · 522.5 ms (21.7 MB) | 0 | 35 · 495.8 ms (29.1 MB) |
| `nokia` | 35 | 35 · **1,097.3 ms** (143.7 MB) | 35 · 1,868.3 ms (234.4 MB) | 0 | 35 · 5,395.7 ms (103.0 MB) |
| `ericsson` | 30 | 30 · **34.9 ms** (10.2 MB) | 30 · 498.3 ms (16.4 MB) | 0 | 30 · 411.2 ms (29.4 MB) |
| `juniper` | 13 | 13 · **9.6 ms** (7.0 MB) | 13 · 490.7 ms (10.2 MB) | 13 | 13 · 157.2 ms (22.0 MB) |
| `arista` | 8 | 8 · **9.3 ms** (6.9 MB) | 8 · 465.1 ms (10.2 MB) | 8 | 8 · 177.5 ms (25.0 MB) |
| `alcatel` | 4 | 4 · **2.1 ms** (6.9 MB) | 4 · 444.2 ms (10.2 MB) | 0 | 3 · 145.1 ms (23.3 MB) |
| `ceraos` | 4 | 4 · **39.9 ms** (11.8 MB) | 4 · 509.0 ms (20.2 MB) | 0 | 4 · 379.6 ms (25.8 MB) |
| `mimosa` | 4 | 4 · **5.4 ms** (7.0 MB) | 4 · 463.7 ms (10.1 MB) | 4 | 4 · 142.8 ms (24.2 MB) |
| **TOTAL** | **1,768** | **1,766 (99.9%) · 5.90 s** (max 178.8 MB) | **1,768 (100%) · 16.28 s** (max 281.5 MB) | **64 (3.6%)** | **1,747 (98.8%) · 42.63 s** (max 262.4 MB) |

- **vs. `mib-rs 0.10.0`:** **2.76× faster overall** across all 1,768 real-world MIBs (**5.90 s** vs **16.28 s**) with **36% lower Peak RSS** (178.8 MB vs 281.5 MB), and **1.22×–1.93× faster** even on the largest single vendor bundles (`cisco`, `huawei`, `comware`, `nokia`) where directory-scan overhead is amortized.
- **vs. Python `trishul-smi 0.6.1`:** **7.23× faster overall** (**5.90 s** vs **42.63 s**), higher real-world pass rate (**1,766/1,768 = 99.9%** vs **1,747/1,768 = 98.8%**), and **32% lower Peak RSS**. (`trishul-smi-rust` strict mode passed **1,685/1,768 = 95.3%** in **4.54 s**, with `--permissive` rescuing +81 vendor MIBs.)
- **vs. `snmp-mib 0.1.0`:** `snmp-mib` loaded 4 of 20 vendor directories (`64/1,768` MIBs) cleanly and returned parse errors on the remaining 16 directories (e.g., `RFC-1212` / `SNMPv2-CONF` `MACRO` blocks).

## 3. Real-World Core 10 Network Bundle (`librenms@511b1b6`, 5-Run Median)

Compiles/loads **10 production IETF/IEEE MIBs** (`IF-MIB`, `IP-MIB`, `TCP-MIB`, `UDP-MIB`, `SNMPv2-MIB`, `HOST-RESOURCES-MIB`, `ENTITY-MIB`, `BRIDGE-MIB`, `LLDP-MIB`, `BGP4-MIB`) + full transitive `IMPORTS` closure (1 vCPU / 512 MiB, cache disabled):

### 3.1 In-Memory Parse & Resolve (Rust Ecosystem)

| Tool | In-Process Median | Wall-Clock Median | Peak RSS | Resolved |
| --- | ---: | ---: | ---: | ---: |
| **`trishul-smi-rust` (resolve-only)** | **14.89 ms** | **19.16 ms** | **6.79 MB** | **10/10** |
| `mib-rs 0.10.0` (permissive) | 499.86 ms | 506.75 ms | 15.23 MB | 10/10 |
| `snmp-mib 0.1.0` (OID/name only) | 12.30 ms | 16.07 ms | 6.79 MB | *0/10* (`RFC-1212` parse error) |

### 3.2 Full JSON IR Compilation to Disk (`trishul-smi-rust` vs Python `trishul-smi`)

| Mode | `trishul-smi-rust` (`0.1.0`) | Python `trishul-smi` (`0.6.1`) | Speedup | RSS Delta |
| --- | ---: | ---: | ---: | ---: |
| `texts=ON` (in-process) | **32.76 ms** (9.32 MB) | 379.42 ms (27.47 MB) | **11.6×** | **-66%** |
| `texts=OFF` (in-process) | **28.71 ms** (9.23 MB) | 385.29 ms (27.06 MB) | **13.4×** | **-66%** |

## 4. Synthetic 4 Corpora (5-Run Median, 1 vCPU / 512 MiB)

Matches the exact 4 synthetic SMIv2 corpora from Python `trishul-smi`'s `docs/benchmarks.md` (`Small`: 1 MIB / 25 `OT` + 2 `TC` + 1 `NT`; `Medium`: 10 MIBs / 250 `OT` + 20 `TC`; `Large`: 50 MIBs / 2,500 `OT` + 100 `TC`; `Heavy Single`: 1 MIB / 500 `OT` + 50 `TC`). Values are **in-process median ms (Peak RSS MB)**.

### 4.1 In-Memory Parse & Resolve (`trishul-smi-rust` vs `mib-rs` vs `snmp-mib`)

| Corpus | `trishul-smi-rust` (resolve-only) | `mib-rs 0.10.0` | `snmp-mib 0.1.0` | vs `mib-rs` | vs `snmp-mib` |
| --- | ---: | ---: | ---: | ---: | ---: |
| `small_1x25` | **0.61 ms** (7.1 MB) | 1.34 ms (7.1 MB) | 0.63 ms (7.1 MB) | **2.2×** | **1.03×** |
| `medium_10x250` | **1.51 ms** (7.1 MB) | 3.59 ms (7.1 MB) | 1.71 ms (7.1 MB) | **2.4×** | **1.13×** |
| `large_50x2500` | **9.81 ms** (7.7 MB) | 27.03 ms (13.7 MB) | 11.39 ms (7.1 MB) | **2.8×** (-44% RSS) | **1.16×** |
| `heavy_single_1x500` | **2.40 ms** (7.1 MB) | 5.67 ms (7.1 MB) | 2.93 ms (7.1 MB) | **2.4×** | **1.22×** |

### 4.2 Full JSON IR Compilation (`trishul-smi-rust` vs Python `trishul-smi 0.6.1`)

| Corpus | `trishul-smi-rust` (`texts=ON`) | Python `trishul-smi` (`texts=ON`) | Speedup (`ON`) | `trishul-smi-rust` (`texts=OFF`) | Python `trishul-smi` (`texts=OFF`) | Speedup (`OFF`) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `small_1x25` | **1.07 ms** (7.1 MB) | 60.26 ms (20.1 MB) | **56.3×** | **0.97 ms** (7.1 MB) | 55.45 ms (20.0 MB) | **57.2×** |
| `medium_10x250` | **3.57 ms** (7.1 MB) | 91.06 ms (20.1 MB) | **25.5×** | **3.16 ms** (7.1 MB) | 90.89 ms (20.2 MB) | **28.8×** |
| `large_50x2500` | **23.45 ms** (10.3 MB) | 331.99 ms (21.6 MB) | **14.2×** | **22.92 ms** (10.3 MB) | 331.28 ms (21.6 MB) | **14.5×** |
| `heavy_single_1x500` | **5.11 ms** (7.1 MB) | 111.62 ms (21.2 MB) | **21.8×** | **4.76 ms** (7.1 MB) | 115.01 ms (20.8 MB) | **24.2×** |

## 5. CLI Startup & End-to-End Compilation (1 vCPU / 512 MiB)

Full subprocess wall-clock median (ms) and Peak RSS (MB) for `tsmi` Rust (`0.1.0`) vs `tsmi` Python (`0.6.1`):

| Workload | `tsmi` Rust (`0.1.0`) | `tsmi` Python (`0.6.1`) | Speedup | RSS Delta |
| --- | ---: | ---: | ---: | ---: |
| `tsmi --help` | **3.44 ms** (6.79 MB) | 75.43 ms (9.75 MB) | **21.9×** | **-30%** |
| `tsmi --version` | **3.20 ms** (6.79 MB) | 21.90 ms (6.79 MB) | **6.8×** | 0% |
| Cold `small_1x25` | **4.65 ms** (7.08 MB) | 295.09 ms (33.93 MB) | **63.5×** | **-79%** |
| Cold `medium_10x250` | **6.72 ms** (7.08 MB) | 295.14 ms (33.94 MB) | **43.9×** | **-79%** |
| Warm Disk Cache `medium_10x250` | **6.54 ms** (7.08 MB) | 233.97 ms (29.24 MB) | **35.8×** | **-76%** |
| Cold `large_50x2500` | **29.91 ms** (10.60 MB) | 571.09 ms (35.10 MB) | **19.1×** | **-70%** |
| Warm Disk Cache `large_50x2500` | **29.80 ms** (11.03 MB) | 279.74 ms (33.29 MB) | **9.4×** | **-67%** |
| Cold `heavy_single_1x500` | **9.30 ms** (7.08 MB) | 317.31 ms (34.67 MB) | **34.1×** | **-80%** |
