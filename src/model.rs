//! Core data models for parsed MIBs, dependency graphs, validation, and compilation results.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Byte-offset span within a MIB source buffer.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Span {
    /// Inclusive start byte offset.
    pub start: u32,
    /// Exclusive end byte offset.
    pub end: u32,
}

/// Detected SMI specification dialect.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MibLanguage {
    /// RFC 1155 / 1212 / 1215 `SMIv1`.
    SmiV1,
    /// RFC 2578 / 2579 / 2580 `SMIv2`.
    #[default]
    SmiV2,
}

impl MibLanguage {
    /// Returns the canonical string label (`"SMIv1"` or `"SMIv2"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SmiV1 => "SMIv1",
            Self::SmiV2 => "SMIv2",
        }
    }
}

impl fmt::Display for MibLanguage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Parser strictness mode.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CompileMode {
    /// Enforce RFC 2578/2579/2580 strictly (default).
    #[default]
    Strict,
    /// Rescue known vendor MIB quirks while recording parser warnings.
    Permissive,
}

impl CompileMode {
    /// Returns the canonical lowercase string (`"strict"` or `"permissive"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Permissive => "permissive",
        }
    }
}

impl fmt::Display for CompileMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A `REVISION` entry in a `MODULE-IDENTITY` block.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Revision {
    /// Raw or normalized revision timestamp string.
    pub date: String,
    /// Optional revision description text.
    pub description: Option<String>,
}

/// An entry in an `OBJECT-TYPE` `INDEX` clause.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IndexItem {
    /// Referenced index object name.
    pub object: String,
    /// Whether the `IMPLIED` modifier was specified.
    pub implied: bool,
}

/// A syntax constraint (`size`, `range`, or `subtype`).
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Constraint {
    /// Constraint kind (`"size"`, `"range"`, or `"subtype"`).
    pub kind: String,
    /// Structured constraint payload.
    pub data: serde_json::Value,
}

/// Provenance record for a duplicate enum or `BITS` label encountered during parsing.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DuplicateEnumLabel {
    /// Name of the enclosing object, textual convention, or type assignment.
    pub owner: String,
    /// Duplicated enum or `BITS` label name.
    pub label: String,
    /// Value of the earlier occurrence of `label`.
    pub first_value: i64,
    /// Value of the duplicate occurrence of `label`.
    pub duplicate_value: i64,
    /// Source byte span of the duplicate label token, if available.
    #[serde(default)]
    pub span: Option<Span>,
}

/// A parsed MIB object, OID assignment, notification, or trap definition.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MibObject {
    /// Symbol name of the object or notification.
    pub name: String,
    /// Dotted-decimal OID string once resolved (e.g., `"1.3.6.1.2.1.2.1"`).
    pub oid: Option<String>,
    /// Numeric OID arc path once resolved.
    pub oid_path: Vec<u32>,
    /// SMI macro/definition keyword (e.g., `"OBJECT-TYPE"`, `"NOTIFICATION-TYPE"`).
    pub object_type: String,
    /// Inferred node classification (`"scalar"`, `"table"`, `"row"`, `"column"`, `"notification"`).
    pub nodetype: Option<String>,
    /// `SYNTAX` type expression, if applicable.
    pub syntax: Option<String>,
    /// `MAX-ACCESS` or `ACCESS` value.
    pub max_access: Option<String>,
    /// `STATUS` value.
    pub status: Option<String>,
    /// `DESCRIPTION` text.
    pub description: Option<String>,
    /// `REFERENCE` text.
    pub reference: Option<String>,
    /// `INDEX` items for table row entries.
    pub index: Vec<IndexItem>,
    /// `AUGMENTS` target row name, if specified.
    pub augments: Option<String>,
    /// Unresolved symbolic OID parent identifier.
    pub oid_parent: Option<String>,
    /// Trailing numeric sub-identifiers relative to `oid_parent`.
    pub oid_subids: Vec<u32>,
    /// Syntax constraints (`SIZE`, range, etc.).
    pub constraints: Vec<Constraint>,
    /// Named integer enumerations or `BITS` labels.
    pub enums: BTreeMap<String, i64>,
    /// `UNITS` string.
    pub units: Option<String>,
    /// Member object names for `OBJECT-GROUP`, `NOTIFICATION-GROUP`, or `NOTIFICATION-TYPE` `OBJECTS`.
    pub members: Vec<String>,
    /// `ENTERPRISE` identifier for `SMIv1` `TRAP-TYPE`.
    pub enterprise: Option<String>,
    /// Numeric trap identifier for `SMIv1` `TRAP-TYPE`.
    pub trap_number: Option<u32>,
    /// Raw `DEFVAL` clause text.
    pub defval: Option<String>,
    /// Source byte span of the definition.
    pub span: Span,
}

