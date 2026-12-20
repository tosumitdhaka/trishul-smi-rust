# JSON IR Schema 1.1 & Bundle Sidecars

`trishul-smi` compiles SMIv1 and SMIv2 MIB modules into deterministic **JSON IR Schema 1.1** files (`<MODULE>.json`) and optional bundle sidecars (`manifest.json` and `oid_index.json`).

This schema is shared verbatim with **`trishul-snmp-rust` (`v0.2.3+`)** and **Python `trishul-snmp` / `trishul-smi`**, allowing Rust-compiled bundles to be consumed directly at runtime.

---

## Module Artifact (`<MODULE>.json`)

Every compiled MIB module is emitted as a pretty-printed UTF-8 JSON file (2-space indentation) using `CompactIntArrayFormatter`, which keeps every `"oid_path"` array on a **single compact line** (e.g., `[1, 3, 6, 1, 2, 1, 2, 1]`) while pretty-printing all other arrays and objects.

### Top-Level Fields

| Field | Type | Always Present? | Description |
| --- | --- | :---: | --- |
| `module` | `string` | Yes | Declared MIB module name from `<Name> DEFINITIONS ::= BEGIN`. |
| `language` | `"SMIv1" \| "SMIv2"` | Yes | Auto-detected SMI specification dialect. |
| `schema_version` | `"1.1"` | Yes | Constant `JSON_IR_SCHEMA_VERSION = "1.1"`. |
| `producer_version` | `string` | Yes | Producer version string (e.g., `"trishul-smi/0.1.0"`). |
| `generated_by` | `"trishul-smi"` | Yes | Constant `GENERATED_BY = "trishul-smi"` required by `trishul-snmp-rust`. |
| `generated_at` | `string` | Yes | UTC ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SSZ`), or `"1970-01-01T00:00:00Z"` when `--reproducible` is set. |
| `imports` | `object` (`module -> string[]`) | Yes | Sorted map of imported module names to sorted, deduplicated symbol lists (non-null `{}` when empty). |
| `objects` | `object` (`name -> JsonObject`) | Yes | Sorted map of all parsed `OBJECT-TYPE`, `MODULE-IDENTITY`, `OBJECT-IDENTITY`, `OBJECT IDENTIFIER`, `OBJECT-GROUP`, `NOTIFICATION-GROUP`, `MODULE-COMPLIANCE`, and `AGENT-CAPABILITIES` definitions (non-null `{}` when empty). |
| `types` | `object` (`name -> JsonType`) | Yes | Sorted map of `TEXTUAL-CONVENTION` and ASN.1 type assignments (non-null `{}` when empty). |
| `notifications` | `object` (`name -> JsonObject`) | Yes | Sorted map of `NOTIFICATION-TYPE` and SMIv1 `TRAP-TYPE` definitions (non-null `{}` when empty). |
| `module_metadata` | `JsonModuleMetadata` | Yes | `MODULE-IDENTITY` metadata (`lastupdated`, `revisions`, and optional text fields). |
| `compile_mode` | `"permissive"` | Only in permissive mode | Omitted in strict mode; set to `"permissive"` when compiled with `--permissive` / `CompileMode::Permissive`. |
| `warnings` | `string[]` | Only when non-empty | Sorted, deduplicated parser and resolver warnings for this module. |

> **Where are compliances and groups stored?**
> `OBJECT-GROUP`, `NOTIFICATION-GROUP`, `MODULE-COMPLIANCE`, and `AGENT-CAPABILITIES` definitions are emitted inside the **`objects`** map (not separate top-level keys), identified by their `object_type` and `class` fields (`"objectgroup"`, `"notificationgroup"`, `"modulecompliance"`, `"agentcapabilities"`). Group member lists are emitted in each entry's `members` array (`[{ "module": "...", "object": "..." }]`).

---

### `objects` & `notifications` Entry Schema (`JsonObject`)

| Field | Type | Presence | Description |
| --- | --- | --- | --- |
| `oid_path` | `u32[]` | Always | Numeric OID arc path on a single compact line (empty `[]` if unresolved). Authoritative source for `oid`. |
| `object_type` | `string` | Always | Raw SMI macro/definition keyword (e.g., `"OBJECT-TYPE"`, `"NOTIFICATION-TYPE"`, `"TRAP-TYPE"`, `"OBJECT-GROUP"`, `"MODULE-COMPLIANCE"`). |
| `class` | `string` | Always | Canonical lowercase class derived from `object_type` (see mapping table below). |
| `syntax` | `string \| null` | Always | `SYNTAX` expression, or `null` if not applicable. |
| `max_access` | `string \| null` | Always | `MAX-ACCESS` or SMIv1 `ACCESS` value, or `null`. |
| `status` | `string \| null` | Always | `STATUS` value, or `null`. |
| `index` | `string[] \| null` | Always | Ordered list of `INDEX` object names for table rows, or `null`. |
| `augments` | `string \| null` | Always | `AUGMENTS` target row name, or `null`. |
| `oid` | `string` | Omitted if unresolved | Dotted-decimal OID string derived strictly from `oid_path` (e.g., `"1.3.6.1.2.1.2.2.1.1"`). |
| `nodetype` | `string` | Omitted if non-node | Structural role: `"scalar"`, `"table"`, `"row"`, or `"column"` for `OBJECT-TYPE`; `"notification"` for `NOTIFICATION-TYPE` and `TRAP-TYPE`. |
| `constraints` | `object` | Omitted if none | `{"kind": "size"\|"range"\|"subtype"\|"enum"\|"bits", "data": ...}`. Single-bound `size`/`range` entries (e.g., `16`) are normalized to `[16, 16]` pairs. When multiple constraints or a non-enum constraint plus inline `enum`/`bits` values are present, secondary entries are preserved under an optional `"additional": [...]` array. |
| `enums` | `object` (`label -> i64`) | Omitted if none | Named integer or `BITS` map. For `OBJECT-TYPE`, resolved automatically across local and imported `TEXTUAL-CONVENTION` / type-assignment chains with cycle protection. |
| `units` | `string` | Omitted if none | `UNITS` clause string. |
| `members` | `MemberRef[]` | Omitted if empty | `[{"module": "...", "object": "..."}]` for `OBJECT-GROUP`, `NOTIFICATION-GROUP`, and `NOTIFICATION-TYPE` `OBJECTS`. |
| `enterprise` | `EnterpriseRef` | Omitted if none | `{"module": "..." \| null, "object": "..."}` for SMIv1 `TRAP-TYPE` `ENTERPRISE`. |
| `trap_number` | `u32` | Omitted if none | Numeric trap ID for SMIv1 `TRAP-TYPE`. |
| `description` | `string` | Omitted if none or `--no-texts` | Whitespace-collapsed `DESCRIPTION` text. |

#### `object_type` → `class` Mapping

| SMI `object_type` | JSON IR `class` |
| --- | --- |
| `OBJECT-TYPE` | `objecttype` |
| `MODULE-IDENTITY` | `moduleidentity` |
| `OBJECT-IDENTITY` | `objectidentity` |
| `NOTIFICATION-TYPE` | `notificationtype` |
| `TRAP-TYPE` | `traptype` |
| `OBJECT-GROUP` | `objectgroup` |
| `NOTIFICATION-GROUP` | `notificationgroup` |
| `MODULE-COMPLIANCE` | `modulecompliance` |
| `AGENT-CAPABILITIES` | `agentcapabilities` |
| `OBJECT IDENTIFIER` | `objectidentifier` |

---

### `types` Entry Schema (`JsonType`)

| Field | Type | Presence | Description |
| --- | --- | --- | --- |
| `class` | `"textualconvention" \| "typeassignment"` | Always | `"textualconvention"` for `TEXTUAL-CONVENTION`, `"typeassignment"` for plain ASN.1 type assignments. |
| `base_type` | `string \| null` | Always | Underlying base type expression. |
| `constraints` | `object \| null` | Always | Normalized constraint object (`size`/`range`/`enum`/`bits`/`subtype`) or `null`. |
| `display_hint` | `string \| null` | Always | `DISPLAY-HINT` format string, or `null`. |
| `status` | `string \| null` | Always | `STATUS` value, or `null`. |
| `enums` | `object` (`label -> i64`) | Omitted if none | Named integer or `BITS` map. |
| `description` | `string` | Omitted if none or `--no-texts` | Whitespace-collapsed `DESCRIPTION` text. |

---

### `module_metadata` Schema (`JsonModuleMetadata`)

| Field | Type | Presence | Description |
| --- | --- | --- | --- |
| `lastupdated` | `string \| null` | Always | ISO-8601 date (`YYYY-MM-DD`) converted from SMI `YYMMDDHHMMZ` / `YYYYMMDDHHMMZ` (`>= 70` → `19YY`, `< 70` → `20YY`; unparseable dates preserved verbatim). |
| `revisions` | `JsonRevision[]` | Always | List of `{"date": "YYYY-MM-DD", "description"?: "..."}` entries (`description` omitted when `--no-texts` or absent). |
| `organization` | `string \| null` | Omitted under `--no-texts` | `ORGANIZATION` string from `MODULE-IDENTITY`. |
| `contactinfo` | `string \| null` | Omitted under `--no-texts` | `CONTACT-INFO` string from `MODULE-IDENTITY`. |
| `description` | `string \| null` | Omitted under `--no-texts` | Whitespace-collapsed module `DESCRIPTION`. |

---

### `--no-texts` and `--reproducible`

- **`--no-texts`** (`CompilerConfig::no_texts = true`): Strips `description` from objects, notifications, types, and revisions, and omits `organization`, `contactinfo`, and `description` from `module_metadata`. Significantly reduces bundle size for embedded or low-memory SNMP runtimes.
- **`--reproducible`** (`CompilerConfig::reproducible = true`): Pins `generated_at` to `"1970-01-01T00:00:00Z"` across all module JSON files and sidecars. Combined with deterministic `BTreeMap` key ordering and sorted `imports`/`warnings`, identical inputs always produce byte-identical outputs.

### Example Module Fragment

```json
{
  "module": "DEMO-MIB",
  "language": "SMIv2",
  "schema_version": "1.1",
  "producer_version": "trishul-smi/0.1.0",
  "generated_by": "trishul-smi",
  "generated_at": "1970-01-01T00:00:00Z",
  "imports": {
    "SNMPv2-SMI": [
      "Integer32",
      "OBJECT-TYPE",
      "enterprises"
    ]
  },
  "objects": {
    "demoVal": {
      "oid_path": [1, 3, 6, 1, 4, 1, 99999, 1],
      "object_type": "OBJECT-TYPE",
      "class": "objecttype",
      "syntax": "Integer32",
      "max_access": "read-only",
      "status": "current",
      "index": null,
      "augments": null,
      "oid": "1.3.6.1.4.1.99999.1",
      "nodetype": "scalar",
      "description": "Demo scalar."
    }
  },
  "types": {},
  "notifications": {},
  "module_metadata": {
    "lastupdated": null,
    "revisions": []
  }
}
```

---

## Bundle Sidecars

Sidecars are optional, additive metadata files written into `--output-dir` alongside compiled `<MODULE>.json` files.

### `manifest.json` (`--emit-manifest`)

Inventory of all modules emitted in the bundle, sorted deterministically by `(module, file)`. Every filename is validated to be a safe single-segment basename (rejecting `/`, `\`, `..`, `:`, `.`, NUL, and control characters).

```json
{
  "schema_version": "1.1",
  "producer_version": "trishul-smi/0.1.0",
  "generated_by": "trishul-smi",
  "generated_at": "1970-01-01T00:00:00Z",
  "modules": [
    {
      "module": "IF-MIB",
      "file": "IF-MIB.json"
    },
    {
      "module": "VENDOR-MIB",
      "file": "VENDOR-MIB.json",
      "compile_mode": "permissive",
      "warning_count": 2
    }
  ],
  "sidecars": {
    "oid_index": "oid_index.json"
  }
}
```

- `compile_mode` and `warning_count` appear only on modules compiled in permissive mode.
- `sidecars` appears only when `--emit-oid-index` is also enabled.

### `oid_index.json` (`--emit-oid-index`)

Flat OID lookup accelerator mapping dotted-decimal OIDs to owning module metadata.

```json
{
  "schema_version": "1.1",
  "producer_version": "trishul-smi/0.1.0",
  "generated_by": "trishul-smi",
  "generated_at": "1970-01-01T00:00:00Z",
  "oids": {
    "1.3.6.1.2.1.2": {
      "module": "IF-MIB",
      "object": "interfaces",
      "class": "objectidentifier",
      "object_type": "OBJECT IDENTIFIER"
    },
    "1.3.6.1.2.1.2.1": {
      "module": "IF-MIB",
      "object": "ifNumber",
      "class": "objecttype",
      "object_type": "OBJECT-TYPE",
      "nodetype": "scalar"
    },
    "1.3.6.1.2.1.10": {
      "module": "IF-MIB",
      "object": "transmission",
      "class": "objectidentifier",
      "object_type": "OBJECT IDENTIFIER"
    }
  }
}
```

Key guarantees:
- **Strict numeric OID ordering:** Keys in `"oids"` are ordered by numeric arc tuple (`Vec<u32>`), so `"1.3.6.1.2.1.2"` and `"1.3.6.1.2.1.9"` precede `"1.3.6.1.2.1.10"` and `"1.3.6.1.2.1.100"` (not lexicographical string order).
- **Ambiguity safety:** If two or more definitions across the bundle resolve to the same numeric OID, that OID is omitted from `oid_index.json` and a warning listing the conflicting modules is recorded so runtime reverse lookups never silently pick an arbitrary winner.
- **`nodetype` field:** Present for `OBJECT-TYPE` entries (`"scalar"`, `"table"`, `"row"`, `"column"`); omitted for non-`OBJECT-TYPE` entries.

---

## Integration Notes for `trishul-snmp-rust`

When building MIB bundles for `trishul-snmp-rust` (`v0.2.3+`):

1. Always emit both sidecars (`--emit-manifest --emit-oid-index`) so `trishul-snmp-rust`'s MIB loader can discover the bundle inventory and accelerate OID-to-module resolution.
2. Add `--no-texts` for production polling agents or container images where `DESCRIPTION` prose is not needed at runtime.
3. Add `--reproducible` in CI pipelines so version-controlled or artifact-stored bundles produce clean diffs only when MIB semantics actually change.
4. `oid` and `oid_path` are guaranteed never to diverge (`oid` is always formatted directly from `oid_path`), and `objects`, `types`, `notifications`, and `imports` are guaranteed to be non-null JSON objects `{}`.
