# `tsmi` CLI Reference

`tsmi` is the command-line interface for `trishul-smi` (built when the `cli` Cargo feature is enabled, which is included in the default feature set).

```text
tsmi [OPTIONS] <COMMAND>
```

## Global Flags & Version

| Flag / Command | Description |
| --- | --- |
| `-V`, `--version` | Print producer version string (e.g., `trishul-smi/0.1.1`) and exit `0`. |
| `tsmi version` | Subcommand equivalent of `--version` (uses a zero-overhead fast path before Clap parsing). |
| `-h`, `--help` | Print help information and exit `0`. Running `tsmi` with no arguments prints help and exits `2`. |

---

## Exit Codes

| Code | Constant | Meaning |
| --- | --- | --- |
| `0` | `EXIT_SUCCESS` | Command succeeded (`compile` had no failed/missing explicit targets; `lint` had no load errors and did not violate `--fail-level`; `check` validated all files cleanly; `--help` / `--version`). |
| `1` | `EXIT_FAILURE` | Compilation error, missing explicit MIB target, lint failure (exceeding `--fail-level` or target load error), failed `check`, or runtime I/O/network error. |
| `2` | `EXIT_USAGE` | CLI argument/usage error, invalid configuration or MIB name/URL, unknown format/profile/rule ID, or invoking a flag whose Cargo feature is disabled (`--mib-zip`, `--online`/`--source`, `--watch`). |

---

## Shared Source, Cache, Network & Parser Flags

The following flags are accepted by both `tsmi compile` and `tsmi lint`:

| Flag | Short | Value | Default | Feature Gate | Description |
| --- | --- | --- | --- | --- | --- |
| `--mib-dir` | `-d` | `DIR` | *(none)* | Always | Local directory containing MIB source files. Repeatable; searched in order. |
| `--mib-zip` | — | `ZIP` | *(none)* | `zip` (default) | Local `.zip` archive containing MIB source files (supports nested `.zip` archives up to depth 5). Repeatable. |
| `--online` | — | *(flag)* | `false` | `http` | Enable remote HTTP/HTTPS MIB resolution using default or `--source` URL templates. |
| `--source` | `-s` | `URL` | Default templates* | `http` | Remote MIB URL template containing the `@mib@` placeholder. Repeatable; implies `--online`. |
| `--cache-dir` | — | `DIR` | `$HOME/.cache/trishul-smi`** | Always | Disk cache directory. Pass an empty string (`--cache-dir ""`) to disable caching. |
| `--cache-ttl-days` | — | `u64` | `7` | Always | Cache entry time-to-live in days. `0` means entries never expire. |
| `--max-mib-size` | — | `usize` | `10485760` (10 MiB) | Always | Maximum allowed MIB source size in bytes (must be `> 0`). |
| `--timeout` | — | `u64` | `30` | Always | HTTP request timeout in seconds (must be `> 0`). |
| `--retries` | — | `u32` | `3` | Always | Number of HTTP retry attempts on transient `429`/`5xx`/transport errors. |
| `--permissive` | — | *(flag)* | `false` | Always | Enable permissive parsing mode for common vendor MIB quirks (records warnings). |

*\*Default remote `--source` templates (used when `--online` is passed without `--source`):*
1. `https://mibs.pysnmp.com/asn1/@mib@`
2. `https://mibbrowser.online/mibs/@mib@.mib`

*\*\*Default cache directory resolution:* Uses `$HOME/.cache/trishul-smi` on Unix/macOS or `%USERPROFILE%\.cache\trishul-smi` on Windows. If neither environment variable is set or both are empty, caching defaults to disabled (`None`).

**Cache upgrade (unreleased candidate):** The Rust CLI and Rust-backed Python extension now store entries under
`<cache-dir>/compiled-rust/` (cache schema 3); public JSON IR is still schema 1.1.
Pass the **root**, not a producer subdirectory. Neither the old `compiled/` nor the
Python producer's entries are read, removed, or migrated. Re-prime using the
parser mode and text options you will use, with source files available before
going offline. Each module has one cache entry per producer root, valid only
for its recorded mode/text options; sequential runs with different settings can
overwrite it. Use separate cache roots for mode/text variants that must operate
independently offline. Use a fresh output directory;
check each requested status, missing dependencies, and expected numeric OIDs
before switching consumers. Old outputs can remain from an earlier successful
run. If both programs are still old, keep separate cache roots. The cache is not
a MIB backup. With binary caching enabled, an eligible native binary entry is
preferred; offline lookup cannot prove source freshness when a separately written
JSON entry is also eligible. Re-prime from known sources when switching builds.
The Rust-backed Python `compile_modules` disables caching for `None` or `""`;
the CLI's omitted flag still chooses its platform default. An owner-selected root
may be linked, but the producer subdirectory and entries must not redirect elsewhere.

