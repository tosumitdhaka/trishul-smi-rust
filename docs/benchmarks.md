# Benchmarks & Performance Reference

Focused, constrained-resource, apples-to-apples benchmarks organized into **3 distinct 1-vs-1 comparison groups**, measuring **both performance (speed & Peak RSS) and quality/coverage**:

1. **Group 1 — Rust API:** `trishul-smi-rust` (`0.1.0`) vs [`mib-rs`](https://crates.io/crates/mib-rs) (`0.10.0`)
2. **Group 2 — Native CLI:** `tsmi` (Rust `0.1.0`) vs `libsmi 0.4.8` (`smidump` + `smilint`)
3. **Group 3 — Python & PyO3:** Native Rust (`0.1.0`) vs PyO3 `trishul-smi-rust` (`0.1.0`) vs Pure-Python `trishul-smi` (`0.6.1`)

## Constrained Resource Envelope & Fairness Contract

Every measurement executes under identical, reproducible resource limits with zero network access:

| Parameter | Value |
| --- | --- |
| **CPU Constraint** | `taskset -c 0` (pinned to **1 vCPU core**) + `RAYON_NUM_THREADS=1` |
| **Memory Constraint** | `prlimit --as=536870912` (**512 MiB** virtual address space cap) |
| **Peak RSS Metric** | Exact per-subprocess `ru_maxrss` via `wait4` (MiB, verified uncontaminated via C `wait4` probe) |
| **Process Isolation** | Fresh subprocess per run, isolated Python 3.11 venv, `PYTHONPATH` unset, **100% offline** |
| **Statistics** | 1 warmup + **5-run median** on CLI startup, Core 10, and 4 synthetic corpora; single cold batch per vendor directory on the 1,768-MIB LibreNMS corpus |
| **Host Hardware** | `Intel(R) Xeon(R) 6985P-C` (`x86_64`), Linux `6.12.105+`, `rustc 1.100.1` (`--release`), `Python 3.11.2` |
| **Real-World Corpus** | Shallow sparse checkout of [`librenms/librenms`](https://github.com/librenms/librenms) (**1,768 real-world MIBs** across 20 vendor directories) |

---

## Group 1: Rust API — `trishul-smi-rust` (`0.1.0`) vs `mib-rs` (`0.10.0`)

Pure in-memory parsing and OID resolution (no JSON disk writes) comparing `trishul-smi-rust` (`0.1.0`, `permissive=true`, `jobs=1`) against `mib-rs` (`0.10.0`, `DiagnosticConfig::silent()`, `ResolverStrictness::Permissive`, `parallelism(1)`).

### 1.1 Whole-Corpus Speed, Memory & Quality Summary (`1,768` MIBs)

| Metric | `trishul-smi-rust` (`0.1.0`) | `mib-rs` (`0.10.0`) | Delta |
| --- | ---: | ---: | ---: |
| **Modules Resolved** | **1,766 / 1,768 (99.9%)** | **1,768 / 1,768 (100.0%)** | -2 MIBs (`standard`, `dlink`) |
| **Total Wall-Clock Time** | **3.11 s** | 16.32 s | **5.25× faster** |
| **Max Peak RSS** | **124.6 MB** | 281.1 MB | **-55.7% RSS** |
| **Objects / Value Nodes** | 250,415 (99.93% OID-resolved) | 192,999 `OBJECT-TYPE`s (100.00% OID-resolved) | `trishul-smi` includes `OBJECT-IDENTIFIER` nodes in `objects` |
| **Types / Notifications** | 22,792 types · 16,164 notifs | 7,970 types · 16,184 notifs | Full SMIv2 + JSON IR v1.1 + 78 lint rules + `--fix` |

### 1.2 Per-Vendor Breakdown (`1,768` MIBs, 20 Vendor Dirs)

| Vendor | MIBs | `trishul-smi-rust` (`0.1.0`) | `mib-rs` (`0.10.0`) | Speedup |
| --- | ---: | ---: | ---: | ---: |
| `standard` | 252 | 251/252 · **211.7 ms** (64.2 MB) | 252/252 · 1169.6 ms (156.5 MB) | **5.53×** |
| `cisco` | 286 | 286/286 · **702.4 ms** (124.6 MB) | 286/286 · 1765.8 ms (276.4 MB) | **2.51×** |
| `comware` | 271 | 271/271 · **371.9 ms** (65.5 MB) | 271/271 · 1087.2 ms (144.9 MB) | **2.92×** |
| `huawei` | 243 | 243/243 · **615.9 ms** (123.4 MB) | 243/243 · 1921.9 ms (281.1 MB) | **3.12×** |
| `enterasys` | 119 | 119/119 · **115.1 ms** (26.9 MB) | 119/119 · 684.1 ms (61.5 MB) | **5.94×** |
| `hp` | 99 | 99/99 · **232.3 ms** (55.2 MB) | 99/99 · 1033.4 ms (128.1 MB) | **4.45×** |
| `ciena` | 85 | 85/85 · **123.7 ms** (31.7 MB) | 85/85 · 731.4 ms (73.0 MB) | **5.91×** |
| `dlink` | 82 | 81/82 · **60.7 ms** (17.5 MB) | 82/82 · 566.0 ms (34.6 MB) | **9.32×** |
| `dell` | 62 | 62/62 · **99.9 ms** (26.6 MB) | 62/62 · 666.6 ms (59.1 MB) | **6.67×** |
| `extreme` | 51 | 51/51 · **42.5 ms** (17.5 MB) | 51/51 · 562.3 ms (28.1 MB) | **13.23×** |
| `brocade` | 46 | 46/46 · **68.0 ms** (17.5 MB) | 46/46 · 583.3 ms (34.5 MB) | **8.58×** |
| `fortinet` | 39 | 39/39 · **38.9 ms** (17.5 MB) | 39/39 · 551.1 ms (32.3 MB) | **14.16×** |
| `arubaos-cx` | 35 | 35/35 · **30.6 ms** (17.5 MB) | 35/35 · 495.2 ms (21.4 MB) | **16.20×** |
| `nokia` | 35 | 35/35 · **336.5 ms** (96.8 MB) | 35/35 · 1562.2 ms (233.6 MB) | **4.64×** |
| `ericsson` | 30 | 30/30 · **21.6 ms** (17.5 MB) | 30/30 · 504.9 ms (17.5 MB) | **23.36×** |
| `juniper` | 13 | 13/13 · **6.4 ms** (17.5 MB) | 13/13 · 498.0 ms (17.5 MB) | **78.26×** |
| `arista` | 8 | 8/8 · **5.9 ms** (17.5 MB) | 8/8 · 456.6 ms (17.5 MB) | **77.83×** |
| `alcatel` | 4 | 4/4 · **1.6 ms** (17.5 MB) | 4/4 · 469.1 ms (17.5 MB) | **296.36×** |
| `ceraos` | 4 | 4/4 · **20.2 ms** (17.5 MB) | 4/4 · 530.6 ms (19.9 MB) | **26.24×** |
| `mimosa` | 4 | 4/4 · **3.5 ms** (17.5 MB) | 4/4 · 480.4 ms (17.5 MB) | **137.31×** |
| **TOTAL** | **1,768** | **1,766 (99.9%) · 3.11 s** (max 124.6 MB) | **1,768 (100%) · 16.32 s** (max 281.1 MB) | **5.25×** |

### 1.3 Core 10 Real-World & 4 Synthetic Corpora (5-Run Median, In-Process)

Synthetic corpora pass only the synthetic directory (no LibreNMS directory indexing overhead for either crate).

| Corpus | `trishul-smi-rust` (`0.1.0`) | `mib-rs` (`0.10.0`) | Speedup |
| --- | ---: | ---: | ---: |
| Real-World Core 10 (`IF-MIB`, `IP-MIB`, `BGP4-MIB`, …) | **8.01 ms** | 499.10 ms | **62.3×** |
| `small_1x25` (1 MIB / 25 obj) | **0.22 ms** | 1.09 ms | **4.95×** |
| `medium_10x250` (10 MIBs / 250 obj) | **1.25 ms** | 3.21 ms | **2.57×** |
| `large_50x2500` (50 MIBs / 2,500 obj) | **8.76 ms** | 21.59 ms | **2.46×** |
| `heavy_single_1x500` (1 MIB / 500 obj) | **1.87 ms** | 4.46 ms | **2.39×** |

---

## Group 2: Native CLI — `tsmi` Rust (`0.1.0`) vs `libsmi 0.4.8` (`smidump` + `smilint`)

Feature-wise subprocess benchmarks on **1 vCPU / 512 MiB** across the entire **1,768-MIB** LibreNMS corpus comparing `tsmi` (Rust `0.1.0`) against the industry-standard C SMI compiler/linter suite **`libsmi 0.4.8`**.

### 2.1 Whole-Corpus Feature Summary (`1,768` MIBs)

| Feature | `tsmi` Rust (`0.1.0`) | `libsmi 0.4.8` (C) | Speedup | Coverage / Quality |
| --- | ---: | ---: | ---: | --- |
| **CLI Startup** (`--version` / `-V`, 5-run med.) | **1.36 ms** (0.9 MB) | `smilint` 1.58 ms · `smidump` 1.69 ms | **1.16×–1.24×** | Sub-millisecond cold RSS |
| **Structured Compile** (`compile` JSON IR vs `smidump -f xml`) | **5.81 s** (max 179.2 MB) | `smidump -f xml` **71.23 s** (max 45.3 MB) | **12.3× faster** | **1,766 (99.9%)** vs **1,703 (96.3%)** (**+63 MIBs**) |
| **Compile vs Flat Dump** (`compile` JSON IR vs `smidump -f identifiers`) | **5.81 s** (max 179.2 MB) | `smidump -f identifiers` **8.86 s** (max 40.5 MB) | **1.53× faster** | **1,766 (99.9%)** vs **1,723 (97.5%)** (**+43 MIBs**) |
| **Semantic Linting** (`tsmi lint --profile core` vs `smilint -l 3`) | **4.08 s** (max 139.8 MB) | `smilint -l 3` **7.13 s** (max 40.3 MB) | **1.75× faster** | 78 rules, SARIF/JSON output, `--fix` auto-fixes |

> **Memory & Coverage Trade-Off:** C `libsmi` uses leaner ASTs (`40–45 MB` max RSS on giant 250+ MIB enterprise batches), whereas `tsmi` keeps the full resolved SMIv2 closure in memory (`140–179 MB` max RSS, comfortably inside the 512 MiB cap). On real-world vendor coverage, `libsmi` failed on `39/39` `fortinet`, `25/30` `ericsson` (XML), and `1/243` `huawei`, while `tsmi` compiled **1,766 / 1,768 (99.9%)** to JSON IR v1.1.

### 2.2 Per-Vendor Breakdown (`1,768` MIBs, Wall-Clock ms & Modules Compiled)

| Vendor | MIBs | `tsmi compile` | `smidump -f xml` | `smidump -f id` | `tsmi lint` | `smilint -l 3` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `standard` | 252 | 251/252 · **459.3** | 252/252 · 2768.6 | 249/252 · 805.2 | **284.1** | 592.1 |
| `cisco` | 286 | 286/286 · **1149.2** | 286/286 · 38571.2 | 286/286 · 2656.8 | **970.0** | 2386.0 |
| `comware` | 271 | 271/271 · **612.9** | 271/271 · 8641.6 | 271/271 · 403.3 | **438.9** | 306.5 |
| `huawei` | 243 | 243/243 · **1051.2** | 242/243 · 14775.6 | 241/243 · 2395.7 | **756.4** | 1015.9 |
| `enterasys` | 119 | 119/119 · **184.0** | 119/119 · 314.1 | 119/119 · 86.3 | **140.7** | 78.1 |
| `hp` | 99 | 99/99 · **397.7** | 99/99 · 1116.7 | 99/99 · 276.9 | **279.3** | 328.5 |
| `ciena` | 85 | 85/85 · **208.0** | 85/85 · 486.7 | 85/85 · 183.1 | **153.0** | 158.5 |
| `dlink` | 82 | 81/82 · **106.9** | 82/82 · 73.3 | 82/82 · 41.3 | **80.5** | 39.0 |
| `dell` | 62 | 62/62 · **183.7** | 62/62 · 208.0 | 62/62 · 116.2 | **142.4** | 125.8 |
| `extreme` | 51 | 51/51 · **81.0** | 51/51 · 129.9 | 51/51 · 35.9 | **57.9** | 39.0 |
| `brocade` | 46 | 46/46 · **93.0** | 46/46 · 156.8 | 46/46 · 61.2 | **64.9** | 65.1 |
| `fortinet` | 39 | 39/39 · **79.0** | 0/39 · 54.9 | 0/39 · 51.8 | **54.7** | 69.0 |
| `arubaos-cx` | 35 | 35/35 · **59.4** | 35/35 · 29.5 | 35/35 · 22.6 | **38.7** | 23.2 |
| `nokia` | 35 | 35/35 · **1023.7** | 35/35 · 3808.9 | 35/35 · 1645.7 | **538.4** | 1811.4 |
| `ericsson` | 30 | 30/30 · **40.0** | 5/30 · 21.5 | 29/30 · 20.0 | **27.0** | 20.6 |
| `juniper` | 13 | 13/13 · **12.2** | 13/13 · 9.8 | 13/13 · 6.6 | **8.9** | 6.3 |
| `arista` | 8 | 8/8 · **12.1** | 8/8 · 7.5 | 8/8 · 6.4 | **8.4** | 6.3 |
| `alcatel` | 4 | 4/4 · **4.4** | 4/4 · 3.3 | 4/4 · 3.1 | **3.5** | 2.9 |
| `ceraos` | 4 | 4/4 · **41.8** | 4/4 · 46.6 | 4/4 · 36.4 | **27.9** | 50.1 |
| `mimosa` | 4 | 4/4 · **7.7** | 4/4 · 5.4 | 4/4 · 4.7 | **5.4** | 4.5 |
| **TOTAL** | **1,768** | **1,766 · 5.81 s** | **1,703 · 71.23 s** | **1,723 · 8.86 s** | **4.08 s** | **7.13 s** |

---

## Group 3: Native Rust vs PyO3 `trishul-smi-rust` (`0.1.0`) vs Python `trishul-smi` (`0.6.1`)

Direct apples-to-apples JSON IR Schema 1.1 comparison across native Rust (`trishul-smi-rust 0.1.0`), the **PyO3 Python extension** (`crates/trishul-smi-py`, `import trishul_smi_rust`, GIL-released), and pure-Python `trishul-smi 0.6.1`.

### 3.1 Whole-Corpus & Core 10 API Comparison (`texts=ON`, 1 vCPU / 512 MiB)

| Workload | Native Rust (`0.1.0`) | PyO3 `trishul-smi-rust` (`0.1.0`) | Pure-Python `trishul-smi` (`0.6.1`) | PyO3 vs Pure-Python |
| --- | ---: | ---: | ---: | ---: |
| **1,768 LibreNMS MIBs (20 dirs)** | **5.97 s** (178.6 MB, **1,766/1,768**) | **6.03 s** (182.8 MB, **1,766/1,768**) | 43.61 s (263.0 MB, 1,747/1,768) | **7.23× faster, -30% RSS, +19 MIBs** |
| **Core 10 (`texts=ON`, 5-run)** | **17.23 ms** | **16.77 ms** | 198.74 ms | **11.9×** |
| **Core 10 (`texts=OFF`, 5-run)** | **15.53 ms** | **16.11 ms** | 194.76 ms | **12.1×** |

- **Quality & Coverage:** Both Native Rust and PyO3 `trishul-smi-rust` compile **1,766 / 1,768 (99.9%)** vs Pure-Python `0.6.1`'s **1,747 / 1,768 (98.8%)** — **+19 more real-world MIBs** (`+10 cisco`, `+4 dlink`, `+3 huawei`, `+1 standard`, `+1 alcatel`).
- **JSON IR Schema 1.1 Parity (Core 10):** **10/10 modules**, **10/10 schema match**, **1,097 / 1,097 objects**, and **1,097 / 1,097 resolved OIDs** (exact 100% parity).

### 3.2 Per-Vendor Breakdown (`1,768` MIBs, Full JSON IR Compile)

| Vendor | MIBs | Native Rust (`0.1.0`) | PyO3 `trishul-smi-rust` (`0.1.0`) | Pure-Python `trishul-smi` (`0.6.1`) | PyO3 Speedup |
| --- | ---: | ---: | ---: | ---: | ---: |
| `standard` | 252 | 251 · **439.9 ms** | 251 · **445.4 ms** | 250 · 4145.2 ms | **9.31×** |
| `cisco` | 286 | 286 · **1191.3 ms** | 286 · **1321.1 ms** | 276 · 8051.9 ms | **6.09×** |
| `comware` | 271 | 271 · **615.0 ms** | 271 · **611.3 ms** | 271 · 3237.0 ms | **5.30×** |
| `huawei` | 243 | 243 · **1111.7 ms** | 243 · **1000.2 ms** | 240 · 9258.8 ms | **9.26×** |
| `enterasys` | 119 | 119 · **189.3 ms** | 119 · **187.4 ms** | 119 · 1381.2 ms | **7.37×** |
| `hp` | 99 | 99 · **392.1 ms** | 99 · **435.5 ms** | 99 · 3047.3 ms | **7.00×** |
| `ciena` | 85 | 85 · **216.1 ms** | 85 · **235.8 ms** | 85 · 1643.3 ms | **6.97×** |
| `dlink` | 82 | 81 · **143.4 ms** | 81 · **113.1 ms** | 77 · 1728.4 ms | **15.28×** |
| `dell` | 62 | 62 · **178.0 ms** | 62 · **186.1 ms** | 62 · 1513.1 ms | **8.13×** |
| `extreme` | 51 | 51 · **79.6 ms** | 51 · **77.8 ms** | 51 · 611.0 ms | **7.85×** |
| `brocade` | 46 | 46 · **86.4 ms** | 46 · **91.9 ms** | 46 · 778.7 ms | **8.47×** |
| `fortinet` | 39 | 39 · **79.7 ms** | 39 · **81.7 ms** | 39 · 718.1 ms | **8.79×** |
| `arubaos-cx` | 35 | 35 · **55.4 ms** | 35 · **58.6 ms** | 35 · 468.7 ms | **8.00×** |
| `nokia` | 35 | 35 · **1077.0 ms** | 35 · **1068.6 ms** | 35 · 5789.7 ms | **5.42×** |
| `ericsson` | 30 | 30 · **39.7 ms** | 30 · **39.9 ms** | 30 · 364.8 ms | **9.14×** |
| `juniper` | 13 | 13 · **11.7 ms** | 13 · **12.3 ms** | 13 · 133.6 ms | **10.86×** |
| `arista` | 8 | 8 · **10.6 ms** | 8 · **10.7 ms** | 8 · 136.8 ms | **12.79×** |
| `alcatel` | 4 | 4 · **2.7 ms** | 4 · **2.6 ms** | 3 · 117.3 ms | **45.12×** |
| `ceraos` | 4 | 4 · **41.2 ms** | 4 · **41.9 ms** | 4 · 365.5 ms | **8.72×** |
| `mimosa` | 4 | 4 · **6.5 ms** | 4 · **6.8 ms** | 4 · 115.5 ms | **16.99×** |
| **TOTAL** | **1,768** | **1,766 · 5.97 s** (178.6 MB) | **1,766 · 6.03 s** (182.8 MB) | **1,747 · 43.61 s** (263.0 MB) | **7.23×** |

### 3.3 Synthetic API & Cold CLI Comparison (5-Run Median)

| Workload | Native Rust (`0.1.0`) | PyO3 `trishul-smi-rust` (`0.1.0`) | Pure-Python `trishul-smi` (`0.6.1`) | Speedup vs Pure-Python |
| --- | ---: | ---: | ---: | ---: |
| API `small_1x25` (`texts=ON`) | **0.39 ms** | **0.61 ms** | 31.24 ms | **51.2×** (PyO3) |
| API `medium_10x250` (`texts=ON`) | **2.70 ms** | **3.06 ms** | 56.81 ms | **18.6×** (PyO3) |
| API `large_50x2500` (`texts=ON`) | **22.71 ms** | **25.34 ms** | 282.24 ms | **11.1×** (PyO3) |
| API `heavy_single_1x500` (`texts=ON`) | **3.97 ms** | **4.50 ms** | 75.49 ms | **16.8×** (PyO3) |
| CLI `tsmi --version` | **1.76 ms** | — | 20.78 ms | **11.8×** (Rust CLI) |
| CLI `tsmi --help` | **1.65 ms** | — | 73.59 ms | **44.6×** (Rust CLI) |
| CLI Cold `small_1x25` | **2.47 ms** | — | 308.79 ms | **125.0×** (Rust CLI) |
| CLI Cold `medium_10x250` | **4.91 ms** | — | 345.84 ms | **70.4×** (Rust CLI) |
| CLI Cold `large_50x2500` | **28.32 ms** | — | 559.08 ms | **19.7×** (Rust CLI) |
| CLI Cold `heavy_single_1x500` | **6.19 ms** | — | 327.09 ms | **52.8×** (Rust CLI) |
