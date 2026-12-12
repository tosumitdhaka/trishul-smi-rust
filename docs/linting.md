# Semantic Linting & Auto-Fix (`tsmi lint`)

`trishul-smi` includes a 12-rule semantic MIB linter that operates on parsed modules inside their resolved `IMPORTS` closure, emits diagnostics in `text`, `json`, or **OASIS SARIF 2.1.0**, and provides a local-only, fail-closed mechanical auto-fixer (`--fix` / `--diff`).

---

## Lint Profiles & Rule Selection

Two built-in profiles are available (`--profile` / `LintProfile`):

- **`core` (default):** Enables the **8 core rules** targeting broken imports, undefined types, unresolvable/duplicate OIDs, missing `STATUS`/`DESCRIPTION`, unused imports, and duplicate enum labels.
- **`strict`:** Enables **all 12 rules** (the 8 `core` rules plus 4 RFC 2578 strict-compliance rules). Enabling `strict` adds rules while **preserving the core rule severities**.

Rule selection precedence (`LintConfig::active_checks()`):
1. If `--select` (`LintConfig::select`) is non-empty, it **overrides** `--profile` and runs only the listed rule IDs.
2. Otherwise, the active set starts with `--profile` (`core` or `strict`).
3. Any rule IDs in `--ignore` (`LintConfig::ignore`) are **always subtracted** from the active set.

---

## Complete Rule Reference (12 Rules)

### Core Rules (8 rules — enabled in `core` and `strict`)

| Rule ID (`CheckId`) | Severity | Auto-Fix? | What It Checks |
| --- | --- | :---: | --- |
| `missing-import` | `error` (types) / `warning` (OID parents, `ENTERPRISE`, `AUGMENTS`, `INDEX`, `OBJECTS`/`NOTIFICATIONS` members) | Yes (type-role with unique provider) | A referenced symbol is neither built-in (`INTEGER`, `OCTET STRING`, `OBJECT IDENTIFIER`, `BITS`, `NULL`, `SEQUENCE`, `SEQUENCE OF`, `CHOICE`, `NetworkAddress`; or `iso`, `ccitt`, `joint-iso-ccitt`), nor defined locally, nor listed in `IMPORTS`. For types, fires when the type is provided by another loaded module or is one of the 26 known base SMI types (`Integer32`, `Counter32`, `DisplayString`, `TruthValue`, `RowStatus`, etc.). |
| `undefined-type` | `error` | No | A `SYNTAX` or `base_type` reference is either: (a) explicitly imported from a loaded module that does not define that symbol, or (b) not built-in, not a known base SMI type, not local, and not defined in any module in the closure. |
| `unresolvable-oid` | `error` | No | An object or notification has an empty `oid_path` and `oid == None` after OID resolution (e.g., missing parent chain or OID parent cycle). |
| `unused-import` | `warning` | Yes | A symbol listed in `IMPORTS` is never referenced in the module's object/notification clauses, type definitions, or tracked `referenced_symbols`. |
| `duplicate-oid-arc` | `warning` | No | Two or more objects or notifications in the same module resolve to the exact same numeric `oid_path` (or the same `(oid_parent, oid_subids)` pair when unresolved). |
| `missing-status` | `warning` | No | A definition is missing a non-blank `STATUS` clause. Checked on `OBJECT-TYPE`, `OBJECT-IDENTITY`, `OBJECT-GROUP`, `NOTIFICATION-GROUP`, `MODULE-COMPLIANCE`, `AGENT-CAPABILITIES`, `NOTIFICATION-TYPE`, and `TEXTUAL-CONVENTION`. |
| `missing-description` | `warning` | No | A definition is missing a non-blank `DESCRIPTION` clause. Checked on `MODULE-IDENTITY`, `OBJECT-TYPE`, `OBJECT-IDENTITY`, `OBJECT-GROUP`, `NOTIFICATION-GROUP`, `MODULE-COMPLIANCE`, `AGENT-CAPABILITIES`, `NOTIFICATION-TYPE`, `TRAP-TYPE`, and `TEXTUAL-CONVENTION`. |
| `duplicate-enum-label` | `error` | No | An enumeration or `BITS` definition repeats the same label name on the same object or type (tracked during parsing via `MibModule::duplicate_enum_labels`). |

### Strict-Only Rules (4 rules — added in `strict`)

| Rule ID (`CheckId`) | Severity | Auto-Fix? | What It Checks |
| --- | --- | :---: | --- |
| `invalid-named-number-label` | `warning` | No | An enum or `BITS` label violates RFC 2578 naming rules (`is_valid_named_number_label`): must match `^[a-z][A-Za-z0-9-]*$` with no trailing `-` and no consecutive `--`. |
| `identifier-length` | `warning` | No | A module name, object/notification name, type name, or enum/`BITS` label exceeds `MAX_SMI_IDENTIFIER_LEN` (**64 characters**, RFC 2578 §3.1). |
| `duplicate-enum-value` | `warning` | No | An enumeration or `BITS` definition on an object, notification, or type assigns multiple labels to the same integer value. |
| `invalid-index-reference` | `error` | No | An `INDEX` item (excluding built-in ASN.1 and known base SMI bare types) references a symbol that is undefined or resolves to a notification or non-`OBJECT-TYPE` definition. |

