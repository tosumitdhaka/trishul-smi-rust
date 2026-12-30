# Architecture & Security Guarantees

`trishul-smi` is structured as a strict **7-layer pure-Rust pipeline** with zero C/FFI dependencies and `#![forbid(unsafe_code)]` enforced at both the workspace and crate level.

---

## 7-Layer Pipeline Overview

```text
Layer 7: CLI (src/cli.rs, src/bin/tsmi.rs)
   │     tsmi version | compile | lint | check  (exit codes 0 / 1 / 2)
   ▼
Layer 6: Compiler, Linter & Watch (src/compiler.rs, src/linter.rs, src/watch.rs)
   │     MibCompiler facade, 12-rule semantic linter & local-only auto-fixer,
   │     debounced (mtime_ns, size) polling MibWatcher
   ▼
Layer 5: JSON IR v1.1 Emitter & Sidecars (src/output/{mod,json_fmt,sidecar}.rs)
   │     CompactIntArrayFormatter, TC-chain enum resolution, SMI->ISO dates,
   │     atomic writes, manifest.json & numerically sorted oid_index.json
   ▼
Layer 4: Dependency Graph, OID Resolver & Cache (src/resolver/{mod,dependency,oid_resolver,cache}.rs)
   │     BFS import closure, bounded rayon parallel parsing, Kahn min-heap topo sort,
   │     Tarjan SCC cycle detection, O(N) BFS OID resolution, SHA-256/TTL JSON v3 + postcard cache
   ▼
Layer 3: Hardened Readers (src/reader/{mod,file_reader,zip_reader,http_reader}.rs)
   │     MibReader trait, ReaderChain, FileReader, ZipReader, HttpReader, built-in SHA-256
   ▼
Layer 2: Lexer, Preprocessor, Sniffer & Parser (src/parser/{lexer,preprocessor,sniffer,diagnostics,smi_parser}.rs)
   │     256-byte LUT + memchr lexer, MACRO..END stripper, 64 KiB header sniffer,
   │     SMIv1/SMIv2 dialect detector, recursive-descent parser (MAX_DEPTH = 128)
   ▼
Layer 1: Core Types, Config, Constants & Errors (src/model.rs, src/config.rs, src/constants.rs, src/error.rs, src/version.rs)
         MibModule, MibObject, MibType, ClosureContext, CompilerConfig, TrishulError,
         10 BASE_MIBS, 21 WELL_KNOWN_OIDS
```

### Layer Breakdown

1. **Layer 1 — Core Types, Config, Constants & Errors**
   - Defines all serializable IR/AST models (`MibModule`, `MibObject`, `MibType`, `ClosureContext`, `Span` (8 bytes), `CompileMode`, `MibLanguage`, `ValidationResult`, `CompileResult`).
   - Encodes the 10 `BASE_MIBS` and 21 `WELL_KNOWN_OIDS` roots, `JSON_IR_SCHEMA_VERSION = "1.1"`, `GENERATED_BY = "trishul-smi"`, `CACHE_SCHEMA_VERSION = 3`, and `REPRODUCIBLE_GENERATED_AT`.
   - Provides `CompilerConfig` validation and input validators (`validate_mib_name`, `validate_url`, `validate_source_url`), plus `#[non_exhaustive]` `TrishulError` (`Clone + Send + Sync`).

2. **Layer 2 — Lexer, Preprocessor, Sniffer & Recursive-Descent Parser**
   - **Sniffer (`sniffer.rs`):** Zero-allocation header check (`is_mib_source`) and bounded 64 KiB file sniffer (`is_mib_file`) scanning for `<Name> DEFINITIONS ::= BEGIN`, plus `detect_dialect()` (`SMIv1` vs `SMIv2`).
   - **Preprocessor (`preprocessor.rs`):** Quote- and comment-safe `MACRO ::= BEGIN ... END` stripper (`strip_macros`). Uses a zero-allocation `Cow::Borrowed` fast path when `"MACRO"` is absent, and replaces stripped macro bytes with ASCII spaces while preserving every `\n` so all downstream line numbers and byte offsets stay exact.
   - **Lexer (`lexer.rs`):** High-speed `&[u8]` tokenizer using a 256-byte ASCII lookup table (`LUT`), `memchr`/`memchr2` SIMD scanning for quoted strings and dual-terminator `--` ASN.1 comments, lossless UTF-8 / Latin-1 decoding (`decode_bytes_lossy`), and an `O(log L)` `LineIndex`.
   - **Parser (`smi_parser.rs`) & Diagnostics (`diagnostics.rs`):** Hand-written recursive-descent parser enforcing `MAX_DEPTH = 128`, supporting `CompileMode::Strict` and `CompileMode::Permissive` (5 targeted vendor rescues with warnings), and producing rich `TrishulError::Parse` diagnostics with 3-line excerpts and remediation hints.

