# Changelog

All notable changes to `trishul-smi` are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Fixed
- **Named-number OID roots (`#11`)**: `parse_oid_value` now preserves the numeric `subid` for named-number root arcs (e.g., `{ iso(1) org(3) dod(6) 1 }`, `{ itu-t(0) 0 1 }`) while still recording the symbol in `referenced_symbols`, allowing direct root OID resolution without pre-seeded symbol lookups.
- **Aliased modules in `tsmi lint --fix` / `--diff` (`#12`)**: Resolve requested target names through `context.aliases` before looking up modules and source paths so aliased modules are no longer skipped.
- **Duplicate `mib_names` in CLI and PyO3 linting (`#13`)**: Deduplicate requested modules by canonical `module.name` (preserving first-seen order) in both `src/cli.rs` and `crates/trishul-smi-py/src/lib.rs` to prevent duplicate diagnostics and inflated `modules_checked` counts (and double-fixing in `--fix`/`--diff`).
- **PyO3 `lint_modules` encoding and size limit (`#14`)**: Expose `trishul_smi::reader::read_bounded_bytes` and reuse it with `decode_bytes_lossy` in `crates/trishul-smi-py/src/lib.rs` so non-UTF-8 (Latin-1/Windows-1252) MIBs are handled consistently and `max_mib_size` is enforced.
- **Case-insensitive `ZipReader` matching (`#15`)**: Match declared module names in ZIP header scans and filenames/extensions in `matches_mib_filename` ASCII case-insensitively (matching `FileReader`), with a UTF-8 char-boundary guard.
- **Secondary constraints and inline enums in JSON output (`#17`)**: `build_constraints_json` now preserves secondary constraints and non-redundant inline `enum`/`bits` definitions under an `"additional"` array on the Schema 1.1 `constraints` object instead of silently dropping them. Single-constraint output remains unchanged for golden parity.
- **Duplicate module overwrite warning (`#23`)**: `MibCompiler::compile_files` now records a warning when a later input file overrides an earlier file declaring the same module name.
- **Escaped quotes in `scan_header_tokens` (`#23`)**: Match `Lexer::scan_string`'s odd/even preceding-backslash rule when scanning quoted strings in module headers.

### Changed
- **Eliminate duplicate `LineIndex` build (`#19`, partial)**: Added `Lexer::into_line_index` and reused it in `parse_mib_with_options` whenever `strip_macros` returns `Cow::Borrowed` (no `MACRO` keyword).
- **Stack-allocated key matcher in `CompactIntArrayFormatter` (`#18`, partial)**: Replaced heap-allocated `current_key: String` with a fixed 8-byte stack buffer (`key_buf: [u8; 8]`, `key_len`, `key_overflow`) for `oid_path` detection.

### Deferred (Separate CI-Verified PRs)
- **`#16`**: Offloading blocking DNS in `SsrfSafeResolver::resolve` requires adding `tokio` (`rt` feature) to `Cargo.toml` and updating `Cargo.lock` (`reqwest::blocking` does not re-export `tokio::task::spawn_blocking`).
- **`#18` (remaining)**: Lifetime-parameterized borrowed JSON IR payload structs and hoisted `import_reverse_map` inside `resolve_tc_enums`.
- **`#19` (remaining)**: Incremental `line`/`col` tracking in `Lexer` to remove per-token `partition_point`.
- **`#20`**: Parallelizing JSON formatting and atomic writes in `compile_with_reader`.
- **`#21`**: `rustc-hash` (`FxHashMap`/`FxHashSet`) / index-based resolver graphs, borrowed sidecar keys, and single-read `compile_dir`.
- **`#22`**: Compact AST `#[repr(u8)]` / typed `Constraint`, smaller/streaming `Token`, and persistent PyO3 `#[pyclass] Compiler`.

### Verification (rustc 1.100.1)
- `cargo test --workspace`: 148 passed, 0 failed (baseline PR #24 run; re-run pending for 3 review-followup unit tests)
- `cargo clippy --workspace --all-targets -- -D warnings`: 0 errors, 0 warnings (baseline PR #24 run)

### Criterion A/B Benchmarks (benches/smi_bench.rs, release, main vs PR medians)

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

