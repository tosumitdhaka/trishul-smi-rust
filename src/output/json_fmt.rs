//! JSON IR Schema 1.1 module emitter paired with `trishul-snmp-rust`.
//!
//! Produces deterministic, pretty-printed JSON with compact single-line
//! `oid_path` integer arrays, non-null `{}` collections, sorted/deduplicated
//! `imports`, TC-chain `enums` resolution, SMI date conversion, and permissive
//! provenance.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use serde_json::ser::{Formatter, PrettyFormatter, Serializer};

use crate::error::TrishulError;
use crate::model::{
    ClosureContext, CompileMode, Constraint, EmitOptions, MibModule, MibObject, MibType,
};
use crate::output::{
    JsonArtifactMetadata, derive_nodetypes, object_class, runtime_oid,
    starts_with_ignore_ascii_case,
};

/// Custom `serde_json` formatter that pretty-prints JSON with 2-space indentation
/// while keeping `oid_path` integer arrays on a single compact line
/// (e.g. `[1, 3, 6, 1, 2, 1, 1]`).
pub struct CompactIntArrayFormatter<'a> {
    inner: PrettyFormatter<'a>,
    in_object_key: bool,
    key_buf: [u8; 8],
    key_len: usize,
    key_overflow: bool,
    compact_next_array: bool,
    compact_depth: usize,
}

impl Default for CompactIntArrayFormatter<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl CompactIntArrayFormatter<'_> {
    /// Creates a new [`CompactIntArrayFormatter`] using 2-space indentation.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: PrettyFormatter::with_indent(b"  "),
            in_object_key: false,
            key_buf: [0; 8],
            key_len: 0,
            key_overflow: false,
            compact_next_array: false,
            compact_depth: 0,
        }
    }
}

impl Formatter for CompactIntArrayFormatter<'_> {
    fn begin_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        if self.compact_next_array || self.compact_depth > 0 {
            self.compact_next_array = false;
            self.compact_depth += 1;
            writer.write_all(b"[")
        } else {
            self.inner.begin_array(writer)
        }
    }

    fn end_array<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        if self.compact_depth > 0 {
            self.compact_depth -= 1;
            writer.write_all(b"]")
        } else {
            self.inner.end_array(writer)
        }
    }

    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if self.compact_depth > 0 {
            if first {
                Ok(())
            } else {
                writer.write_all(b", ")
            }
        } else {
            self.inner.begin_array_value(writer, first)
        }
    }

    fn end_array_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        if self.compact_depth > 0 {
            Ok(())
        } else {
            self.inner.end_array_value(writer)
        }
    }

    fn begin_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.compact_next_array = false;
        self.inner.begin_object(writer)
    }

    fn end_object<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.inner.end_object(writer)
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        first: bool,
    ) -> io::Result<()> {
        self.in_object_key = true;
        self.key_len = 0;
        self.key_overflow = false;
        self.inner.begin_object_key(writer, first)
    }

    fn end_object_key<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.in_object_key = false;
        self.inner.end_object_key(writer)
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.compact_next_array =
            !self.key_overflow && self.key_len == 8 && &self.key_buf == b"oid_path";
        self.inner.begin_object_value(writer)
    }

    fn end_object_value<W: ?Sized + io::Write>(&mut self, writer: &mut W) -> io::Result<()> {
        self.compact_next_array = false;
        self.inner.end_object_value(writer)
    }

    fn write_string_fragment<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        if self.in_object_key && !self.key_overflow {
            let frag = fragment.as_bytes();
            let remaining = self.key_buf.len() - self.key_len;
            if frag.len() > remaining {
                self.key_overflow = true;
            } else {
                self.key_buf[self.key_len..self.key_len + frag.len()].copy_from_slice(frag);
                self.key_len += frag.len();
            }
        }
        self.inner.write_string_fragment(writer, fragment)
    }
}