/// A parsed `TEXTUAL-CONVENTION` or ASN.1 type assignment.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MibType {
    /// Defined type name.
    pub name: String,
    /// Underlying base type name.
    pub base_type: Option<String>,
    /// Syntax constraints attached to the type.
    pub constraints: Vec<Constraint>,
    /// Named integer enumerations or `BITS` labels.
    pub enums: BTreeMap<String, i64>,
    /// `DESCRIPTION` text.
    pub description: Option<String>,
    /// `DISPLAY-HINT` format string.
    pub display_hint: Option<String>,
    /// `STATUS` value.
    pub status: Option<String>,
    /// `true` for `TEXTUAL-CONVENTION`, `false` for plain type assignments.
    pub is_textual_convention: bool,
    /// Source byte span of the definition.
    pub span: Span,
}

impl MibType {
    /// Returns the JSON IR `class` string (`"textualconvention"` or `"typeassignment"`).
    #[must_use]
    pub const fn json_class(&self) -> &'static str {
        if self.is_textual_convention {
            "textualconvention"
        } else {
            "typeassignment"
        }
    }
}

/// In-memory representation of a single parsed MIB module.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MibModule {
    /// Declared module name from `<Name> DEFINITIONS ::= BEGIN`.
    pub name: String,
    /// Detected SMI language dialect.
    pub language: MibLanguage,
    /// `IMPORTS` map from imported module name to imported symbol names.
    pub imports: BTreeMap<String, Vec<String>>,
    /// Parsed objects, OIDs, groups, and compliances keyed by symbol name.
    pub objects: BTreeMap<String, MibObject>,
    /// Parsed `TEXTUAL-CONVENTION` and type assignments keyed by type name.
    pub types: BTreeMap<String, MibType>,
    /// Parsed `NOTIFICATION-TYPE` and `TRAP-TYPE` definitions keyed by symbol name.
    pub notifications: BTreeMap<String, MibObject>,
    /// `ORGANIZATION` metadata from `MODULE-IDENTITY`.
    pub organization: Option<String>,
    /// `CONTACT-INFO` metadata from `MODULE-IDENTITY`.
    pub contactinfo: Option<String>,
    /// `LAST-UPDATED` timestamp from `MODULE-IDENTITY`.
    pub lastupdated: Option<String>,
    /// `REVISION` entries from `MODULE-IDENTITY`.
    pub revisions: Vec<Revision>,
    /// Module-level `DESCRIPTION` from `MODULE-IDENTITY`.
    pub description: Option<String>,
    /// General compilation/resolution warnings.
    pub warnings: Vec<String>,
    /// Parser-level warnings (e.g., permissive rescues).
    pub parser_warnings: Vec<String>,
    /// Compilation mode used when parsing this module.
    #[serde(default)]
    pub compile_mode: CompileMode,
    /// Alias mappings (`requested_name -> declared_name`) for misnamed files.
    pub aliases: BTreeMap<String, String>,
    /// Symbols defined inside stripped `MACRO..END` blocks.
    pub macro_body_symbols: BTreeSet<String>,
    /// Symbols referenced across object/type clauses for linter checks.
    pub referenced_symbols: BTreeSet<String>,
    /// Duplicate enum or `BITS` labels recorded during parsing for semantic linting.
    #[serde(default)]
    pub duplicate_enum_labels: Vec<DuplicateEnumLabel>,
}

/// Resolved import closure across all loaded modules.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClosureContext {
    /// Loaded modules keyed by declared module name.
    pub modules: BTreeMap<String, MibModule>,
    /// Global alias mappings (`requested_name -> declared_name`).
    pub aliases: BTreeMap<String, String>,
}

/// Result of topological dependency sorting and cycle detection.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TopoResult {
    /// Modules in deterministic dependency order.
    pub ordered: Vec<String>,
    /// Strongly connected components representing dependency cycles.
    pub cycles: Vec<Vec<String>>,
}

/// Result of structural validation (`tsmi check` / `validate_mib`).
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ValidationResult {
    /// `true` if the file parsed cleanly.
    pub valid: bool,
    /// Filesystem path that was checked.
    pub path: PathBuf,
    /// Declared module name, if parsed.
    pub module_name: Option<String>,
    /// Detected SMI dialect, if parsed.
    pub dialect: Option<MibLanguage>,
    /// Non-fatal warnings recorded during validation.
    pub warnings: Vec<String>,
    /// Formatted error message when `valid == false`.
    pub error: Option<String>,
    /// Optional remediation hint.
    pub hint: Option<String>,
}

/// Options controlling JSON IR v1.1 emission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmitOptions {
    /// Whether to include `DESCRIPTION`, `ORGANIZATION`, `CONTACT-INFO`, and revision descriptions.
    pub include_texts: bool,
    /// Whether to emit [`crate::constants::REPRODUCIBLE_GENERATED_AT`] instead of the current UTC time.
    pub reproducible: bool,
    /// Compilation mode recorded in permissive provenance.
    pub compile_mode: CompileMode,
    /// Producer version string (e.g., `"trishul-smi/0.1.0"`).
    pub producer_version: String,
}