3. **Layer 3 — Hardened Source Readers**
   - **`FileReader`:** Probes `["", ".mib", ".txt", ".my"]`, enforces canonicalized symlink containment inside `mib_dir`, performs TOCTOU-safe bounded reads (`max_mib_size`), and falls back to bounded 64 KiB header scanning for misnamed files.
   - **`ZipReader` (`feature = "zip"`):** 3-pass archive lookup (exact filename, misnamed-file header sniff, nested `.zip` recursion) with path-traversal, POSIX symlink, zip-bomb, and aggregate decompression defenses.
   - **`HttpReader` (`feature = "http"`):** Expands `@mib@` URL templates over `reqwest` (`rustls-tls`, `.no_proxy()`, manual redirects) with SSRF IP blocklists, per-hop DNS pinning, exponential backoff on `429`/`5xx`/transport errors, and bounded response streaming.
   - **`ReaderChain`:** Composes readers in priority order; falls through only on `MibNotFound` and short-circuits on security, size-limit, network, or I/O errors. Includes a dependency-free SHA-256 implementation for content fingerprinting.

4. **Layer 4 — Dependency Graph, OID Resolver & Disk Cache**
   - **`MibResolver`:** Discovers the full transitive `IMPORTS` closure via deterministic BFS waves (parsed in parallel with `rayon` when `feature = "parallel"` is enabled and `jobs != Some(1)`), reconciles misnamed-file aliases, and records non-base missing modules without aborting.
   - **`dependency.rs`:** Builds the alias-reconciled dependency graph, runs deterministic Kahn's min-heap topological sort (`BinaryHeap<Reverse<String>>`), and detects multi-node cycles and self-loops via Tarjan's SCC algorithm (emitting warnings rather than aborting).
   - **`oid_resolver.rs`:** Resolves all object and notification OIDs in **O(N)** time via BFS parent-chain propagation with 4-tier parent precedence (1. local module → 2. explicit `IMPORTS` → 3. 21 `WELL_KNOWN_OIDS` → 4. unique closure provider, warning on ambiguity), SMIv1 `TRAP-TYPE` rules (`snmpTraps.<n>` vs `<enterprise>.0.<n>`), and O(N) OID parent-cycle detection.
   - **`MibCache` (`cache.rs`):** Disk cache at `{cache_dir}/compiled-rust/{name}.json` (plus `{name}.bin` with `TSMIBIN\0` magic + schema version when `feature = "binary-cache"` is enabled). Validates schema version (`3`), SHA-256 `source_fingerprint`, `compile_mode`, `include_texts`, and `ttl_days`, with atomic temp-file + rename writes and offline fallback strictly on `MibNotFound` (never on `Network` errors).

5. **Layer 5 — JSON IR Schema 1.1 Emitter & Sidecars**
   - `JsonFormatter` + `CompactIntArrayFormatter` emit deterministic Schema 1.1 JSON with single-line `oid_path` arrays, TC-chain enum resolution, SMI-to-ISO date conversion, structural `nodetype` derivation (`table`/`row`/`column`/`scalar`/`notification`), and atomic file writes (with Windows sharing-violation rename retries).
   - `sidecar.rs` builds validated `manifest.json` and numerically sorted `oid_index.json` (dropping duplicate OIDs with warnings).