/// Streams `value` as pretty-printed JSON with compact single-line `oid_path` arrays into `writer`.
pub(crate) fn write_pretty_compact_json<T: Serialize, W: io::Write>(
    module_name: &str,
    value: &T,
    writer: W,
    target_path: Option<&Path>,
) -> Result<(), TrishulError> {
    let formatter = CompactIntArrayFormatter::new();
    let mut ser = Serializer::with_formatter(writer, formatter);
    value.serialize(&mut ser).map_err(|err| {
        if err.is_io() {
            TrishulError::Writer {
                module: module_name.to_owned(),
                path: target_path.map(Path::to_path_buf).unwrap_or_default(),
                source: Arc::new(io::Error::from(err)),
            }
        } else {
            TrishulError::CodeGen {
                module: module_name.to_owned(),
                message: format!("JSON serialization failed: {err}"),
            }
        }
    })
}

/// Serializes `value` to pretty-printed JSON bytes with compact single-line `oid_path` arrays.
pub(crate) fn to_pretty_compact_json_bytes<T: Serialize>(
    module_name: &str,
    value: &T,
) -> Result<Vec<u8>, TrishulError> {
    let mut buf = Vec::with_capacity(4096);
    write_pretty_compact_json(module_name, value, &mut buf, None)?;
    Ok(buf)
}

/// Converts an SMI timestamp (`YYMMDDHHMMZ` or `YYYYMMDDHHMMZ`) to ISO-8601 date (`YYYY-MM-DD`).
///
/// Two-digit years follow RFC 2578: `>= 70` maps to `19YY`, `< 70` maps to `20YY`.
/// Unparseable strings are preserved verbatim.
#[must_use]
pub fn smi_date_to_iso(raw: &str) -> String {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    let Some((year_str, rest)) = (match bytes.len() {
        11 if bytes[10] == b'Z' && bytes[..10].iter().all(u8::is_ascii_digit) => {
            Some((&trimmed[..2], &trimmed[2..10]))
        }
        13 if bytes[12] == b'Z' && bytes[..12].iter().all(u8::is_ascii_digit) => {
            Some((&trimmed[..4], &trimmed[4..12]))
        }
        _ => None,
    }) else {
        return trimmed.to_owned();
    };

    let Ok(month) = rest[0..2].parse::<u32>() else {
        return trimmed.to_owned();
    };
    let Ok(day) = rest[2..4].parse::<u32>() else {
        return trimmed.to_owned();
    };
    let Ok(hour) = rest[4..6].parse::<u32>() else {
        return trimmed.to_owned();
    };
    let Ok(minute) = rest[6..8].parse::<u32>() else {
        return trimmed.to_owned();
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return trimmed.to_owned();
    }

    let year: u32 = if year_str.len() == 2 {
        let Ok(y) = year_str.parse::<u32>() else {
            return trimmed.to_owned();
        };
        if y >= 70 { 1900 + y } else { 2000 + y }
    } else {
        let Ok(y) = year_str.parse::<u32>() else {
            return trimmed.to_owned();
        };
        y
    };

    format!("{year:04}-{month:02}-{day:02}")
}

