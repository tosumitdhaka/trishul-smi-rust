# Benchmarks & Performance Reference

Constrained-resource, apples-to-apples benchmarks organized into **3 distinct comparison groups**:

1. **Group 1 — Rust API vs Rust Alternatives:** `trishul-smi-rust` (`0.1.0`) vs [`mib-rs`](https://crates.io/crates/mib-rs) (`0.10.0`) vs [`snmp-mib`](https://crates.io/crates/snmp-mib) (`0.1.0`)
2. **Group 2 — Native CLI vs Industry's Fastest C SNMP/SMI Alternatives:** `tsmi` (Rust `0.1.0`) vs `libsmi 0.4.8` (`smidump`, `smilint`) vs `Net-SNMP 5.9.3` (`snmptranslate`)
3. **Group 3 — CLI & API vs Python `trishul-smi` (`0.6.1`) + PyO3 (`trishul-smi-rs` `0.1.0`)**

## Constrained Resource Envelope & Fairness Contract

Every measurement executes under identical, reproducible resource limits with zero network access:

| Parameter | Value |
| --- | --- |
| **CPU Constraint** | `taskset -c 0` (pinned to **1 vCPU core**) + `RAYON_NUM_THREADS=1` |
| **Memory Constraint** | `prlimit --as=536870912` (**512 MiB** virtual address space cap) |
| **Peak RSS Metric** | Exact per-subprocess `ru_maxrss` via `os.wait4` (MiB) |
| **Process Isolation** | Fresh subprocess per run, isolated Python venv, `PYTHONPATH` unset, **100% offline** |
| **Statistics** | 1 warmup + **5-run median** on CLI, Core 10, and 4 synthetic corpora; single cold batch per vendor directory on the 1,768-MIB LibreNMS corpus |
| **Host Hardware** | `Intel(R) Xeon(R) 6985P-C` (`x86_64`), Linux `6.12.105+`, `rustc 1.100.1` (`--release`), `Python 3.11.2` |
| **Real-World Corpus** | Shallow sparse checkout of [`librenms/librenms`](https://github.com/librenms/librenms) at commit `511b1b6` (**1,768 real-world MIBs** across 20 directories) |

---

## Group 1: Rust API vs Rust Alternatives

Pure in-memory parsing and resolution (no JSON disk writes) comparing `trishul-smi-rust` (`0.1.0`), `mib-rs` (`0.10.0`, `DiagnosticConfig::silent()` + `ResolverStrictness::Permissive`, `parallelism(1)`), and `snmp-mib` (`0.1.0`, minimalist `pest` OID↔name loader). Note that `mib-rs` (`source::dir`) indexes all files in search directories up front, while `trishul-smi-rust` (`FileReader`) resolves requested modules directly by filename.

### 1.1 Real-World 1,768-MIB Enterprise Corpus (`librenms@511b1b6`, 20 Vendor Dirs)

| Vendor Corpus | MIBs | `trishul-smi-rust` (`0.1.0`, Permissive) | `mib-rs` (`0.10.0`, Permissive) | `snmp-mib` (`0.1.0`) |
| --- | ---: | ---: | ---: | ---: |
| `standard` | 252 | 251 · **408.7 ms** (94.6 MB) | 252 · 1,070.7 ms (156.6 MB) | 0 |
| `cisco` | 286 | 286 · **1,247.1 ms** (178.8 MB) | 286 · 1,518.7 ms (276.6 MB) | 0 |
| `comware` | 271 | 271 · **621.3 ms** (93.1 MB) | 271 · 1,201.5 ms (145.0 MB) | 0 |
| `huawei` | 243 | 243 · **1,103.3 ms** (178.4 MB) | 243 · 1,928.9 ms (281.5 MB) | 0 |
| `enterasys` | 119 | 119 · **191.1 ms** (38.4 MB) | 119 · 685.7 ms (61.6 MB) | 0 |
| `hp` | 99 | 99 · **378.8 ms** (81.4 MB) | 99 · 921.7 ms (128.3 MB) | 0 |
| `ciena` | 85 | 85 · **202.2 ms** (44.7 MB) | 85 · 725.0 ms (73.2 MB) | 0 |
| `dlink` | 82 | 81 · **95.5 ms** (22.0 MB) | 82 · 577.1 ms (34.9 MB) | 0 |
| `dell` | 62 | 62 · **179.2 ms** (38.8 MB) | 62 · 745.4 ms (59.4 MB) | 0 |
| `extreme` | 51 | 51 · **67.8 ms** (17.8 MB) | 51 · 533.6 ms (28.4 MB) | 0 |
| `brocade` | 46 | 46 · **86.6 ms** (22.8 MB) | 46 · 569.2 ms (34.7 MB) | 0 |
| `fortinet` | 39 | 39 · **67.8 ms** (20.4 MB) | 39 · 542.8 ms (32.5 MB) | 39 |
| `arubaos-cx` | 35 | 35 · **52.1 ms** (14.2 MB) | 35 · 522.5 ms (21.7 MB) | 0 |
| `nokia` | 35 | 35 · **1,097.3 ms** (143.7 MB) | 35 · 1,868.3 ms (234.4 MB) | 0 |
| `ericsson` | 30 | 30 · **34.9 ms** (10.2 MB) | 30 · 498.3 ms (16.4 MB) | 0 |
| `juniper` | 13 | 13 · **9.6 ms** (7.0 MB) | 13 · 490.7 ms (10.2 MB) | 13 |
| `arista` | 8 | 8 · **9.3 ms** (6.9 MB) | 8 · 465.1 ms (10.2 MB) | 8 |
| `alcatel` | 4 | 4 · **2.1 ms** (6.9 MB) | 4 · 444.2 ms (10.2 MB) | 0 |
| `ceraos` | 4 | 4 · **39.9 ms** (11.8 MB) | 4 · 509.0 ms (20.2 MB) | 0 |
| `mimosa` | 4 | 4 · **5.4 ms** (7.0 MB) | 4 · 463.7 ms (10.1 MB) | 4 |
| **TOTAL** | **1,768** | **1,766 (99.9%) · 5.90 s** (max 178.8 MB) | **1,768 (100%) · 16.28 s** (max 281.5 MB) | **64 (3.6%)** |

- **vs. `mib-rs 0.10.0`:** **2.76× faster overall** (**5.90 s** vs **16.28 s**) with **36% lower Peak RSS** (178.8 MB vs 281.5 MB), and **1.22×–1.93× faster** on the largest individual vendor directories (`cisco`, `huawei`, `comware`, `nokia`).
- **vs. `snmp-mib 0.1.0`:** Loaded 4 of 20 vendor directories (`64/1,768`); failed on 16 directories due to `MACRO` / SMIv1/v2 grammar gaps (`RFC-1212`, `SNMPv2-CONF`).

### 1.2 Core 10 Real-World MIBs & 4 Synthetic Corpora (5-Run Median, In-Process)

| Corpus | `trishul-smi-rust` (resolve-only) | `mib-rs 0.10.0` | `snmp-mib 0.1.0` | vs `mib-rs` | vs `snmp-mib` |
| --- | ---: | ---: | ---: | ---: | ---: |
| Real-World Core 10 (`IF-MIB`, `IP-MIB`, `BGP4-MIB`, …) | **14.89 ms** (6.8 MB) | 499.86 ms (15.2 MB) | *Parse error* (`RFC-1212`) | **33.6×** (-55% RSS) | — |
| `small_1x25` (1 MIB / 25 obj) | **0.61 ms** (7.1 MB) | 1.34 ms (7.1 MB) | 0.63 ms (7.1 MB) | **2.2×** | **1.03×** |
| `medium_10x250` (10 MIBs / 250 obj) | **1.51 ms** (7.1 MB) | 3.59 ms (7.1 MB) | 1.71 ms (7.1 MB) | **2.4×** | **1.13×** |
| `large_50x2500` (50 MIBs / 2,500 obj) | **9.81 ms** (7.7 MB) | 27.03 ms (13.7 MB) | 11.39 ms (7.1 MB) | **2.8×** (-44% RSS) | **1.16×** |
| `heavy_single_1x500` (1 MIB / 500 obj) | **2.40 ms** (7.1 MB) | 5.67 ms (7.1 MB) | 2.93 ms (7.1 MB) | **2.4×** | **1.22×** |

---

## Group 2: Native CLI vs Industry's Fastest C SNMP/SMI Alternatives

Feature-wise, apples-to-apples subprocess benchmarks on **1 vCPU / 512 MiB** comparing **`tsmi` (Rust `0.1.0`)** against **`libsmi 0.4.8`** (`smidump`, `smilint` — C) and **`Net-SNMP 5.9.3`** (`snmptranslate` — C) across the **entire 1,768-MIB real-world LibreNMS corpus** (`librenms@511b1b6`, 20 vendor directories).

### 2.1 Whole-Corpus Feature Summary (`1,768` Real-World MIBs, 20 Vendor Dirs)

| Feature | `tsmi` Rust (`0.1.0`) | C Industry Standard | Speedup (`tsmi`) | Notes |
| --- | ---: | ---: | ---: | --- |
| **CLI Startup** (`--version` / `-V`, 5-run med.) | **3.43 ms** (6.2 MB) | `smilint` 3.54 ms · `smidump` 3.72 ms · `snmptranslate` 4.45 ms | **1.03×–1.30×** | Identical 6.2 MB RSS |
| **Structured Compile** (`compile` JSON IR vs `smidump -f xml`) | **6.56 s** (max 179.2 MB) | `smidump -f xml` **78.90 s** (max 48.1 MB) | **12.0× faster** | Full structured IR across all 1,768 MIBs |
| **Compile vs Flat Dump** (`compile` JSON IR vs `smidump -f identifiers`) | **6.56 s** (max 179.2 MB) | `smidump -f identifiers` **10.63 s** (max 40.5 MB) | **1.62× faster** | `tsmi` writes full JSON IR files to disk |
| **Semantic Linting** (`tsmi lint` vs `smilint -l 3`) | **4.67 s** (max 140.2 MB) | `smilint -l 3` **7.23 s** (max 40.3 MB) | **1.55× faster** | Direct CLI linter-to-linter comparison |
| **Parse / Structural Check** (`tsmi check` vs `snmptranslate -Tp`) | **0.91 s** (max 18.1 MB) | `snmptranslate -Tp` **2.00 s** (max 25.5 MB) | **2.20× faster** (-29% RSS) | `tsmi check` validates syntax/AST per file; `snmptranslate` builds OID tree |

> **Memory Trade-Off:** C `libsmi` (`40–48 MB` max RSS) and `Net-SNMP` (`25.5 MB` max RSS) retain smaller in-memory ASTs on giant 250+ MIB enterprise bundles (`cisco`, `huawei`), whereas `tsmi` keeps the full resolved SMIv2 closure in memory for fast multi-pass OID resolution, linting, and JSON IR emission (`140–179 MB` max RSS, comfortably inside the 512 MiB cap). For single-pass syntax validation (`tsmi check`), Rust uses **18.1 MB** max RSS — 29% less than `snmptranslate`.

### 2.2 Per-Vendor Breakdown (`1,768` MIBs, Wall-Clock ms)

| Vendor | MIBs | `tsmi compile` | `smidump -f xml` | `smidump -f id` | `tsmi lint` | `smilint -l 3` | `tsmi check` | `snmptranslate -Tp` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `standard` | 252 | 522.1 | 4463.1 | 1153.7 | 388.5 | 664.5 | 94.1 | 147.5 |
| `alcatel` | 4 | 7.7 | 5.9 | 5.0 | 6.3 | 4.9 | 3.9 | 9.5 |
| `arista` | 8 | 16.5 | 9.9 | 8.4 | 12.2 | 8.2 | 4.3 | 10.9 |
| `arubaos-cx` | 35 | 72.1 | 32.1 | 24.9 | 49.8 | 25.2 | 8.5 | 19.8 |
| `brocade` | 46 | 102.7 | 204.0 | 67.8 | 91.8 | 70.8 | 19.8 | 32.5 |
| `ceraos` | 4 | 52.3 | 50.2 | 38.9 | 37.7 | 53.1 | 12.8 | 18.1 |
| `ciena` | 85 | 302.8 | 740.9 | 218.8 | 193.4 | 171.0 | 39.2 | 58.4 |
| `cisco` | 286 | 1392.7 | 44903.1 | 2603.1 | 905.6 | 2433.8 | 155.3 | 306.7 |
| `comware` | 271 | 670.7 | 8888.0 | 412.0 | 513.9 | 310.1 | 63.0 | 103.0 |
| `dell` | 62 | 191.2 | 237.4 | 115.7 | 151.4 | 121.3 | 37.3 | 48.5 |
| `dlink` | 82 | 113.6 | 74.8 | 41.7 | 90.5 | 40.1 | 15.3 | 28.5 |
| `enterasys` | 119 | 202.4 | 411.1 | 95.9 | 163.9 | 79.8 | 32.0 | 39.9 |
| `ericsson` | 30 | 47.3 | 24.8 | 22.8 | 35.0 | 23.0 | 11.2 | 17.6 |
| `extreme` | 51 | 85.9 | 127.9 | 36.2 | 65.4 | 39.5 | 12.7 | 22.5 |
| `fortinet` | 39 | 85.4 | 54.6 | 52.5 | 64.2 | 69.2 | 19.0 | 31.4 |
| `hp` | 99 | 488.9 | 1625.5 | 299.1 | 358.1 | 336.9 | 67.5 | 77.2 |
| `huawei` | 243 | 1162.5 | 13981.7 | 3620.0 | 858.2 | 1054.5 | 153.8 | 234.7 |
| `juniper` | 13 | 17.8 | 12.4 | 9.1 | 13.5 | 8.6 | 6.2 | 11.1 |
| `mimosa` | 4 | 10.2 | 7.7 | 6.8 | 8.9 | 6.6 | 4.3 | 9.7 |
| `nokia` | 35 | 1018.6 | 3043.6 | 1793.8 | 659.2 | 1710.4 | 146.5 | 768.1 |
| **TOTAL** | **1768** | **6.56 s** | **78.90 s** | **10.63 s** | **4.67 s** | **7.23 s** | **0.91 s** | **2.00 s** |

---

## Group 3: CLI & API vs Python `trishul-smi` (`0.6.1`) + PyO3 (`trishul-smi-rs` `0.1.0`)

Direct apples-to-apples JSON IR Schema 1.1 comparison across native Rust (`trishul-smi-rust 0.1.0`), the new **PyO3 Python extension** (`crates/trishul-smi-py`, `import trishul_smi_rs`, GIL-released), and pure-Python `trishul-smi 0.6.1`.

### 3.1 API Comparison — Real-World 1,768-MIB Corpus & Core 10 (`texts=ON`, 1 vCPU / 512 MiB)

| Workload | Native Rust (`0.1.0`) | PyO3 `trishul_smi_rs` (`0.1.0`) | Pure-Python `trishul-smi` (`0.6.1`) | PyO3 vs Pure-Python | Rust vs Pure-Python |
| --- | ---: | ---: | ---: | ---: | ---: |
| **1,768 LibreNMS MIBs (20 dirs)** | **5.90 s** (178.8 MB, 1,766/1,768) | **6.23 s** (183.8 MB, 1,766/1,768) | 42.63 s (262.4 MB, 1,747/1,768) | **6.84×** (-30% RSS) | **7.23×** (-32% RSS) |
| **Core 10 (`texts=ON`, 5-run)** | **32.76 ms** (9.3 MB) | **31.55 ms** (14.1 MB) | 379.42 ms (27.5 MB) | **12.0×** (-49% RSS) | **11.6×** (-66% RSS) |
| **Core 10 (`texts=OFF`, 5-run)** | **28.71 ms** (9.2 MB) | **27.68 ms** (13.9 MB) | 385.29 ms (27.1 MB) | **13.9×** (-49% RSS) | **13.4×** (-66% RSS) |

### 3.2 API Comparison — 4 Synthetic Corpora (5-Run Median, `texts=ON`)

| Corpus | Native Rust (`0.1.0`) | PyO3 `trishul_smi_rs` (`0.1.0`) | Pure-Python `trishul-smi` (`0.6.1`) | PyO3 vs Pure-Python | Rust vs Pure-Python |
| --- | ---: | ---: | ---: | ---: | ---: |
| `small_1x25` | **1.07 ms** (7.1 MB) | **1.08 ms** (7.1 MB) | 60.26 ms (20.1 MB) | **55.8×** (-65% RSS) | **56.3×** (-65% RSS) |
| `medium_10x250` | **3.57 ms** (7.1 MB) | **3.80 ms** (7.5 MB) | 91.06 ms (20.1 MB) | **24.0×** (-63% RSS) | **25.5×** (-65% RSS) |
| `large_50x2500` | **23.45 ms** (10.3 MB) | **22.49 ms** (14.9 MB) | 331.99 ms (21.6 MB) | **14.8×** (-31% RSS) | **14.2×** (-52% RSS) |
| `heavy_single_1x500` | **5.11 ms** (7.1 MB) | **4.78 ms** (8.6 MB) | 111.62 ms (21.2 MB) | **23.4×** (-59% RSS) | **21.8×** (-67% RSS) |

### 3.3 CLI Comparison (`tsmi` Rust `0.1.0` vs `tsmi` Python `0.6.1`, 5-Run Median)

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