6. **Layer 6 — Compiler Facade, Linter & Watcher**
   - `MibCompiler` ties together readers, resolver, emitter, and sidecars for `compile_modules`, `compile_files`, and `compile_dir`.
   - `linter.rs` implements the 12-rule semantic linter (`text`, `json`, SARIF 2.1.0) and local-only fail-closed `IMPORTS` auto-fixer + unified diff generator.
   - `watch.rs` (`feature = "watch"`) implements dependency-free debounced `(mtime_ns, size)` polling with cumulative closure tracking and new-file adoption.

7. **Layer 7 — `tsmi` CLI**
   - Clap-derived CLI (`src/cli.rs`, `src/bin/tsmi.rs`) with a zero-overhead `version` / `-V` / `--version` fast path, feature-gated flag checks (exit `2`), and deterministic exit codes (`0`/`1`/`2`).

---

## Security & Robustness Guarantees

| Surface | Guarantee / Bound | Source |
| --- | --- | --- |
| **Memory Safety** | `#![forbid(unsafe_code)]` workspace-wide; `clippy::unwrap_used`, `clippy::expect_used`, and `clippy::panic` denied in `Cargo.toml`. | `Cargo.toml`, `src/lib.rs` |
| **Parser DoS Protection** | Explicit recursive-descent depth guard **`MAX_DEPTH = 128`**; O(N) BFS OID resolution with cycle termination; non-aborting Tarjan SCC cycle handling. | `src/parser/smi_parser.rs`, `src/resolver/oid_resolver.rs` |
| **MIB Name Validation** | `validate_mib_name()` enforces `^[A-Za-z0-9][A-Za-z0-9._-]*$`, `MAX_MIB_NAME_LEN = 250`, rejecting NUL, ASCII control chars, `/`, `\`, and `..` before any filesystem, cache, or URL use. | `src/config.rs` |
| **Filesystem Containment & TOCTOU** | `FileReader` canonicalizes `mib_dir`, verifies every candidate and symlink target stays inside `canonical_root` (rejecting dangling/escaping symlinks), and reads via `read_bounded_bytes` (`take(max_size + 1)`) instead of trusting `metadata().len()`. | `src/reader/file_reader.rs`, `src/reader/mod.rs` |
| **ZIP Archive Hardening** | `ZipReader` rejects absolute paths, Windows drive prefixes, `..` segments, NUL bytes, and POSIX symlinks (`S_IFLNK = 0o120000`); enforces per-entry `max_mib_size`, **`MAX_ZIP_DEPTH = 5`**, **`MAX_NESTED_ZIPS = 32`**, and a **`4 × max_mib_size` aggregate byte budget** across header scans and nested archives. | `src/reader/zip_reader.rs` |
| **SSRF & HTTP Hardening** | `HttpReader` enforces `http`/`https` only (no userinfo, no control/whitespace, no proxy via `.no_proxy()`), pins DNS per hop via custom `SsrfSafeResolver`, blocks all non-global IPv4/IPv6 ranges (`is_blocked_ip`: loopback, RFC 1918, link-local, CGNAT `100.64.0.0/10`, multicast, unspecified, documentation, benchmarking, reserved `240.0.0.0/4`, ULA `fc00::/7`, IPv4-mapped/translated/compatible, 6to4, Teredo, NAT64), follows at most **`MAX_REDIRECTS = 5`** manual hops with per-hop SSRF re-validation, and enforces bounded response streaming. | `src/reader/http_reader.rs` |
| **Local-Only Fail-Closed Auto-Fix** | `apply_fixes()` refuses non-local sources (HTTP/ZIP/cache) and refuses any local path not canonicalizing inside a non-empty `allowed_mib_dirs` list, writing changes atomically. | `src/linter.rs` |
| **Atomic Writes & Sidecar Safety** | Output modules, sidecars, cache entries, and `--fix` rewrites use same-directory temp files (`<name>.<pid>.<seq>.tmp`) + atomic rename; `manifest.json` validates every emitted filename as a safe single-segment basename. | `src/output/mod.rs`, `src/output/sidecar.rs`, `src/resolver/cache.rs` |