**Parser compatibility:** A true zero-digit hexadecimal or binary spelling such as
`''H` is an empty string in an `OBJECT-TYPE` default when its octet syntax permits
size zero (RFC 2578 §7.9). This includes local octet types and the unambiguously
imported standard `DisplayString FROM SNMPv2-TC`. A source-only parse does not
guess an arbitrary remote textual convention's base type. Numeric defaults,
whitespace-only and nested literals, and `VARIATION` keep their prior behavior.
In `NOTIFICATION-TYPE` declarations and the `OBJECTS` / `NOTIFICATIONS` member lists,
uppercase-initial vendor descriptors require permissive mode; it preserves their
spelling and records a warning. Reserved words are not descriptors in either mode.
If either notification list is present, supply at least one member; omit the optional
`OBJECTS` clause rather than writing `OBJECTS {}`.

> **Note on disabled Cargo features:** If `tsmi` is compiled without `zip`, `http`, or `watch`, passing `--mib-zip`, `--online`/`--source`, or `--watch` prints a clear rebuild hint and exits with code `2` (`EXIT_USAGE`).

---

## Subcommands

### `tsmi version`

Prints the producer version string (`trishul-smi/<VERSION>`) and exits `0`.

```bash
tsmi version
# trishul-smi/0.1.1
```

---

### `tsmi compile`

Compiles MIB module names, explicit local MIB files, or directories (plus their full transitive `IMPORTS` closure) into JSON IR Schema 1.1 files.

```text
tsmi compile [OPTIONS] [MIB_NAMES...]
```

#### Target Resolution Rules

Positional `MIB_NAMES...` arguments are partitioned automatically:
- If an argument is an existing file on disk → compiled directly via `compile_files` (module name is read from `<Name> DEFINITIONS ::= BEGIN`).
- If an argument is an existing directory on disk → scanned for MIB files via zero-parse header sniffing (`is_mib_file`) and compiled via `compile_dir`.
- Otherwise → treated as a MIB module name (validated against `^[A-Za-z0-9][A-Za-z0-9._-]*$`, max 250 bytes) and resolved via configured `--mib-dir`, `--mib-zip`, and `--online`/`--source` readers.
- If no positional `MIB_NAMES...` are supplied, all `--mib-dir` directories are compiled. At least one positional target or `--mib-dir` is required (unless `--list-formats` is passed).

#### `compile`-Specific Flags

| Flag | Short | Value | Default | Feature Gate | Description |
| --- | --- | --- | --- | --- | --- |
| `--output-dir` | `-o` | `DIR` | `./mibs-output` | Always | Directory where compiled `.json` modules and optional sidecars are written. |
| `--format` | `-f` | `FMT[,...]` | `json` | Always | Comma-separated output format(s). Currently supports `json`. |
| `--list-formats` | — | *(flag)* | `false` | Always | Print supported output formats (`json`) and exit `0`. |
| `--emit-manifest` | — | *(flag)* | `false` | Always | Write `manifest.json` bundle inventory sidecar in `--output-dir`. |
| `--emit-oid-index` | — | *(flag)* | `false` | Always | Write numerically sorted `oid_index.json` sidecar in `--output-dir`. |
| `--no-texts` | — | *(flag)* | `false` | Always | Omit `DESCRIPTION`, `ORGANIZATION`, `CONTACT-INFO`, and revision descriptions from emitted JSON. |
| `--reproducible` | — | *(flag)* | `false` | Always | Pin `generated_at` to `1970-01-01T00:00:00Z` across modules and sidecars for byte-identical builds. |
| `--jobs` | `-j` | `usize` | *(default parallelism)* | `parallel` (default) | Worker thread count for parallel BFS wave parsing (`1` runs sequentially; `0` is rejected with exit `2`). |
| `--verbose` | `-v` | *(flag)* | `false` | Always | Print per-module status (`compiled`/`cached`/`failed`/`missing`), output paths, and warnings. |
| `--watch` | — | *(flag)* | `false` | `watch` (default) | Poll local MIB files and `--mib-dir` directories for changes and incrementally recompile. |

