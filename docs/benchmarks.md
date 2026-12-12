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

Subprocess wall-clock time (ms) and Peak RSS (MB) on 1 vCPU / 512 MiB comparing **`tsmi` (Rust `0.1.0`)** against **`libsmi 0.4.8`** (`smidump`, `smilint` — C) and **`Net-SNMP 5.9.3`** (`snmptranslate` — C).

### 2.1 Native CLI Startup (`--version` / `-V`, 5-Run Median)

| CLI Binary | Wall-Clock Median | Peak RSS |
| --- | ---: | ---: |
| **`tsmi` (Rust `0.1.0`)** | **3.43 ms** | **6.24 MB** |
| `smilint` (`libsmi 0.4.8`, C) | 3.54 ms | 6.24 MB |
| `smidump` (`libsmi 0.4.8`, C) | 3.72 ms | 6.24 MB |
| `snmptranslate` (`Net-SNMP 5.9.3`, C) | 4.45 ms | 6.24 MB |

### 2.2 Compilation / Structured IR Dump (`tsmi compile` vs `smidump` vs `snmptranslate`)

| Workload | `tsmi compile` (JSON IR to disk) | `smidump -f python` (structured IR, C) | `smidump -f identifiers` (flat dump, C) | `snmptranslate -Tp` (OID tree, C) |
| --- | ---: | ---: | ---: | ---: |
| `medium_10x250` (5-run med.) | 7.20 ms (6.3 MB) | 6.24 ms (6.3 MB) | 5.05 ms (6.3 MB) | 6.72 ms (6.3 MB) |
| `large_50x2500` (5-run med.) | **30.91 ms** (10.6 MB) | 42.57 ms (6.3 MB) | 11.58 ms (6.3 MB) | 10.95 ms (6.3 MB) |
| `heavy_single_1x500` (5-run med.) | **8.56 ms** (6.4 MB) | 9.12 ms (6.4 MB) | 6.02 ms (6.4 MB) | 7.29 ms (6.4 MB) |
| Real-World Core 10 (5-run med.) | 36.77 ms (9.8 MB) | 23.39 ms (6.3 MB) | 18.27 ms (6.3 MB) | 14.41 ms (6.3 MB) |
| **Nokia 35 TIMETRA MIBs** | **1,194.48 ms** (143.9 MB) | 4,259.91 ms (36.5 MB) | 1,799.84 ms (27.7 MB) | 763.82 ms (16.6 MB) |
| **Cisco 286 Enterprise MIBs** | **1,419.62 ms** (179.4 MB) | 44,131.72 ms (48.0 MB) | 2,613.92 ms (40.6 MB) | 308.67 ms (24.2 MB) |

### 2.3 Semantic Linting (`tsmi lint` vs `smilint` C)

| Workload | `tsmi lint` (Rust `0.1.0`, core) | `smilint -l 3` (`libsmi 0.4.8`, C) | Speedup (`tsmi lint`) |
| --- | ---: | ---: | ---: |
| `medium_10x250` (5-run med.) | 6.27 ms (6.3 MB) | 4.83 ms (6.3 MB) | 0.77× |
| `large_50x2500` (5-run med.) | 22.34 ms (8.6 MB) | 11.09 ms (6.3 MB) | 0.50× |
| `heavy_single_1x500` (5-run med.) | 8.01 ms (6.4 MB) | 6.82 ms (6.4 MB) | 0.85× |
| Real-World Core 10 (5-run med.) | 28.96 ms (9.1 MB) | 18.80 ms (6.3 MB) | 0.65× |
| **Nokia 35 TIMETRA MIBs** | **645.05 ms** (117.3 MB) | 1,775.42 ms (27.3 MB) | **2.75× faster** |
| **Cisco 286 Enterprise MIBs** | **1,117.33 ms** (140.2 MB) | 2,622.30 ms (40.3 MB) | **2.35× faster** |

- **Takeaway:** On large real-world enterprise batches (`nokia` 35 & `cisco` 286), pure-Rust `tsmi` outperforms C `libsmi` across the board — **3.6×–31.1× faster** than `smidump -f python`, **1.5×–1.8× faster** than `smidump -f identifiers`, and **2.4×–2.8× faster** than `smilint` — while emitting full JSON IR v1.1 bundles. Net-SNMP's C `snmptranslate` remains faster on raw OID-tree-only loading (no SMIv2 type/semantic validation or JSON IR output) and uses lower peak memory.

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