/// Collapses runs of whitespace/newlines into single ASCII spaces and trims edges.
#[must_use]
pub(crate) fn normalize_description(text: Option<&str>) -> Option<String> {
    let raw = text?;
    let mut out = String::with_capacity(raw.len());
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Structured reference to a symbol in a module (`{ "module": "...", "object": "..." }`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct MemberRef {
    module: String,
    object: String,
}

/// Structured reference to a `TRAP-TYPE` `ENTERPRISE` target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct EnterpriseRef {
    module: Option<String>,
    object: String,
}

#[derive(Clone, Debug, Serialize)]
struct JsonRevision {
    date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[allow(clippy::option_option)]
struct JsonModuleMetadata {
    lastupdated: Option<String>,
    revisions: Vec<JsonRevision>,
    #[serde(skip_serializing_if = "Option::is_none")]
    organization: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    contactinfo: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<Option<String>>,
}

#[derive(Clone, Debug, Serialize)]
struct JsonObject {
    oid_path: Vec<u32>,
    object_type: String,
    class: String,
    syntax: Option<String>,
    max_access: Option<String>,
    status: Option<String>,
    index: Option<Vec<String>>,
    augments: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    oid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nodetype: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    constraints: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enums: Option<BTreeMap<String, i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    units: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    members: Option<Vec<MemberRef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enterprise: Option<EnterpriseRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trap_number: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct JsonType {
    class: String,
    base_type: Option<String>,
    constraints: Option<serde_json::Value>,
    display_hint: Option<String>,
    status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enums: Option<BTreeMap<String, i64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
struct JsonModulePayload {
    module: String,
    language: String,
    schema_version: String,
    producer_version: String,
    generated_by: String,
    generated_at: String,
    imports: BTreeMap<String, Vec<String>>,
    objects: BTreeMap<String, JsonObject>,
    types: BTreeMap<String, JsonType>,
    notifications: BTreeMap<String, JsonObject>,
    module_metadata: JsonModuleMetadata,
    #[serde(skip_serializing_if = "Option::is_none")]
    compile_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warnings: Option<Vec<String>>,
}

/// Builds a reverse import lookup (`symbol -> provider_module`) for `module`.
fn build_import_reverse_map(module: &MibModule) -> BTreeMap<String, String> {
    let mut rev = BTreeMap::new();
    for (imp_mod, syms) in &module.imports {
        for sym in syms {
            rev.entry(sym.clone()).or_insert_with(|| imp_mod.clone());
        }
    }
    rev
}

/// Extracts an enum/bits map from a constraint object if its `kind` is `"enum"` or `"bits"`.
fn enums_from_constraints(constraints: &[Constraint]) -> Option<BTreeMap<String, i64>> {
    for c in constraints {
        if c.kind != "enum" && c.kind != "bits" {
            continue;
        }
        let Some(arr) = c.data.as_array() else {
            continue;
        };
        let mut map = BTreeMap::new();
        for item in arr {
            if let Some(pair) = item.as_array()
                && pair.len() == 2
                && let (Some(label), Some(val)) = (pair[0].as_str(), pair[1].as_i64())
            {
                map.insert(label.to_owned(), val);
            }
        }
        if !map.is_empty() {
            return Some(map);
        }
    }
    None
}

/// Resolves `enums` for a `syntax` reference by walking local and imported
/// `TEXTUAL-CONVENTION` / type-assignment chains across `closure`, with cycle protection.
fn resolve_tc_enums(
    syntax: Option<&str>,
    module: &MibModule,
    closure: Option<&ClosureContext>,
) -> Option<BTreeMap<String, i64>> {
    let mut sym = syntax?.trim().to_owned();
    if sym.is_empty() || starts_with_ignore_ascii_case(&sym, "SEQUENCE OF") {
        return None;
    }

    let mut visited: BTreeSet<(String, String)> = BTreeSet::new();
    let mut ctx: &MibModule = module;

    while !sym.is_empty() {
        let key = (ctx.name.clone(), sym.clone());
        if !visited.insert(key) {
            return None;
        }

        if let Some(typ) = ctx.types.get(&sym) {
            if !typ.enums.is_empty() {
                return Some(typ.enums.clone());
            }
            if let Some(from_c) = enums_from_constraints(&typ.constraints) {
                return Some(from_c);
            }
            let base = typ.base_type.as_deref().map_or("", str::trim);
            if base.is_empty() || starts_with_ignore_ascii_case(base, "SEQUENCE OF") {
                return None;
            }
            sym = base.to_owned();
            continue;
        }

        let imp_map = build_import_reverse_map(ctx);
        let provider_raw = imp_map.get(&sym)?;
        let provider = closure
            .and_then(|c| c.aliases.get(provider_raw))
            .or_else(|| ctx.aliases.get(provider_raw))
            .unwrap_or(provider_raw);

        let next_mod = closure?.modules.get(provider)?;
        ctx = next_mod;
    }

    None
}

/// Converts a parsed [`Constraint`] into the Schema 1.1 JSON constraint object.
///
/// Normalizes single-bound entries in `size`/`range` unions (e.g. `16`) to
/// `[16, 16]` pairs for parity with `trishul-snmp-rust` golden bundles.
fn constraint_to_json(c: &Constraint) -> serde_json::Value {
    let data = if (c.kind == "size" || c.kind == "range")
        && let Some(items) = c.data.as_array()
    {
        let normalized: Vec<serde_json::Value> = items
            .iter()
            .map(|item| {
                if item.is_array() {
                    item.clone()
                } else {
                    serde_json::json!([item, item])
                }
            })
            .collect();
        serde_json::Value::Array(normalized)
    } else {
        c.data.clone()
    };

    serde_json::json!({
        "kind": c.kind,
        "data": data,
    })
}

/// Synthesizes a Schema 1.1 `{"kind": "enum"|"bits", "data": [[label, val], ...]}`
/// constraint object from an inline `enums` map.
fn enums_to_constraint_json(
    enums: &BTreeMap<String, i64>,
    syntax_or_base: Option<&str>,
) -> serde_json::Value {
    let kind = if syntax_or_base
        .map(str::trim)
        .is_some_and(|s| s.eq_ignore_ascii_case("BITS"))
    {
        "bits"
    } else {
        "enum"
    };
    let mut pairs: Vec<(&String, &i64)> = enums.iter().collect();
    pairs.sort_by(|(l1, v1), (l2, v2)| v1.cmp(v2).then_with(|| l1.cmp(l2)));
    let data: Vec<serde_json::Value> = pairs
        .into_iter()
        .map(|(label, val)| serde_json::json!([label, val]))
        .collect();
    serde_json::json!({
        "kind": kind,
        "data": data,
    })
}

fn build_constraints_json(
    constraints: &[Constraint],
    inline_enums: &BTreeMap<String, i64>,
    syntax_or_base: Option<&str>,
) -> Option<serde_json::Value> {
    let mut all: Vec<serde_json::Value> = constraints.iter().map(constraint_to_json).collect();
    if !inline_enums.is_empty()
        && !constraints
            .iter()
            .any(|c| c.kind == "enum" || c.kind == "bits")
    {
        all.push(enums_to_constraint_json(inline_enums, syntax_or_base));
    }

    let mut iter = all.into_iter();
    let mut primary = iter.next()?;
    let additional: Vec<serde_json::Value> = iter.collect();
    if !additional.is_empty()
        && let Some(obj) = primary.as_object_mut()
    {
        obj.insert(
            "additional".to_owned(),
            serde_json::Value::Array(additional),
        );
    }
    Some(primary)
}

fn resolve_member_ref(
    name: &str,
    this_module: &str,
    name_to_mod: &BTreeMap<String, String>,
) -> MemberRef {
    let mod_name = name_to_mod
        .get(name)
        .map_or(this_module, String::as_str)
        .to_owned();
    MemberRef {
        module: mod_name,
        object: name.to_owned(),
    }
}

fn resolve_enterprise_ref(
    enterprise: &str,
    this_module: &str,
    name_to_mod: &BTreeMap<String, String>,
) -> EnterpriseRef {
    if !enterprise.is_empty() && enterprise.bytes().all(|b| b.is_ascii_digit()) {
        EnterpriseRef {
            module: None,
            object: enterprise.to_owned(),
        }
    } else {
        let member = resolve_member_ref(enterprise, this_module, name_to_mod);
        EnterpriseRef {
            module: Some(member.module),
            object: member.object,
        }
    }
}

/// JSON IR Schema 1.1 formatter for [`MibModule`]s.
#[derive(Clone, Debug)]
pub struct JsonFormatter<'a> {
    include_texts: bool,
    metadata: JsonArtifactMetadata,
    closure: Option<&'a ClosureContext>,
    permissive: bool,
}

impl<'a> JsonFormatter<'a> {
    /// Output file suffix (`".json"`).
    pub const FILE_SUFFIX: &'static str = ".json";

    /// Creates a new [`JsonFormatter`] with default live metadata.
    #[must_use]
    pub fn new(include_texts: bool, reproducible: bool) -> Self {
        Self {
            include_texts,
            metadata: JsonArtifactMetadata::new(reproducible),
            closure: None,
            permissive: false,
        }
    }

    /// Creates a [`JsonFormatter`] configured from [`EmitOptions`].
    #[must_use]
    pub fn from_emit_options(opts: &EmitOptions) -> Self {
        Self {
            include_texts: opts.include_texts,
            metadata: JsonArtifactMetadata::from_emit_options(opts),
            closure: None,
            permissive: opts.compile_mode == CompileMode::Permissive,
        }
    }

    /// Overrides the shared [`JsonArtifactMetadata`] stamped onto emitted modules.
    #[must_use]
    pub fn with_metadata(mut self, metadata: JsonArtifactMetadata) -> Self {
        self.metadata = metadata;
        self
    }

    /// Attaches a [`ClosureContext`] for cross-module `TEXTUAL-CONVENTION` enum resolution.
    #[must_use]
    pub const fn with_closure(mut self, closure: &'a ClosureContext) -> Self {
        self.closure = Some(closure);
        self
    }

    /// Enables or disables permissive provenance emission.
    #[must_use]
    pub const fn with_permissive(mut self, permissive: bool) -> Self {
        self.permissive = permissive;
        self
    }

    /// Returns the artifact metadata used by this formatter.
    #[must_use]
    pub const fn metadata(&self) -> &JsonArtifactMetadata {
        &self.metadata
    }

    /// Serializes `module` to UTF-8 JSON IR Schema 1.1 bytes.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::CodeGen`] if serialization fails.
    pub fn format(&self, module: &MibModule) -> Result<Vec<u8>, TrishulError> {
        let payload = self.build_payload(module);
        to_pretty_compact_json_bytes(&module.name, &payload)
    }

    /// Streams `module` as UTF-8 JSON IR Schema 1.1 directly into `writer` without
    /// allocating an intermediate output byte buffer.
    pub(crate) fn format_to_writer<W: io::Write>(
        &self,
        module: &MibModule,
        writer: W,
        target_path: Option<&Path>,
    ) -> Result<(), TrishulError> {
        let payload = self.build_payload(module);
        write_pretty_compact_json(&module.name, &payload, writer, target_path)
    }

    /// Serializes `module` to a UTF-8 JSON IR Schema 1.1 `String`.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::CodeGen`] if serialization fails.
    pub fn format_string(&self, module: &MibModule) -> Result<String, TrishulError> {
        let bytes = self.format(module)?;
        String::from_utf8(bytes).map_err(|err| TrishulError::CodeGen {
            module: module.name.clone(),
            message: format!("non-UTF-8 JSON output: {err}"),
        })
    }

    fn build_payload(&self, module: &MibModule) -> JsonModulePayload {
        let nodetypes = derive_nodetypes(module);
        let name_to_mod = build_import_reverse_map(module);

        let mut imports: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (imp_mod, syms) in &module.imports {
            let mut deduped = syms.clone();
            deduped.sort();
            deduped.dedup();
            imports.insert(imp_mod.clone(), deduped);
        }

        let mut objects = BTreeMap::new();
        for (name, obj) in &module.objects {
            objects.insert(
                name.clone(),
                self.build_object(obj, module, Some(&nodetypes), &name_to_mod, false),
            );
        }

        let mut types = BTreeMap::new();
        for (name, typ) in &module.types {
            types.insert(name.clone(), self.build_type(typ));
        }

        let mut notifications = BTreeMap::new();
        for (name, notif) in &module.notifications {
            notifications.insert(
                name.clone(),
                self.build_object(notif, module, None, &name_to_mod, true),
            );
        }

        let revisions = module
            .revisions
            .iter()
            .map(|r| JsonRevision {
                date: smi_date_to_iso(&r.date),
                description: if self.include_texts {
                    normalize_description(r.description.as_deref())
                } else {
                    None
                },
            })
            .collect();

        let module_metadata = if self.include_texts {
            JsonModuleMetadata {
                lastupdated: module.lastupdated.as_deref().map(smi_date_to_iso),
                revisions,
                organization: Some(module.organization.clone()),
                contactinfo: Some(module.contactinfo.clone()),
                description: Some(normalize_description(module.description.as_deref())),
            }
        } else {
            JsonModuleMetadata {
                lastupdated: module.lastupdated.as_deref().map(smi_date_to_iso),
                revisions,
                organization: None,
                contactinfo: None,
                description: None,
            }
        };

        let is_permissive = self.permissive || module.compile_mode == CompileMode::Permissive;
        let mut combined_warnings: Vec<String> = module
            .parser_warnings
            .iter()
            .chain(module.warnings.iter())
            .cloned()
            .collect();
        combined_warnings.sort();
        combined_warnings.dedup();

        let compile_mode = if is_permissive {
            Some(CompileMode::Permissive.as_str().to_owned())
        } else {
            None
        };
        let warnings = if combined_warnings.is_empty() {
            None
        } else {
            Some(combined_warnings)
        };

        JsonModulePayload {
            module: module.name.clone(),
            language: module.language.as_str().to_owned(),
            schema_version: self.metadata.schema_version.clone(),
            producer_version: self.metadata.producer_version.clone(),
            generated_by: self.metadata.generated_by.clone(),
            generated_at: self.metadata.generated_at.clone(),
            imports,
            objects,
            types,
            notifications,
            module_metadata,
            compile_mode,
            warnings,
        }
    }

    fn build_object(
        &self,
        obj: &MibObject,
        module: &MibModule,
        nodetypes: Option<&BTreeMap<String, String>>,
        name_to_mod: &BTreeMap<String, String>,
        is_notification: bool,
    ) -> JsonObject {
        let oid = runtime_oid(obj);
        let nodetype = if is_notification
            || obj.object_type == "NOTIFICATION-TYPE"
            || obj.object_type == "TRAP-TYPE"
        {
            Some("notification".to_owned())
        } else if obj.object_type == "OBJECT-TYPE" {
            Some(
                nodetypes
                    .and_then(|nt| nt.get(&obj.name))
                    .cloned()
                    .unwrap_or_else(|| "scalar".to_owned()),
            )
        } else {
            None
        };

        let index = if obj.index.is_empty() {
            None
        } else {
            Some(obj.index.iter().map(|item| item.object.clone()).collect())
        };

        let constraints =
            build_constraints_json(&obj.constraints, &obj.enums, obj.syntax.as_deref());

        let enums = if !obj.enums.is_empty() {
            Some(obj.enums.clone())
        } else if let Some(from_c) = enums_from_constraints(&obj.constraints) {
            Some(from_c)
        } else if obj.object_type == "OBJECT-TYPE" {
            resolve_tc_enums(obj.syntax.as_deref(), module, self.closure)
        } else {
            None
        };

        let members = if obj.members.is_empty() {
            None
        } else {
            Some(
                obj.members
                    .iter()
                    .map(|m| resolve_member_ref(m, &module.name, name_to_mod))
                    .collect(),
            )
        };

        let enterprise = obj
            .enterprise
            .as_deref()
            .map(|ent| resolve_enterprise_ref(ent, &module.name, name_to_mod));

        let description = if self.include_texts {
            normalize_description(obj.description.as_deref())
        } else {
            None
        };

        JsonObject {
            oid_path: obj.oid_path.clone(),
            object_type: obj.object_type.clone(),
            class: object_class(&obj.object_type),
            syntax: obj.syntax.clone(),
            max_access: obj.max_access.clone(),
            status: obj.status.clone(),
            index,
            augments: obj.augments.clone(),
            oid,
            nodetype,
            constraints,
            enums,
            units: obj.units.clone(),
            members,
            enterprise,
            trap_number: obj.trap_number,
            description,
        }
    }

    fn build_type(&self, typ: &MibType) -> JsonType {
        let constraints =
            build_constraints_json(&typ.constraints, &typ.enums, typ.base_type.as_deref());
        let enums = if typ.enums.is_empty() {
            enums_from_constraints(&typ.constraints)
        } else {
            Some(typ.enums.clone())
        };
        let description = if self.include_texts {
            normalize_description(typ.description.as_deref())
        } else {
            None
        };

        JsonType {
            class: typ.json_class().to_owned(),
            base_type: typ.base_type.clone(),
            constraints,
            display_hint: typ.display_hint.clone(),
            status: typ.status.clone(),
            enums,
            description,
        }
    }
}

/// Emits a single [`MibModule`] as a Schema 1.1 JSON string using the given closure and options.
///
/// # Errors
///
/// Returns [`TrishulError::CodeGen`] if serialization fails.
pub fn emit_module_json(
    module: &MibModule,
    closure: &ClosureContext,
    opts: &EmitOptions,
) -> Result<String, TrishulError> {
    JsonFormatter::from_emit_options(opts)
        .with_closure(closure)
        .format_string(module)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn smi_date_conversion_cases() {
        assert_eq!(smi_date_to_iso("200006140000Z"), "2000-06-14");
        assert_eq!(smi_date_to_iso("202601010000Z"), "2026-01-01");
        assert_eq!(smi_date_to_iso("9511090000Z"), "1995-11-09");
        assert_eq!(smi_date_to_iso("9912160000Z"), "1999-12-16");
        assert_eq!(smi_date_to_iso("0003060000Z"), "2000-03-06");
        assert_eq!(smi_date_to_iso("7001010000Z"), "1970-01-01");
        assert_eq!(smi_date_to_iso("6912312359Z"), "2069-12-31");
        // Unparseable dates preserved verbatim
        assert_eq!(smi_date_to_iso("not-a-date"), "not-a-date");
        assert_eq!(smi_date_to_iso("202613010000Z"), "202613010000Z");
    }

    #[test]
    fn description_whitespace_collapsing() {
        assert_eq!(
            normalize_description(Some("  hello\n\t  world \r\n  foo  ")),
            Some("hello world foo".to_owned())
        );
        assert_eq!(normalize_description(Some("   \n\t  ")), None);
        assert_eq!(normalize_description(None), None);
    }

    #[test]
    fn compact_oid_path_formatter_single_line() {
        #[allow(clippy::struct_field_names)]
        #[derive(Serialize)]
        struct Sample {
            oid_path: Vec<u32>,
            names: Vec<&'static str>,
            empty: Vec<u32>,
        }
        let sample = Sample {
            oid_path: vec![1, 3, 6, 1, 2, 1],
            names: vec!["a", "b"],
            empty: vec![],
        };
        let bytes = to_pretty_compact_json_bytes("TEST", &sample).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(
            text.contains("\"oid_path\": [1, 3, 6, 1, 2, 1]"),
            "got:\n{text}"
        );
        // Non-oid_path arrays remain pretty-printed
        assert!(text.contains("\"names\": [\n"), "got:\n{text}");
    }

    #[test]
    fn format_to_writer_maps_io_error_to_trishul_writer_error() {
        struct FailingWriter;
        impl io::Write for FailingWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "simulated disk full",
                ))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let module = MibModule {
            name: "IO-ERR-MIB".to_owned(),
            ..Default::default()
        };
        let formatter = JsonFormatter::new(true, true);
        let path = Path::new("/tmp/io-err-mib.json");
        let err = formatter
            .format_to_writer(&module, FailingWriter, Some(path))
            .unwrap_err();
        assert!(
            matches!(
                err,
                TrishulError::Writer {
                    ref module,
                    path: ref err_path,
                    ref source,
                } if module == "IO-ERR-MIB"
                    && err_path == path
                    && source.kind() == io::ErrorKind::BrokenPipe
            ),
            "expected TrishulError::Writer(BrokenPipe), got: {err:?}"
        );
    }

    #[test]
    fn build_constraints_json_preserves_secondary_and_inline_enums() {
        let size = Constraint {
            kind: "size".to_owned(),
            data: serde_json::json!([1, 16]),
        };
        let range = Constraint {
            kind: "range".to_owned(),
            data: serde_json::json!([[0, 10]]),
        };
        let mut inline_enums = BTreeMap::new();
        inline_enums.insert("up".to_owned(), 1);
        inline_enums.insert("down".to_owned(), 2);

        // Single constraint remains a flat object (Schema 1.1 parity).
        let single =
            build_constraints_json(std::slice::from_ref(&size), &BTreeMap::new(), None).unwrap();
        assert_eq!(single["kind"], "size");
        assert!(single.get("additional").is_none());

        // Secondary constraints and inline enums are preserved under "additional".
        let combined =
            build_constraints_json(&[size, range], &inline_enums, Some("INTEGER")).unwrap();
        assert_eq!(combined["kind"], "size");
        let additional = combined["additional"].as_array().unwrap();
        assert_eq!(additional.len(), 2);
        assert_eq!(additional[0]["kind"], "range");
        assert_eq!(additional[1]["kind"], "enum");

        // An existing enum constraint is not duplicated from inline_enums.
        let enum_c = Constraint {
            kind: "enum".to_owned(),
            data: serde_json::json!([["up", 1], ["down", 2]]),
        };
        let deduped = build_constraints_json(
            std::slice::from_ref(&enum_c),
            &inline_enums,
            Some("INTEGER"),
        )
        .unwrap();
        assert_eq!(deduped["kind"], "enum");
        assert!(deduped.get("additional").is_none());
    }

    #[test]
    fn compact_oid_path_formatter_handles_long_and_prefix_keys() {
        #[derive(Serialize)]
        #[allow(clippy::struct_field_names)]
        struct Sample {
            oid_path: Vec<u32>,
            oid_path_extra: Vec<u32>,
            oid_: Vec<u32>,
        }
        let sample = Sample {
            oid_path: vec![1, 3, 6],
            oid_path_extra: vec![1, 2],
            oid_: vec![3, 4],
        };
        let bytes = to_pretty_compact_json_bytes("TEST", &sample).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("\"oid_path\": [1, 3, 6]"), "got:\n{text}");
        assert!(
            text.contains("\"oid_path_extra\": [\n"),
            "long key should stay pretty-printed, got:\n{text}"
        );
        assert!(
            text.contains("\"oid_\": [\n"),
            "prefix key should stay pretty-printed, got:\n{text}"
        );
    }

    #[test]
    fn compact_oid_path_formatter_handles_fragmented_keys() {
        let mut fmt = CompactIntArrayFormatter::new();
        let mut out = Vec::new();
        fmt.begin_object(&mut out).unwrap();

        // Fragmented "oid_" + "path" should compact the array to a single line.
        fmt.begin_object_key(&mut out, true).unwrap();
        fmt.begin_string(&mut out).unwrap();
        fmt.write_string_fragment(&mut out, "oid_").unwrap();
        fmt.write_string_fragment(&mut out, "path").unwrap();
        fmt.end_string(&mut out).unwrap();
        fmt.end_object_key(&mut out).unwrap();
        fmt.begin_object_value(&mut out).unwrap();
        fmt.begin_array(&mut out).unwrap();
        fmt.begin_array_value(&mut out, true).unwrap();
        fmt.write_u32(&mut out, 1).unwrap();
        fmt.end_array_value(&mut out).unwrap();
        fmt.begin_array_value(&mut out, false).unwrap();
        fmt.write_u32(&mut out, 3).unwrap();
        fmt.end_array_value(&mut out).unwrap();
        fmt.begin_array_value(&mut out, false).unwrap();
        fmt.write_u32(&mut out, 6).unwrap();
        fmt.end_array_value(&mut out).unwrap();
        fmt.end_array(&mut out).unwrap();
        fmt.end_object_value(&mut out).unwrap();

        // Fragmented "oid_" + "path_extra" overflows the 8-byte buffer and stays pretty-printed.
        fmt.begin_object_key(&mut out, false).unwrap();
        fmt.begin_string(&mut out).unwrap();
        fmt.write_string_fragment(&mut out, "oid_").unwrap();
        fmt.write_string_fragment(&mut out, "path_extra").unwrap();
        fmt.end_string(&mut out).unwrap();
        fmt.end_object_key(&mut out).unwrap();
        fmt.begin_object_value(&mut out).unwrap();
        fmt.begin_array(&mut out).unwrap();
        fmt.begin_array_value(&mut out, true).unwrap();
        fmt.write_u32(&mut out, 1).unwrap();
        fmt.end_array_value(&mut out).unwrap();
        fmt.begin_array_value(&mut out, false).unwrap();
        fmt.write_u32(&mut out, 2).unwrap();
        fmt.end_array_value(&mut out).unwrap();
        fmt.end_array(&mut out).unwrap();
        fmt.end_object_value(&mut out).unwrap();

        fmt.end_object(&mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("\"oid_path\": [1, 3, 6]"), "got:\n{text}");
        assert!(
            text.contains("\"oid_path_extra\": [\n"),
            "fragmented overflow key should stay pretty-printed, got:\n{text}"
        );
    }
}