Plus all [Shared Source, Cache, Network & Parser Flags](#shared-source-cache-network--parser-flags).

#### Watch Mode (`--watch`)

When `--watch` is enabled:
- Performs an initial compile (`[watch cycle 0]`) and seeds cumulative closure tracking from all resolved local MIB source files.
- Polls tracked files and watched directories using `(mtime_ns, size)` stamps every `500 ms` with a `300 ms` debounce window.
- Automatically adopts newly created MIB files in watched directories (filtered via `is_mib_file`) and handles deleted files cleanly without panicking.

#### Permissive Mode (`--permissive`)

By default, `tsmi` enforces RFC 2578/2579/2580 strictly. Passing `--permissive` rescues five common vendor MIB quirks while recording warnings on the module and stamping `"compile_mode": "permissive"` into the JSON IR output and `manifest.json`:
1. Trailing hyphens on identifiers (e.g., `myObj-`).
2. Uppercase-initial object or notification descriptors.
3. Uppercase-initial enum or `BITS` labels.
4. Empty hex/binary radix literals (`''H`, `''B`).
5. Trailing commas before `}` in `SEQUENCE` or brace-delimited lists.

#### Output Summary & Exit Behavior

`tsmi compile` prints a summary line to `stdout`:

```text
Summary: 12 compiled, 0 cached, 0 failed, 0 missing
```

Exit code is `1` if any **explicitly requested** target has status `Failed` or `Missing` (missing transitive dependencies that are not explicit targets are recorded in `missing_dependencies` and summary counts without forcing exit `1`).

---

### `tsmi lint`

Runs the 12-rule semantic linter on MIB modules or local files within their resolved `IMPORTS` closure, with optional local-only mechanical auto-fixes.

```text
tsmi lint [OPTIONS] [MIB_NAMES...]
```

#### `lint`-Specific Flags

| Flag | Short | Value | Default | Description |
| --- | --- | --- | --- | --- |
| `--format` | `-f` | `text\|json\|sarif` | `text` | Diagnostic output format (`text`, structured `json`, or OASIS `sarif` 2.1.0). |
| `--profile` | — | `core\|strict` | `core` | Built-in rule profile (`core` = 8 rules, `strict` = all 12 rules). |
| `--select` | — | `RULE[,...]` | *(none)* | Explicit rule allowlist (repeatable or comma-separated). Overrides `--profile`. |
| `--ignore` | — | `RULE[,...]` | *(none)* | Explicit rule denylist (repeatable or comma-separated). Always subtracted from active rules. |
| `--fail-level` | — | `error\|all` | `error` | Exit code `1` threshold: `error` fails only on `error` diagnostics; `all` fails on any warning or error. |
| `--fix` | — | *(flag)* | `false` | Apply safe mechanical `IMPORTS` fixes in-place to local MIB files inside allowed roots. |
| `--diff` | — | *(flag)* | `false` | Print unified diffs (`--- a/...` / `+++ b/...`) for mechanical fixes. Dry-run unless `--fix` is also set. |

Plus all [Shared Source, Cache, Network & Parser Flags](#shared-source-cache-network--parser-flags).

#### `--fix` and `--diff` Behavior

- **Dry-run preview (`--diff` only):** Computes mechanical `IMPORTS` fixes and prints unified diffs without modifying files. When `--format text`, diffs print to `stdout`; when `--format json` or `--format sarif`, diffs print to `stderr` so machine-readable `stdout` stays valid.
- **In-place apply (`--fix`):** Atomically rewrites local files that reside inside configured `--mib-dir` roots or the parent directories of explicitly passed local file paths. Never touches HTTP, ZIP, or out-of-root files (emits a warning and skips). After writing, `tsmi lint` reloads modified files and re-resolves the closure so the reported diagnostics reflect the post-fix state.

See [Semantic Linting & Auto-Fix](./linting.md) for all 12 rule IDs, severities, and output schemas.

---

### `tsmi check`

Validates local MIB files or directories without dependency resolution or JSON emission.

```text
tsmi check [OPTIONS] <PATHS...>
```

| Flag | Short | Value | Default | Description |
| --- | --- | --- | --- | --- |
| `<PATHS...>` | — | `PATH` | *(required)* | One or more local MIB file paths or directories (directories are expanded to their immediate regular files in sorted order). |
| `--permissive` | — | *(flag)* | `false` | Enable permissive parsing mode during full validation. |
| `--fast` | — | *(flag)* | `false` | Fast zero-parse header sniff (`is_mib_file`, inspecting up to 64 KiB) instead of full recursive-descent parsing. |
| `--format` | `-f` | `text\|json` | `text` | Output format (`text` prints `OK:`/`FAIL:` lines; `json` prints a pretty JSON array of `ValidationResult` objects). |

Exit code is `0` if at least one file was checked and every file is valid, otherwise `1` (or `2` on invalid `--format`).

---

## Practical Recipes

### Compile a production bundle for `trishul-snmp-rust`

```bash
tsmi compile \
  -d ./vendor-mibs \
  -d ./ietf-mibs \
  -o ./dist/mib-bundle \
  --emit-manifest \
  --emit-oid-index \
  --reproducible \
  --no-texts \
  --cache-dir "" \
  IF-MIB ENTITY-MIB MY-VENDOR-MIB
```

### Compile from a ZIP archive with vendor permissive fallback

```bash
tsmi compile \
  --mib-zip ./cisco-mibs.zip \
  -o ./out \
  --permissive \
  --verbose \
  CISCO-SMI CISCO-PROCESS-MIB
```

### Watch local MIB edits during development

```bash
tsmi compile -d ./mibs -o ./out --watch --verbose
```

### Preview and apply safe `IMPORTS` cleanup

```bash
# Dry-run unified diff preview
tsmi lint -d ./mibs --diff ./mibs/MY-APP-MIB.mib

# Apply in-place and verify with strict profile
tsmi lint -d ./mibs --fix --profile strict --fail-level all ./mibs/MY-APP-MIB.mib
```

### CI gate with GitHub Code Scanning SARIF output

```bash
tsmi lint \
  -d ./mibs \
  --profile strict \
  --ignore missing-description \
  --fail-level error \
  --format sarif \
  MY-APP-MIB > trishul-lint.sarif
```

### Fast pre-commit check on a directory of MIBs

```bash
# Full parse validation (JSON output)
tsmi check --format json ./mibs

# Ultra-fast header-only sniff
tsmi check --fast ./mibs
```