> **Note on SARIF default severities:** In SARIF 2.1.0 `tool.driver.rules`, `CheckId::default_severity()` reports `"error"` for `missing-import`, `undefined-type`, `unresolvable-oid`, `duplicate-enum-label`, and `invalid-index-reference`, and `"warning"` for the other 7 rules. Individual `results[]` entries carry the exact emitted diagnostic severity (e.g., `"warning"` for OID-parent/member `missing-import`).

---

## Failure Threshold (`--fail-level` / `FailLevel`)

| Value | Exit Code `1` Trigger |
| --- | --- |
| `error` (default) | Fails when at least one `error`-severity diagnostic is emitted (or a target module fails to load / is missing). Warnings still print, but exit code remains `0`. |
| `all` | Fails when **any** diagnostic (`error` or `warning`) is emitted (or a target module fails to load / is missing). |

---

## Output Formats (`--format` / `LintFormat`)

### 1. `text` (default)

One diagnostic per line with file/module location, 1-based line and column (when available from source spans), severity, rule ID, and message:

```text
./mibs/MY-APP-MIB.mib:18:5: error[missing-import]: Type 'DisplayString' (used by 'myName') is not imported (available from 'SNMPv2-TC')
./mibs/MY-APP-MIB.mib: warning[unused-import]: Imported symbol 'Counter64' from 'SNMPv2-SMI' is never used
```

### 2. `json`

Pretty-printed JSON summary object:

```json
{
  "modules_checked": [
    "MY-APP-MIB"
  ],
  "error_count": 1,
  "warning_count": 1,
  "diagnostics": [
    {
      "module": "MY-APP-MIB",
      "check": "missing-import",
      "severity": "error",
      "symbol": "DisplayString",
      "message": "Type 'DisplayString' (used by 'myName') is not imported (available from 'SNMPv2-TC')",
      "file": "./mibs/MY-APP-MIB.mib",
      "line": 18,
      "column": 5
    }
  ]
}
```

Optional fields (`symbol`, `file`, `line`, `column`) are omitted when `None`.

### 3. `sarif` (OASIS SARIF 2.1.0)

Emits a standards-compliant SARIF 2.1.0 document (`$schema: "https://json.schemastore.org/sarif-2.1.0.json"`, `version: "2.1.0"`) with `tool.driver.name = "trishul-smi"`, all 12 rule definitions in `tool.driver.rules`, and `physicalLocation` (`artifactLocation.uri` with forward slashes and optional `region.startLine` / `region.startColumn`).

Compatible with GitHub Code Scanning (`github/codeql-action/upload-sarif@v3`):

```bash
tsmi lint -d ./mibs --profile strict --format sarif MY-APP-MIB > trishul-lint.sarif
```

---

## Mechanical Auto-Fix (`--fix` / `--diff`)

`apply_fixes()` performs surgical, comment-preserving edits to the module's header `IMPORTS` block:

### What It Fixes

1. **`unused-import`**: Removes unused symbols from `IMPORTS` clauses, cleans up trailing/separating commas while preserving inline `--` comments, drops `FROM <Module>` clauses that become empty, and removes the entire `IMPORTS ...;` block if no imports remain.
2. **Type-role `missing-import` (unique provider only)**: When a `SYNTAX` or `base_type` symbol is missing from `IMPORTS` and **exactly one** other loaded module in the closure defines it, appends the symbol to an existing `FROM <Provider>` clause or inserts a new `FROM <Provider>` clause (or creates an `IMPORTS` block immediately after `BEGIN` or `EXPORTS ...;`). Ambiguous multi-provider symbols are never guessed.

### Local-Only Fail-Closed Safety Policy

Auto-fix is strictly fail-closed and refuses to modify any untrusted or non-local source:
- **Local files only:** Requires `FixSource::is_local_file == true` and `local_path: Some(...)`. Modules loaded from HTTP, ZIP archives, or disk cache are skipped with a warning.
- **Canonical root containment:** Requires a non-empty `allowed_mib_dirs` list and verifies `fs::canonicalize(local_path)` starts with at least one canonicalized allowed root. When invoked via `tsmi lint`, allowed roots are the configured `--mib-dir` directories plus the parent directories of explicitly passed local file paths.
- **Atomic writes:** When `write == true` (`--fix`), writes go through a same-directory temp file + atomic rename (`atomic_write_file`).
- **Dry-run diffs (`--diff`):** Generates a standard unified diff (`--- a/<filename>` / `+++ b/<filename>` with 3 context lines) without modifying disk unless `--fix` is also passed. In `tsmi lint`, diffs print to `stdout` under `--format text` and to `stderr` under `--format json` / `--format sarif`.
- **Post-fix re-resolution:** When `tsmi lint --fix` writes any file, it reloads modified files and re-resolves the closure before emitting the final lint report and exit code.