impl Default for EmitOptions {
    fn default() -> Self {
        Self {
            include_texts: true,
            reproducible: false,
            compile_mode: CompileMode::Strict,
            producer_version: crate::version::get_producer_version(),
        }
    }
}

/// Compilation outcome status for a single module.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CompileStatus {
    /// Freshly compiled from source.
    Compiled,
    /// Served from disk cache.
    Cached,
    /// Failed due to parse, I/O, or emission error.
    Failed,
    /// Module or dependency could not be found.
    #[default]
    Missing,
}

/// Per-module result returned by the high-level compiler.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CompileResult {
    /// Module name.
    pub name: String,
    /// Outcome status.
    pub status: CompileStatus,
    /// Paths to written output files.
    pub output_paths: Vec<PathBuf>,
    /// Non-fatal warnings encountered.
    pub warnings: Vec<String>,
    /// Error message when `status == CompileStatus::Failed`.
    pub error: Option<String>,
    /// `true` if compiled solely as a transitive dependency.
    pub is_dependency: bool,
    /// Unresolved dependency names.
    pub missing_dependencies: Vec<String>,
    /// Source origin (file path, ZIP entry, or URL).
    pub source_path: Option<String>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn span_is_eight_bytes() {
        assert_eq!(std::mem::size_of::<Span>(), 8);
    }

    #[test]
    fn language_and_compile_mode_strings() {
        assert_eq!(MibLanguage::SmiV1.as_str(), "SMIv1");
        assert_eq!(MibLanguage::SmiV2.as_str(), "SMIv2");
        assert_eq!(MibLanguage::SmiV1.to_string(), "SMIv1");
        assert_eq!(CompileMode::Strict.as_str(), "strict");
        assert_eq!(CompileMode::Permissive.as_str(), "permissive");
        assert_eq!(CompileMode::Permissive.to_string(), "permissive");
    }

    #[test]
    fn mib_type_json_class() {
        let tc = MibType {
            name: "DisplayString".to_owned(),
            is_textual_convention: true,
            ..Default::default()
        };
        assert_eq!(tc.json_class(), "textualconvention");

        let ta = MibType {
            name: "MyInt".to_owned(),
            is_textual_convention: false,
            ..Default::default()
        };
        assert_eq!(ta.json_class(), "typeassignment");
    }

    #[test]
    fn model_serialization_round_trip() {
        let mut module = MibModule {
            name: "TEST-MIB".to_owned(),
            language: MibLanguage::SmiV2,
            ..Default::default()
        };
        module.objects.insert(
            "testObj".to_owned(),
            MibObject {
                name: "testObj".to_owned(),
                oid: Some("1.3.6.1.4.1.9999.1".to_owned()),
                oid_path: vec![1, 3, 6, 1, 4, 1, 9999, 1],
                object_type: "OBJECT-TYPE".to_owned(),
                nodetype: Some("scalar".to_owned()),
                syntax: Some("Integer32".to_owned()),
                max_access: Some("read-only".to_owned()),
                status: Some("current".to_owned()),
                span: Span { start: 10, end: 42 },
                ..Default::default()
            },
        );

        let json = serde_json::to_string(&module).unwrap();
        let decoded: MibModule = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, module);

        let ctx = ClosureContext {
            modules: BTreeMap::from([("TEST-MIB".to_owned(), module)]),
            aliases: BTreeMap::new(),
        };
        assert_eq!(ctx.modules.len(), 1);

        let emit_opts = EmitOptions::default();
        assert!(emit_opts.include_texts);
        assert!(!emit_opts.reproducible);
        assert_eq!(emit_opts.compile_mode, CompileMode::Strict);
        assert_eq!(
            emit_opts.producer_version,
            crate::version::get_producer_version()
        );
    }

    #[test]
    fn compile_result_and_topo_defaults() {
        let cr = CompileResult::default();
        assert_eq!(cr.status, CompileStatus::Missing);
        assert_eq!(cr.output_paths, Vec::<PathBuf>::new());

        let tr = TopoResult {
            ordered: vec!["SNMPv2-SMI".to_owned(), "IF-MIB".to_owned()],
            cycles: vec![],
        };
        assert_eq!(tr.ordered.len(), 2);
        assert_eq!(tr.cycles, Vec::<Vec<String>>::new());

        let vr = ValidationResult {
            valid: true,
            path: PathBuf::from("IF-MIB.mib"),
            module_name: Some("IF-MIB".to_owned()),
            dialect: Some(MibLanguage::SmiV2),
            ..Default::default()
        };
        assert!(vr.valid);
    }
}
