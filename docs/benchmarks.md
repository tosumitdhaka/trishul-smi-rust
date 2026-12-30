# Benchmarks & Performance Reference (`v0.1.1`)

For paired release-to-release comparisons on a standard GitHub-hosted Linux runner, see [the benchmark CI guide](ci-benchmarks.md). The numbers below are the historical v0.1.1 external comparisons.

Focused, constrained-resource, apples-to-apples benchmarks organized into **3 distinct 1-vs-1 comparison groups**, measuring **both performance (speed & Peak RSS) and quality/coverage**:

1. **Group 1 — Rust API:** `trishul-smi-rust` (`0.1.1`) vs [`mib-rs`](https://crates.io/crates/mib-rs) (`0.10.0`)
2. **Group 2 — Native CLI:** `tsmi` (Rust `0.1.1`) vs `libsmi 0.4.8` (`smidump` + `smilint`)
3. **Group 3 — Python & PyO3:** Native Rust (`0.1.1`) vs PyO3 `trishul-smi-rust` (`0.1.1`) vs Pure-Python `trishul-smi` (`0.6.1`)

## Constrained Resource Envelope & Fairness Contract

Every measurement executes under identical, reproducible resource limits with zero network access:

| Parameter | Value |
| --- | --- |
| **CPU Constraint** | `taskset -c 0` (pinned to **1 vCPU core**) + `RAYON_NUM_THREADS=1` |
| **Memory Constraint** | `prlimit --as=536870912` (**512 MiB** virtual address space cap) |
| **Peak RSS Metric** | Exact per-subprocess `ru_maxrss` via isolated C `wait4` probe (MiB, zero parent-RSS inheritance) |
| **Process Isolation** | Fresh subprocess per run, isolated Python 3.11 venv, `PYTHONPATH` unset, **100% offline** |
| **Statistics** | 1 warmup + **5-run median** on CLI startup, Core 10, and 4 synthetic corpora; single cold batch per vendor directory on the 1,768-MIB LibreNMS corpus |
| **Host Hardware** | `Intel(R) Xeon(R) 6985P-C` (`x86_64`), Linux `6.12.105+`, `rustc 1.100.1` (`--release`), `Python 3.11.2` |
| **Real-World Corpus** | Shallow sparse checkout of [`librenms/librenms`](https://github.com/librenms/librenms) (**1,768 real-world MIBs** across 20 vendor directories) |

---

## Group 1: Rust API — `trishul-smi-rust` (`0.1.1`) vs `mib-rs` (`0.10.0`)

Pure in-memory parsing and OID resolution (no JSON disk writes) comparing `trishul-smi-rust` (`0.1.1`, `permissive=true`, `jobs=1`) against `mib-rs` (`0.10.0`, `DiagnosticConfig::silent()`, `ResolverStrictness::Permissive`, `parallelism(1)`).

### 1.1 Whole-Corpus Speed, Memory & Quality Summary (`1,768` MIBs)

| Metric | `trishul-smi-rust` (`0.1.1`) | `mib-rs` (`0.10.0`) | Delta |
| --- | ---: | ---: | ---: |
| **Modules Resolved** | **1,768 / 1,768 (100.0%)** | **1,768 / 1,768 (100.0%)** | Parity |
| **OID Resolution** | **250,510 / 250,510 (100.00%)** | **192,999 / 192,999 (100.00%)** | Parity (`trishul-smi` also stores `OBJECT-IDENTIFIER`/group/compliance nodes in `objects`) |
| **Total Wall-Clock Time** | **1.94 s** | 15.97 s | **8.25× faster** |
| **Max Peak RSS** | **104.9 MB** | 281.1 MB | **-62.7% RSS** |

### 1.2 Per-Vendor Breakdown (`1,768` MIBs, 20 Vendor Dirs)

| Vendor | MIBs | `trishul-smi-rust` (`0.1.1`) | `mib-rs` (`0.10.0`) | Speedup |
| --- | ---: | ---: | ---: | ---: |
| `standard` | 252 | 252/252 · **185.9 ms** (55.5 MB) | 252/252 · 1184.0 ms (156.4 MB) | **6.37×** |
| `cisco` | 286 | 286/286 · **356.1 ms** (104.9 MB) | 286/286 · 1648.7 ms (276.3 MB) | **4.63×** |
| `comware` | 271 | 271/271 · **166.6 ms** (57.7 MB) | 271/271 · 1066.1 ms (144.9 MB) | **6.40×** |
| `huawei` | 243 | 243/243 · **361.6 ms** (104.9 MB) | 243/243 · 1775.0 ms (281.1 MB) | **4.91×** |
| `enterasys` | 119 | 119/119 · **74.2 ms** (23.1 MB) | 119/119 · 671.3 ms (61.4 MB) | **9.05×** |
| `hp` | 99 | 99/99 · **144.3 ms** (48.2 MB) | 99/99 · 998.1 ms (128.2 MB) | **6.92×** |
| `ciena` | 85 | 85/85 · **81.0 ms** (26.7 MB) | 85/85 · 746.4 ms (73.2 MB) | **9.22×** |
| `dlink` | 82 | 82/82 · **37.6 ms** (13.4 MB) | 82/82 · 584.9 ms (34.7 MB) | **15.54×** |
| `dell` | 62 | 62/62 · **75.8 ms** (23.2 MB) | 62/62 · 662.7 ms (59.2 MB) | **8.74×** |
| `extreme` | 51 | 51/51 · **28.6 ms** (11.2 MB) | 51/51 · 539.2 ms (28.2 MB) | **18.84×** |
| `brocade` | 46 | 46/46 · **34.0 ms** (13.8 MB) | 46/46 · 565.4 ms (34.5 MB) | **16.64×** |
| `fortinet` | 39 | 39/39 · **30.6 ms** (12.5 MB) | 39/39 · 563.2 ms (32.4 MB) | **18.43×** |
| `arubaos-cx` | 35 | 35/35 · **23.0 ms** (9.0 MB) | 35/35 · 523.8 ms (21.5 MB) | **22.80×** |
| `nokia` | 35 | 35/35 · **289.0 ms** (83.8 MB) | 35/35 · 1534.3 ms (233.6 MB) | **5.31×** |
| `ericsson` | 30 | 30/30 · **16.7 ms** (6.5 MB) | 30/30 · 493.7 ms (16.2 MB) | **29.52×** |
| `juniper` | 13 | 13/13 · **5.1 ms** (3.1 MB) | 13/13 · 501.2 ms (10.3 MB) | **97.68×** |
| `arista` | 8 | 8/8 · **5.1 ms** (3.0 MB) | 8/8 · 462.3 ms (10.2 MB) | **91.26×** |
| `alcatel` | 4 | 4/4 · **1.4 ms** (1.8 MB) | 4/4 · 453.3 ms (10.2 MB) | **334.02×** |
| `ceraos` | 4 | 4/4 · **15.6 ms** (7.2 MB) | 4/4 · 504.7 ms (19.8 MB) | **32.25×** |
| `mimosa` | 4 | 4/4 · **3.1 ms** (2.2 MB) | 4/4 · 491.5 ms (10.2 MB) | **159.16×** |
| **TOTAL** | **1,768** | **1,768 (100.0%) · 1.94 s** (max 104.9 MB) | **1,768 (100.0%) · 15.97 s** (max 281.1 MB) | **8.25×** |

### 1.3 Core 10 Real-World & 4 Synthetic Corpora (5-Run Median, In-Process)

Synthetic corpora pass only the synthetic directory (no LibreNMS directory indexing overhead for either crate).

| Corpus | `trishul-smi-rust` (`0.1.1`) | `mib-rs` (`0.10.0`) | Speedup |
| --- | ---: | ---: | ---: |
| Real-World Core 10 (`IF-MIB`, `IP-MIB`, `BGP4-MIB`, …) | **7.91 ms** (4.0 MB) | 495.46 ms (10.2 MB) | **62.6×** |
| `small_1x25` (1 MIB / 25 obj) | **0.23 ms** (1.6 MB) | 1.05 ms (2.3 MB) | **4.57×** |
| `medium_10x250` (10 MIBs / 250 obj) | **1.08 ms** (2.1 MB) | 3.11 ms (3.4 MB) | **2.88×** |
| `large_50x2500` (50 MIBs / 2,500 obj) | **8.82 ms** (6.6 MB) | 26.00 ms (13.3 MB) | **2.95×** |
| `heavy_single_1x500` (1 MIB / 500 obj) | **1.80 ms** (2.7 MB) | 4.80 ms (4.4 MB) | **2.67×** |

---

## Group 2: Native CLI — `tsmi` Rust (`0.1.1`) vs `libsmi 0.4.8` (`smidump` + `smilint`)

Feature-wise subprocess benchmarks on **1 vCPU / 512 MiB** across the entire **1,768-MIB** LibreNMS corpus comparing `tsmi` (Rust `0.1.1`) against the industry-standard C SMI compiler/linter suite **`libsmi 0.4.8`**.

### 2.1 Whole-Corpus Feature Summary (`1,768` MIBs)

| Feature | `tsmi` Rust (`0.1.1`) | `libsmi 0.4.8` (C) | Speedup | Coverage / Quality |
| --- | ---: | ---: | ---: | --- |
| **CLI Startup** (`--version` / `-V`, 5-run med.) | **2.24 ms** (0.8 MB) | `smilint` 2.46 ms · `smidump` 2.62 ms | **1.10×–1.17×** | Sub-megabyte cold RSS |
| **Structured Compile** (`compile` JSON IR vs `smidump -f xml`) | **4.16 s** (max 105.6 MB) | `smidump -f xml` **89.06 s** (max 48.0 MB) | **21.4× faster** | **1,768 (100.0%)** vs **1,703 (96.3%)** (**+65 MIBs**) |
| **Compile vs Flat Dump** (`compile` JSON IR vs `smidump -f identifiers`) | **4.16 s** (max 105.6 MB) | `smidump -f identifiers` **11.07 s** (max 40.5 MB) | **2.66× faster** | **1,768 (100.0%)** vs **1,723 (97.5%)** (**+45 MIBs**) |
| **Semantic Linting** (`tsmi lint --profile core` vs `smilint -l 3`) | **2.76 s** (max 106.3 MB) | `smilint -l 3` **7.57 s** (max 40.3 MB) | **2.74× faster** | 12 rules, SARIF 2.1.0, `--fix` auto-fixes |

> **Memory & Coverage Trade-Off:** C `libsmi` holds smaller ASTs (`40–48 MB` max RSS on giant 250+ MIB enterprise batches), whereas `tsmi 0.1.1` peaks at **105.6 MB** (down **41%** from `v0.1.0`'s 179.2 MB; **97.3 MB** with `--no-texts`). On real-world vendor coverage, `libsmi` segfaults (`SIGSEGV`) on `fortinet/MERU-WLAN-MIB` (wiping out 39/39 `fortinet` MIBs in batch) and `ericsson/XF-RADIOLINK-PTP-MODEM-MIB` (XML), and drops 2 `huawei` modules, while `tsmi` compiles **1,768 / 1,768 (100.0%)** cleanly.

### 2.2 Per-Vendor Breakdown (`1,768` MIBs, Wall-Clock ms & Modules Compiled)

| Vendor | MIBs | `tsmi compile` | `smidump -f xml` | `smidump -f id` | `tsmi lint` | `smilint -l 3` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `standard` | 252 | 252/252 · **357.2** | 252/252 · 4423.1 | 249/252 · 1160.1 | **279.9** | 622.5 |
| `cisco` | 286 | 286/286 · **838.0** | 286/286 · 45773.7 | 286/286 · 2729.0 | **485.4** | 2723.6 |
| `comware` | 271 | 271/271 · **317.3** | 271/271 · 10380.8 | 271/271 · 459.8 | **264.0** | 321.5 |
| `huawei` | 243 | 243/243 · **818.0** | 242/243 · 20028.8 | 241/243 · 3815.5 | **523.5** | 1046.4 |
| `enterasys` | 119 | 119/119 · **128.2** | 119/119 · 422.1 | 119/119 · 103.0 | **97.3** | 79.7 |
| `hp` | 99 | 99/99 · **289.7** | 99/99 · 2013.9 | 99/99 · 314.7 | **230.2** | 335.0 |
| `ciena` | 85 | 85/85 · **138.1** | 85/85 · 633.4 | 85/85 · 198.7 | **96.6** | 155.3 |
| `dlink` | 82 | 82/82 · **66.4** | 82/82 · 74.3 | 82/82 · 40.3 | **46.2** | 37.7 |
| `dell` | 62 | 62/62 · **124.7** | 62/62 · 221.2 | 62/62 · 114.2 | **95.5** | 123.1 |
| `extreme` | 51 | 51/51 · **53.0** | 51/51 · 126.5 | 51/51 · 34.0 | **35.1** | 37.5 |
| `brocade` | 46 | 46/46 · **61.3** | 46/46 · 170.4 | 46/46 · 60.8 | **45.2** | 64.4 |
| `fortinet` | 39 | 39/39 · **60.1** | 0/39 · 53.1 | 0/39 · 50.5 | **40.5** | 67.2 |
| `arubaos-cx` | 35 | 35/35 · **38.7** | 35/35 · 29.1 | 35/35 · 21.7 | **26.3** | 23.1 |
| `nokia` | 35 | 35/35 · **762.0** | 35/35 · 4606.7 | 35/35 · 1885.7 | **416.2** | 1825.3 |
| `ericsson` | 30 | 30/30 · **34.7** | 5/30 · 23.9 | 29/30 · 22.2 | **24.5** | 22.7 |
| `juniper` | 13 | 13/13 · **12.0** | 13/13 · 11.4 | 13/13 · 7.9 | **9.4** | 7.6 |
| `arista` | 8 | 8/8 · **11.4** | 8/8 · 8.9 | 8/8 · 7.4 | **8.5** | 7.4 |
| `alcatel` | 4 | 4/4 · **4.8** | 4/4 · 4.5 | 4/4 · 4.0 | **4.2** | 3.9 |
| `ceraos` | 4 | 4/4 · **40.1** | 4/4 · 49.8 | 4/4 · 38.9 | **27.1** | 55.8 |
| `mimosa` | 4 | 4/4 · **8.4** | 4/4 · 6.7 | 4/4 · 5.9 | **6.4** | 5.6 |
| **TOTAL** | **1,768** | **1,768 · 4.16 s** | **1,703 · 89.06 s** | **1,723 · 11.07 s** | **2.76 s** | **7.57 s** |

---

## Group 3: Native Rust vs PyO3 `trishul-smi-rust` (`0.1.1`) vs Python `trishul-smi` (`0.6.1`)

Direct apples-to-apples JSON IR Schema 1.1 comparison across native Rust (`trishul-smi-rust 0.1.1`), the **PyO3 Python extension** (`crates/trishul-smi-py`, `import trishul_smi_rust`, GIL-released), and pure-Python `trishul-smi 0.6.1`.

### 3.1 Whole-Corpus & Core 10 API Comparison (`texts=ON`, 1 vCPU / 512 MiB)

| Workload | Native Rust (`0.1.1`) | PyO3 `trishul-smi-rust` (`0.1.1`) | Pure-Python `trishul-smi` (`0.6.1`) | PyO3 vs Pure-Python |
| --- | ---: | ---: | ---: | ---: |
| **1,768 LibreNMS MIBs (20 dirs)** | **4.11 s** (105.0 MB, **1,768/1,768**) | **4.03 s** (109.1 MB, **1,768/1,768**) | 42.44 s (258.8 MB, 1,747/1,768) | **10.5× faster, -58% RSS, +21 MIBs** |
| **Core 10 (`texts=ON`, 5-run)** | **14.20 ms** | **14.41 ms** | 188.36 ms | **13.1×** |
| **Core 10 (`texts=OFF`, 5-run)** | **12.24 ms** | **12.15 ms** | 186.36 ms | **15.3×** |

- **Quality & Coverage:** Both Native Rust and PyO3 `trishul-smi-rust 0.1.1` compile **1,768 / 1,768 (100.0%)** vs Pure-Python `0.6.1`'s **1,747 / 1,768 (98.8%)** — **+21 more real-world MIBs** (tracked in [`trishul-smi#78`](https://github.com/tosumitdhaka/trishul-smi/issues/78)).
- **JSON IR Schema 1.1 Parity (Core 10):** **10/10 modules**, **10/10 schema match**, **1,097 / 1,097 objects**, and **1,097 / 1,097 resolved OIDs** (exact 100% parity).

### 3.2 Per-Vendor Breakdown (`1,768` MIBs, Full JSON IR Compile)

| Vendor | MIBs | Native Rust (`0.1.1`) | PyO3 `trishul-smi-rust` (`0.1.1`) | Pure-Python `trishul-smi` (`0.6.1`) | PyO3 Speedup |
| --- | ---: | ---: | ---: | ---: | ---: |
| `standard` | 252 | 252 · **372.3 ms** (57.0 MB) | 252 · **391.3 ms** (61.0 MB) | 250 · 3767.0 ms (78.0 MB) | **9.63×** |
| `cisco` | 286 | 286 · **848.4 ms** (105.0 MB) | 286 · **808.9 ms** (109.1 MB) | 276 · 7831.3 ms (184.4 MB) | **9.68×** |
| `comware` | 271 | 271 · **359.9 ms** (57.7 MB) | 271 · **306.5 ms** (61.9 MB) | 271 · 3318.6 ms (77.5 MB) | **10.83×** |
| `huawei` | 243 | 243 · **658.1 ms** (104.9 MB) | 243 · **672.7 ms** (109.1 MB) | 240 · 9016.0 ms (258.8 MB) | **13.40×** |
| `enterasys` | 119 | 119 · **127.0 ms** (23.1 MB) | 119 · **127.1 ms** (27.1 MB) | 119 · 1454.6 ms (43.6 MB) | **11.44×** |
| `hp` | 99 | 99 · **259.6 ms** (48.1 MB) | 99 · **265.3 ms** (52.0 MB) | 99 · 3020.1 ms (64.2 MB) | **11.38×** |
| `ciena` | 85 | 85 · **147.2 ms** (27.6 MB) | 85 · **153.6 ms** (31.5 MB) | 85 · 1649.8 ms (44.8 MB) | **10.74×** |
| `dlink` | 82 | 82 · **67.0 ms** (13.4 MB) | 82 · **72.7 ms** (17.3 MB) | 77 · 1633.3 ms (76.8 MB) | **22.47×** |
| `dell` | 62 | 62 · **126.5 ms** (23.4 MB) | 62 · **123.9 ms** (27.2 MB) | 62 · 1487.3 ms (44.4 MB) | **12.00×** |
| `extreme` | 51 | 51 · **51.5 ms** (11.1 MB) | 51 · **51.0 ms** (15.0 MB) | 51 · 612.3 ms (29.6 MB) | **12.01×** |
| `brocade` | 46 | 46 · **62.7 ms** (13.8 MB) | 46 · **62.4 ms** (17.6 MB) | 46 · 785.0 ms (30.8 MB) | **12.58×** |
| `fortinet` | 39 | 39 · **60.7 ms** (13.9 MB) | 39 · **59.3 ms** (17.6 MB) | 39 · 698.3 ms (34.1 MB) | **11.78×** |
| `arubaos-cx` | 35 | 35 · **38.7 ms** (9.2 MB) | 35 · **38.0 ms** (12.8 MB) | 35 · 470.4 ms (29.0 MB) | **12.38×** |
| `nokia` | 35 | 35 · **845.2 ms** (83.7 MB) | 35 · **807.3 ms** (87.6 MB) | 35 · 5428.9 ms (111.9 MB) | **6.72×** |
| `ericsson` | 30 | 30 · **30.6 ms** (7.1 MB) | 30 · **30.0 ms** (10.7 MB) | 30 · 387.4 ms (29.1 MB) | **12.91×** |
| `juniper` | 13 | 13 · **9.1 ms** (3.4 MB) | 13 · **9.3 ms** (7.1 MB) | 13 · 159.3 ms (25.9 MB) | **17.13×** |
| `arista` | 8 | 8 · **8.7 ms** (3.0 MB) | 8 · **8.6 ms** (6.8 MB) | 8 · 143.4 ms (24.9 MB) | **16.67×** |
| `alcatel` | 4 | 4 · **2.5 ms** (2.1 MB) | 4 · **2.4 ms** (5.7 MB) | 3 · 112.6 ms (23.3 MB) | **46.92×** |
| `ceraos` | 4 | 4 · **33.9 ms** (9.3 MB) | 4 · **34.8 ms** (13.1 MB) | 4 · 353.5 ms (25.8 MB) | **10.16×** |
| `mimosa` | 4 | 4 · **5.4 ms** (2.5 MB) | 4 · **5.5 ms** (6.3 MB) | 4 · 107.9 ms (24.2 MB) | **19.62×** |
| **TOTAL** | **1,768** | **1,768 · 4.11 s** (105.0 MB) | **1,768 · 4.03 s** (109.1 MB) | **1,747 · 42.44 s** (258.8 MB) | **10.5×** |

### 3.3 Synthetic API & Cold CLI Comparison (5-Run Median)

| Workload | Native Rust (`0.1.1`) | PyO3 `trishul-smi-rust` (`0.1.1`) | Pure-Python `trishul-smi` (`0.6.1`) | Speedup vs Pure-Python |
| --- | ---: | ---: | ---: | ---: |
| API `small_1x25` (`texts=ON`) | **0.42 ms** | **0.44 ms** | 28.54 ms | **64.9×** (PyO3) |
| API `medium_10x250` (`texts=ON`) | **2.08 ms** | **2.13 ms** | 53.39 ms | **25.1×** (PyO3) |
| API `large_50x2500` (`texts=ON`) | **15.97 ms** | **16.08 ms** | 269.74 ms | **16.8×** (PyO3) |
| API `heavy_single_1x500` (`texts=ON`) | **3.47 ms** | **3.42 ms** | 71.29 ms | **20.8×** (PyO3) |
| CLI `tsmi --version` | **2.43 ms** (0.8 MB) | — | 20.53 ms (4.2 MB) | **8.4×** (Rust CLI) |
| CLI `tsmi --help` | **2.58 ms** (1.3 MB) | — | 69.77 ms (9.8 MB) | **27.0×** (Rust CLI) |
| CLI Cold `small_1x25` | **3.07 ms** (2.1 MB) | — | 296.55 ms (33.7 MB) | **96.6×** (Rust CLI) |
| CLI Cold `medium_10x250` | **5.00 ms** (2.6 MB) | — | 316.69 ms (33.8 MB) | **63.3×** (Rust CLI) |
| CLI Cold `large_50x2500` | **19.66 ms** (7.1 MB) | — | 554.49 ms (35.0 MB) | **28.2×** (Rust CLI) |
| CLI Cold `heavy_single_1x500` | **6.03 ms** (3.9 MB) | — | 329.33 ms (34.5 MB) | **54.6×** (Rust CLI) |

---

## Unreleased Microbenchmarks (PR #24 — Criterion A/B)

Release-mode Criterion A/B medians (`benches/smi_bench.rs`) comparing `main` (pre-change) against PR #24 (`fix/audit-bugs-and-perf-11-23`). PR #24 CI verification: `cargo test --workspace` 151 passed, 0 failed across Linux, macOS, and Windows; `cargo clippy --workspace --all-targets -- -D warnings` 0 errors, 0 warnings.

| Benchmark | Pre-change (main) | Post-change (PR #24) | Speedup |
| --- | ---: | ---: | ---: |
| `small_1x25/texts_on` | 129.28 µs | **126.57 µs** | **1.02×** |
| `small_1x25/texts_off` | 128.57 µs | **127.22 µs** | **1.01×** |
| `medium_10x250/texts_on` | 1.3453 ms | **1.2858 ms** | **1.05×** |
| `medium_10x250/texts_off` | 1.2333 ms | **1.2225 ms** | **1.01×** |
| `large_50x2500/texts_on` | 12.327 ms | **12.306 ms** | **1.00×** |
| `large_50x2500/texts_off` | 11.653 ms | **11.554 ms** | **1.01×** |
| `heavy_single_1x500/texts_on` | 2.4600 ms | **2.3743 ms** | **1.04×** |
| `heavy_single_1x500/texts_off` | 2.3523 ms | **2.2696 ms** | **1.04×** |

---

## Future Optimization Roadmap (`v0.2.0` Candidates)

The `v0.1.1` release closed every non-breaking coverage, OID, speed, and compile/lint RSS gap (**100.0% coverage**, **100.0% OIDs**, **105 MB** max RSS on 286 Cisco MIBs). The remaining memory optimizations below require **SemVer-breaking changes to public Rust model structs** (JSON IR Schema 1.1 stays unchanged) and are deferred for consideration in **`v0.2.0`**:

| Optimization | Target Module(s) | Why Deferred to `v0.2.0` | Expected Impact |
| --- | --- | --- | --- |
| **Compact enum fields on `MibObject`** (`object_type`, `nodetype`, `max_access`, `status`) | `src/model.rs` | Changes public `String` / `Option<String>` fields to compact enums | Eliminates ~180k heap `String` allocations on `cisco`/`huawei` (**−15 to −25 MB RSS**) |
| **Typed `Constraint` enum** replacing `Constraint { kind: String, data: serde_json::Value }` | `src/model.rs`, `src/parser/smi_parser.rs` | Changes public `Constraint` struct layout | Eliminates nested `serde_json::Value` heap trees per range/size constraint (**−10 to −15 MB RSS**) |
| **Optional lint-metadata elision** (`referenced_symbols`, `macro_body_symbols`) | `src/model.rs`, `src/parser/smi_parser.rs` | Requires opt-in parser mode or internal-only tracking when compiling without linting | Skips two `BTreeSet<String>` allocations per module during `tsmi compile` (**−8 to −12 MB RSS**) |
| **String interning / `Arc<str>` for repeated syntax & module names** | `src/model.rs`, `src/resolver/` | Public field type change (`String` → `Arc<str>` or interner handle) | Deduplicates common type/module strings (`Integer32`, `DisplayString`, `SNMPv2-SMI`) across 250k objects; combined with above, expected to cut resolve Peak RSS from **105 MB → ~55–65 MB** |
| **Negative C-style hex literals (`-0x...`) & strict `DEFVAL` rejection** | `src/parser/lexer.rs`, `src/parser/smi_parser.rs` | Minor parser edge-case polish noted in Phase 1 audit | Complete permissive/strict symmetry for C-style hex tokens in all grammar positions |
