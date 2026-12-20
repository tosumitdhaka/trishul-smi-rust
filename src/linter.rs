//! Layer 6: 12-rule semantic MIB linter, local-only mechanical auto-fixer,
//! unified diff generator, and `text` / `json` / SARIF 2.1.0 formatters.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::error::TrishulError;
use crate::model::{ClosureContext, MibModule, MibObject, Span};
use crate::output::atomic_write_file;
use crate::parser::lexer::LineIndex;
use crate::resolver::oid_resolver::format_oid;
use crate::version::VERSION;

/// Built-in ASN.1 / SMI primitive type keywords that never require an `IMPORTS` entry.
const BUILTIN_ASN1_TYPES: &[&str] = &[
    "INTEGER",
    "OCTET STRING",
    "OBJECT IDENTIFIER",
    "BITS",
    "NULL",
    "SEQUENCE",
    "SEQUENCE OF",
    "CHOICE",
    "NetworkAddress",
];

/// Built-in ASN.1 root OID identifiers that never require an `IMPORTS` entry.
const BUILTIN_ASN1_OID_ROOTS: &[&str] = &["iso", "ccitt", "joint-iso-ccitt"];

/// Standard SMIv1/SMIv2 types defined in base RFC MIBs (`SNMPv2-SMI`, `SNMPv2-TC`, `RFC1155-SMI`).
///
/// Used to distinguish `missing-import` from `undefined-type` even when a base MIB
/// is not loaded into the local closure.
const KNOWN_BASE_SMI_TYPES: &[&str] = &[
    "Integer32",
    "Counter",
    "Counter32",
    "Counter64",
    "Gauge",
    "Gauge32",
    "Unsigned32",
    "TimeTicks",
    "IpAddress",
    "Opaque",
    "DisplayString",
    "PhysAddress",
    "MacAddress",
    "TruthValue",
    "TestAndIncr",
    "AutonomousType",
    "InstancePointer",
    "VariablePointer",
    "RowPointer",
    "RowStatus",
    "TimeStamp",
    "TimeInterval",
    "DateAndTime",
    "StorageType",
    "TDomain",
    "TAddress",
];

/// Object types that require a `STATUS` clause in SMIv1/SMIv2.
const STATUS_REQUIRED_OBJECT_TYPES: &[&str] = &[
    "OBJECT-TYPE",
    "OBJECT-IDENTITY",
    "OBJECT-GROUP",
    "NOTIFICATION-GROUP",
    "MODULE-COMPLIANCE",
    "AGENT-CAPABILITIES",
];

/// Object types that should carry a `DESCRIPTION` clause.
const DESCRIPTION_REQUIRED_OBJECT_TYPES: &[&str] = &[
    "MODULE-IDENTITY",
    "OBJECT-TYPE",
    "OBJECT-IDENTITY",
    "OBJECT-GROUP",
    "NOTIFICATION-GROUP",
    "MODULE-COMPLIANCE",
    "AGENT-CAPABILITIES",
];

/// Maximum RFC 2578 §3.1 identifier length before `identifier-length` warns.
pub const MAX_SMI_IDENTIFIER_LEN: usize = 64;

/// Severity level of a lint diagnostic.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LintSeverity {
    /// Non-fatal quality or style warning.
    Warning,
    /// Semantic error that may break compilation or interoperability.
    Error,
}

impl LintSeverity {
    /// Returns the canonical lowercase string (`"warning"` or `"error"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }

    /// Returns the SARIF 2.1.0 `level` string (`"warning"` or `"error"`).
    #[must_use]
    pub const fn sarif_level(self) -> &'static str {
        self.as_str()
    }
}

impl fmt::Display for LintSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Identifier for each of the 12 semantic lint rules.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum CheckId {
    /// Symbol referenced without a matching local definition or `IMPORTS` entry.
    #[serde(rename = "missing-import")]
    MissingImport,
    /// Type referenced in `SYNTAX` or base type that is neither built-in nor defined.
    #[serde(rename = "undefined-type")]
    UndefinedType,
    /// Object or notification whose OID could not be resolved to a numeric path.
    #[serde(rename = "unresolvable-oid")]
    UnresolvableOid,
    /// Symbol listed in `IMPORTS` that is never referenced in the module.
    #[serde(rename = "unused-import")]
    UnusedImport,
    /// Two or more definitions in the same module share the same OID arc.
    #[serde(rename = "duplicate-oid-arc")]
    DuplicateOidArc,
    /// Definition is missing a `STATUS` clause.
    #[serde(rename = "missing-status")]
    MissingStatus,
    /// Definition is missing a `DESCRIPTION` clause.
    #[serde(rename = "missing-description")]
    MissingDescription,
    /// Enumeration or `BITS` definition repeats the same label name.
    #[serde(rename = "duplicate-enum-label")]
    DuplicateEnumLabel,
    /// Named-number label violates RFC 2578 naming rules (strict profile).
    #[serde(rename = "invalid-named-number-label")]
    InvalidNamedNumberLabel,
    /// Identifier exceeds 64 characters per RFC 2578 §3.1 (strict profile).
    #[serde(rename = "identifier-length")]
    IdentifierLength,
    /// Enumeration or `BITS` definition maps multiple labels to the same integer value (strict profile).
    #[serde(rename = "duplicate-enum-value")]
    DuplicateEnumValue,
    /// `INDEX` clause references a missing or non-`OBJECT-TYPE` symbol (strict profile).
    #[serde(rename = "invalid-index-reference")]
    InvalidIndexReference,
}

impl CheckId {
    /// All 8 rules enabled in [`LintProfile::Core`].
    pub const CORE: [Self; 8] = [
        Self::MissingImport,
        Self::UndefinedType,
        Self::UnresolvableOid,
        Self::UnusedImport,
        Self::DuplicateOidArc,
        Self::MissingStatus,
        Self::MissingDescription,
        Self::DuplicateEnumLabel,
    ];

    /// The 4 additional rules enabled in [`LintProfile::Strict`].
    pub const STRICT_ONLY: [Self; 4] = [
        Self::InvalidNamedNumberLabel,
        Self::IdentifierLength,
        Self::DuplicateEnumValue,
        Self::InvalidIndexReference,
    ];

    /// All 12 lint rules in canonical order.
    pub const ALL: [Self; 12] = [
        Self::MissingImport,
        Self::UndefinedType,
        Self::UnresolvableOid,
        Self::UnusedImport,
        Self::DuplicateOidArc,
        Self::MissingStatus,
        Self::MissingDescription,
        Self::DuplicateEnumLabel,
        Self::InvalidNamedNumberLabel,
        Self::IdentifierLength,
        Self::DuplicateEnumValue,
        Self::InvalidIndexReference,
    ];

    /// Returns the kebab-case rule identifier string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingImport => "missing-import",
            Self::UndefinedType => "undefined-type",
            Self::UnresolvableOid => "unresolvable-oid",
            Self::UnusedImport => "unused-import",
            Self::DuplicateOidArc => "duplicate-oid-arc",
            Self::MissingStatus => "missing-status",
            Self::MissingDescription => "missing-description",
            Self::DuplicateEnumLabel => "duplicate-enum-label",
            Self::InvalidNamedNumberLabel => "invalid-named-number-label",
            Self::IdentifierLength => "identifier-length",
            Self::DuplicateEnumValue => "duplicate-enum-value",
            Self::InvalidIndexReference => "invalid-index-reference",
        }
    }

    /// Returns the default severity for this rule (used in SARIF rule metadata).
    #[must_use]
    pub const fn default_severity(self) -> LintSeverity {
        match self {
            Self::MissingImport
            | Self::UndefinedType
            | Self::UnresolvableOid
            | Self::DuplicateEnumLabel
            | Self::InvalidIndexReference => LintSeverity::Error,
            Self::UnusedImport
            | Self::DuplicateOidArc
            | Self::MissingStatus
            | Self::MissingDescription
            | Self::InvalidNamedNumberLabel
            | Self::IdentifierLength
            | Self::DuplicateEnumValue => LintSeverity::Warning,
        }
    }

    /// Returns a concise human-readable description for SARIF rule metadata.
    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::MissingImport => {
                "Referenced type, parent OID, or object symbol is missing from IMPORTS."
            }
            Self::UndefinedType => "Referenced SYNTAX or base type is not defined in the closure.",
            Self::UnresolvableOid => {
                "Object or notification OID could not be resolved to a numeric path."
            }
            Self::UnusedImport => "Imported symbol is never referenced in the module.",
            Self::DuplicateOidArc => {
                "Multiple definitions in the same module resolve to the same OID."
            }
            Self::MissingStatus => "Definition is missing a required STATUS clause.",
            Self::MissingDescription => "Definition is missing a DESCRIPTION clause.",
            Self::DuplicateEnumLabel => "Enumeration or BITS type contains duplicate label names.",
            Self::InvalidNamedNumberLabel => {
                "Named-number label violates RFC 2578 lowercase alphanumeric/hyphen rules."
            }
            Self::IdentifierLength => "Identifier exceeds the RFC 2578 64-character limit.",
            Self::DuplicateEnumValue => {
                "Enumeration or BITS type assigns multiple labels to the same integer value."
            }
            Self::InvalidIndexReference => {
                "INDEX clause references an undefined or non-OBJECT-TYPE symbol."
            }
        }
    }

    /// Returns `true` if this rule belongs to the `core` profile.
    #[must_use]
    pub const fn is_core(self) -> bool {
        matches!(
            self,
            Self::MissingImport
                | Self::UndefinedType
                | Self::UnresolvableOid
                | Self::UnusedImport
                | Self::DuplicateOidArc
                | Self::MissingStatus
                | Self::MissingDescription
                | Self::DuplicateEnumLabel
        )
    }
}

impl fmt::Display for CheckId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CheckId {
    type Err = TrishulError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "missing-import" => Ok(Self::MissingImport),
            "undefined-type" => Ok(Self::UndefinedType),
            "unresolvable-oid" => Ok(Self::UnresolvableOid),
            "unused-import" => Ok(Self::UnusedImport),
            "duplicate-oid-arc" => Ok(Self::DuplicateOidArc),
            "missing-status" => Ok(Self::MissingStatus),
            "missing-description" => Ok(Self::MissingDescription),
            "duplicate-enum-label" => Ok(Self::DuplicateEnumLabel),
            "invalid-named-number-label" => Ok(Self::InvalidNamedNumberLabel),
            "identifier-length" => Ok(Self::IdentifierLength),
            "duplicate-enum-value" => Ok(Self::DuplicateEnumValue),
            "invalid-index-reference" => Ok(Self::InvalidIndexReference),
            other => Err(TrishulError::InvalidConfig {
                field: "check_id".to_owned(),
                reason: format!("unknown lint check '{other}'"),
            }),
        }
    }
}

/// Built-in linter rule profile.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LintProfile {
    /// The 8 core semantic rules (default).
    #[default]
    Core,
    /// All 12 rules (`Core` + 4 strict-only rules; preserves core severities).
    Strict,
}

impl LintProfile {
    /// Returns the set of [`CheckId`]s enabled by this profile.
    #[must_use]
    pub fn checks(self) -> BTreeSet<CheckId> {
        match self {
            Self::Core => CheckId::CORE.into_iter().collect(),
            Self::Strict => CheckId::ALL.into_iter().collect(),
        }
    }

    /// Returns the canonical lowercase string (`"core"` or `"strict"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Strict => "strict",
        }
    }
}

impl FromStr for LintProfile {
    type Err = TrishulError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "core" => Ok(Self::Core),
            "strict" => Ok(Self::Strict),
            other => Err(TrishulError::InvalidConfig {
                field: "profile".to_owned(),
                reason: format!("unknown lint profile '{other}' (expected 'core' or 'strict')"),
            }),
        }
    }
}

/// Failure threshold for exit-code gating.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FailLevel {
    /// Fail on any diagnostic (error or warning).
    All,
    /// Fail only when at least one `error`-severity diagnostic is emitted.
    #[default]
    Error,
}

impl FailLevel {
    /// Returns `true` if `diagnostics` violate this failure threshold.
    #[must_use]
    pub fn should_fail(self, diagnostics: &[LintDiagnostic]) -> bool {
        match self {
            Self::All => !diagnostics.is_empty(),
            Self::Error => diagnostics
                .iter()
                .any(|d| d.severity == LintSeverity::Error),
        }
    }
}

impl FromStr for FailLevel {
    type Err = TrishulError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "all" => Ok(Self::All),
            "error" => Ok(Self::Error),
            other => Err(TrishulError::InvalidConfig {
                field: "fail_level".to_owned(),
                reason: format!("unknown fail level '{other}' (expected 'all' or 'error')"),
            }),
        }
    }
}

/// Supported linter output formats.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LintFormat {
    /// Human-readable diagnostic lines.
    #[default]
    Text,
    /// Structured JSON report.
    Json,
    /// OASIS SARIF 2.1.0 report.
    Sarif,
}

impl FromStr for LintFormat {
    type Err = TrishulError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "text" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            "sarif" => Ok(Self::Sarif),
            other => Err(TrishulError::InvalidConfig {
                field: "format".to_owned(),
                reason: format!(
                    "unknown lint format '{other}' (expected 'text', 'json', or 'sarif')"
                ),
            }),
        }
    }
}

/// Configuration controlling which lint rules execute and how failures are gated.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct LintConfig {
    /// Rule profile (`Core` or `Strict`).
    pub profile: LintProfile,
    /// Explicit rule allowlist (`--select`). When non-empty, overrides `profile`.
    pub select: BTreeSet<CheckId>,
    /// Explicit rule denylist (`--ignore`). Always subtracted from active checks.
    pub ignore: BTreeSet<CheckId>,
    /// Threshold controlling [`LintReport::has_failures`].
    pub fail_level: FailLevel,
}

impl LintConfig {
    /// Creates a new [`LintConfig`] for the given [`LintProfile`].
    #[must_use]
    pub fn new(profile: LintProfile) -> Self {
        Self {
            profile,
            ..Default::default()
        }
    }

    /// Computes the effective set of active [`CheckId`]s after applying `profile`, `select`, and `ignore`.
    #[must_use]
    pub fn active_checks(&self) -> BTreeSet<CheckId> {
        let mut active = if self.select.is_empty() {
            self.profile.checks()
        } else {
            self.select.clone()
        };
        for ignored in &self.ignore {
            active.remove(ignored);
        }
        active
    }
}

/// A single diagnostic emitted by the semantic linter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintDiagnostic {
    /// Declared MIB module name.
    pub module: String,
    /// Rule identifier.
    pub check: CheckId,
    /// Diagnostic severity (`error` or `warning`).
    pub severity: LintSeverity,
    /// Offending symbol name, if applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// Human-readable explanation.
    pub message: String,
    /// Source file or origin path, if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// 1-based source line number, if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    /// 1-based source column number, if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
}

/// Aggregated linter output across one or more MIB modules.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LintReport {
    /// Modules inspected during this lint run.
    pub modules_checked: Vec<String>,
    /// Emitted diagnostics in deterministic order.
    pub diagnostics: Vec<LintDiagnostic>,
}

impl LintReport {
    /// Returns the number of `error`-severity diagnostics.
    #[must_use]
    pub fn error_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == LintSeverity::Error)
            .count()
    }

    /// Returns the number of `warning`-severity diagnostics.
    #[must_use]
    pub fn warning_count(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == LintSeverity::Warning)
            .count()
    }

    /// Returns `true` if diagnostics violate `fail_level`.
    #[must_use]
    pub fn has_failures(&self, fail_level: FailLevel) -> bool {
        fail_level.should_fail(&self.diagnostics)
    }

    /// Formats this report as `text`, `json`, or SARIF 2.1.0 (`sarif`).
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::CodeGen`] if JSON/SARIF serialization fails.
    pub fn format(&self, format: LintFormat) -> Result<String, TrishulError> {
        match format {
            LintFormat::Text => Ok(format_text(self)),
            LintFormat::Json => format_json(self),
            LintFormat::Sarif => format_sarif(self),
        }
    }
}

/// Source provenance for a module being considered for mechanical auto-fix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixSource {
    /// Original MIB source text.
    pub content: String,
    /// Local filesystem path if and only if this module came from a local file.
    pub local_path: Option<PathBuf>,
    /// `true` for local filesystem files; `false` for HTTP, ZIP, or read-only sources.
    pub is_local_file: bool,
    /// Human-readable origin descriptor (file path, ZIP entry, or URL).
    pub origin: String,
}

/// Result of running the mechanical auto-fixer on a single MIB module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixResult {
    /// Module name.
    pub module: String,
    /// Target path (if local) or origin string.
    pub target: String,
    /// Human-readable descriptions of each mechanical edit applied.
    pub applied_fixes: Vec<String>,
    /// Unified diff between original and updated source text (empty if no edits).
    pub diff: String,
    /// Updated source text (present when edits were computed).
    pub updated_content: Option<String>,
    /// `true` if the file was written to disk (`write == true` and edits were non-empty).
    pub written: bool,
    /// Populated when auto-fix refused to touch a non-local or outside-root source.
    pub skipped_reason: Option<String>,
}

/// Runs the semantic linter against a single [`MibModule`] within `closure`.
#[must_use]
pub fn lint_module(
    module: &MibModule,
    closure: &ClosureContext,
    config: &LintConfig,
    file: Option<&str>,
    source_text: Option<&str>,
) -> Vec<LintDiagnostic> {
    let active = config.active_checks();
    let line_index = source_text.map(|t| LineIndex::new(t.as_bytes()));
    let mut ctx = ModuleLintCtx {
        module,
        closure,
        active: &active,
        file: file.map(str::to_owned),
        line_index: line_index.as_ref(),
        diagnostics: Vec::new(),
    };
    ctx.run();
    ctx.diagnostics
}

/// Runs the semantic linter across the specified `target_modules` inside `closure`.
///
/// If `target_modules` is empty, lints every module in `closure.modules`.
#[must_use]
pub fn lint_closure(
    closure: &ClosureContext,
    target_modules: &[String],
    config: &LintConfig,
    source_paths: &BTreeMap<String, String>,
    source_texts: &BTreeMap<String, String>,
) -> LintReport {
    let targets: Vec<String> = if target_modules.is_empty() {
        closure.modules.keys().cloned().collect()
    } else {
        target_modules.to_vec()
    };

    let mut report = LintReport::default();
    for name in targets {
        let resolved = closure
            .aliases
            .get(&name)
            .map_or(name.as_str(), String::as_str);
        if let Some(module) = closure.modules.get(resolved) {
            report.modules_checked.push(module.name.clone());
            let file = source_paths.get(&module.name).map(String::as_str);
            let text = source_texts.get(&module.name).map(String::as_str);
            let diags = lint_module(module, closure, config, file, text);
            report.diagnostics.extend(diags);
        }
    }
    report
}

struct ModuleLintCtx<'a> {
    module: &'a MibModule,
    closure: &'a ClosureContext,
    active: &'a BTreeSet<CheckId>,
    file: Option<String>,
    line_index: Option<&'a LineIndex>,
    diagnostics: Vec<LintDiagnostic>,
}

impl ModuleLintCtx<'_> {
    fn run(&mut self) {
        let local_symbols = collect_local_symbols(self.module);
        let imported_map = collect_imported_map(self.module);

        if self.active.contains(&CheckId::MissingImport)
            || self.active.contains(&CheckId::UndefinedType)
        {
            self.check_types_and_imports(&local_symbols, &imported_map);
        }

        if self.active.contains(&CheckId::MissingImport) {
            self.check_member_and_oid_imports(&local_symbols, &imported_map);
        }

        if self.active.contains(&CheckId::UnresolvableOid) {
            self.check_unresolvable_oids();
        }

        if self.active.contains(&CheckId::UnusedImport) {
            self.check_unused_imports();
        }

        if self.active.contains(&CheckId::DuplicateOidArc) {
            self.check_duplicate_oid_arcs();
        }

        if self.active.contains(&CheckId::MissingStatus) {
            self.check_missing_status();
        }

        if self.active.contains(&CheckId::MissingDescription) {
            self.check_missing_description();
        }

        if self.active.contains(&CheckId::DuplicateEnumLabel) {
            self.check_duplicate_enum_labels();
        }

        if self.active.contains(&CheckId::InvalidNamedNumberLabel) {
            self.check_invalid_named_number_labels();
        }

        if self.active.contains(&CheckId::IdentifierLength) {
            self.check_identifier_lengths();
        }

        if self.active.contains(&CheckId::DuplicateEnumValue) {
            self.check_duplicate_enum_values();
        }

        if self.active.contains(&CheckId::InvalidIndexReference) {
            self.check_invalid_index_references(&imported_map);
        }
    }

    fn emit(
        &mut self,
        check: CheckId,
        severity: LintSeverity,
        symbol: Option<String>,
        message: String,
        span: Option<Span>,
    ) {
        if !self.active.contains(&check) {
            return;
        }
        let (line, column) = match (self.line_index, span) {
            (Some(idx), Some(sp)) if sp.start != 0 || sp.end != 0 => {
                let (l, c) = idx.line_col(sp.start);
                (Some(l), Some(c))
            }
            _ => (None, None),
        };
        self.diagnostics.push(LintDiagnostic {
            module: self.module.name.clone(),
            check,
            severity,
            symbol,
            message,
            file: self.file.clone(),
            line,
            column,
        });
    }

    fn check_types_and_imports(
        &mut self,
        local_symbols: &BTreeSet<&str>,
        imported_map: &BTreeMap<&str, &str>,
    ) {
        let mut checked_missing: BTreeSet<String> = BTreeSet::new();
        let mut checked_undef: BTreeSet<String> = BTreeSet::new();

        // Collect all type references from objects and type definitions.
        let mut type_refs: Vec<(String, String, Span)> = Vec::new();
        for obj in self.module.objects.values() {
            if let Some(syntax) = obj.syntax.as_deref()
                && let Some(type_name) = extract_referenced_type_name(syntax)
            {
                type_refs.push((obj.name.clone(), type_name, obj.span));
            }
        }
        for typ in self.module.types.values() {
            if let Some(base) = typ.base_type.as_deref()
                && let Some(type_name) = extract_referenced_type_name(base)
            {
                type_refs.push((typ.name.clone(), type_name, typ.span));
            }
        }

        for (owner, type_name, span) in type_refs {
            if is_builtin_asn1_type(&type_name) || local_symbols.contains(type_name.as_str()) {
                continue;
            }

            if let Some(&from_mod) = imported_map.get(type_name.as_str()) {
                let resolved_mod = self
                    .closure
                    .aliases
                    .get(from_mod)
                    .map_or(from_mod, String::as_str);
                if let Some(provider) = self.closure.modules.get(resolved_mod)
                    && !module_defines_symbol(provider, &type_name)
                    && checked_undef.insert(format!("{owner}:{type_name}"))
                {
                    self.emit(
                        CheckId::UndefinedType,
                        LintSeverity::Error,
                        Some(type_name.clone()),
                        format!(
                            "Type '{type_name}' (used by '{owner}') is imported from '{from_mod}' but not defined there"
                        ),
                        Some(span),
                    );
                }
                continue;
            }

            // Not local and not imported.
            let providers = find_symbol_providers(&type_name, &self.module.name, self.closure);
            if !providers.is_empty() || KNOWN_BASE_SMI_TYPES.contains(&type_name.as_str()) {
                if checked_missing.insert(format!("type:{type_name}")) {
                    let hint = if providers.len() == 1 {
                        format!(" (available from '{}')", providers[0])
                    } else {
                        String::new()
                    };
                    self.emit(
                        CheckId::MissingImport,
                        LintSeverity::Error,
                        Some(type_name.clone()),
                        format!("Type '{type_name}' (used by '{owner}') is not imported{hint}"),
                        Some(span),
                    );
                }
            } else if checked_undef.insert(format!("{owner}:{type_name}")) {
                self.emit(
                    CheckId::UndefinedType,
                    LintSeverity::Error,
                    Some(type_name.clone()),
                    format!(
                        "Type '{type_name}' (used by '{owner}') is neither defined locally nor found in any loaded module"
                    ),
                    Some(span),
                );
            }
        }
    }

    fn check_member_and_oid_imports(
        &mut self,
        local_symbols: &BTreeSet<&str>,
        imported_map: &BTreeMap<&str, &str>,
    ) {
        let mut reported: BTreeSet<(String, String)> = BTreeSet::new();

        let all_nodes = self
            .module
            .objects
            .values()
            .chain(self.module.notifications.values());

        for obj in all_nodes {
            // OID parent reference
            if let Some(parent) = obj.oid_parent.as_deref()
                && !is_builtin_oid_root(parent)
                && !local_symbols.contains(parent)
                && !imported_map.contains_key(parent)
                && reported.insert(("oid-parent".to_owned(), parent.to_owned()))
            {
                self.emit(
                    CheckId::MissingImport,
                    LintSeverity::Warning,
                    Some(parent.to_owned()),
                    format!(
                        "OID parent '{parent}' (referenced by '{}') is not defined locally or imported",
                        obj.name
                    ),
                    Some(obj.span),
                );
            }

            // TRAP-TYPE ENTERPRISE reference
            if let Some(ent) = obj.enterprise.as_deref()
                && !ent.bytes().all(|b| b.is_ascii_digit())
                && !is_builtin_oid_root(ent)
                && !local_symbols.contains(ent)
                && !imported_map.contains_key(ent)
                && reported.insert(("enterprise".to_owned(), ent.to_owned()))
            {
                self.emit(
                    CheckId::MissingImport,
                    LintSeverity::Warning,
                    Some(ent.to_owned()),
                    format!(
                        "TRAP-TYPE enterprise '{ent}' (referenced by '{}') is not defined locally or imported",
                        obj.name
                    ),
                    Some(obj.span),
                );
            }

            // AUGMENTS target row
            if let Some(aug) = obj.augments.as_deref()
                && !local_symbols.contains(aug)
                && !imported_map.contains_key(aug)
                && reported.insert(("augments".to_owned(), aug.to_owned()))
            {
                self.emit(
                    CheckId::MissingImport,
                    LintSeverity::Warning,
                    Some(aug.to_owned()),
                    format!(
                        "AUGMENTS target '{aug}' (referenced by '{}') is not defined locally or imported",
                        obj.name
                    ),
                    Some(obj.span),
                );
            }

            // INDEX objects (skip built-in bare SMIv1 types)
            for idx in &obj.index {
                let name = idx.object.trim();
                if is_builtin_asn1_type(name)
                    || KNOWN_BASE_SMI_TYPES.contains(&name)
                    || local_symbols.contains(name)
                    || imported_map.contains_key(name)
                {
                    continue;
                }
                if reported.insert(("index".to_owned(), name.to_owned())) {
                    self.emit(
                        CheckId::MissingImport,
                        LintSeverity::Warning,
                        Some(name.to_owned()),
                        format!(
                            "INDEX object '{name}' (referenced by '{}') is not defined locally or imported",
                            obj.name
                        ),
                        Some(obj.span),
                    );
                }
            }

            // OBJECTS / NOTIFICATIONS member lists
            for member in &obj.members {
                if !local_symbols.contains(member.as_str())
                    && !imported_map.contains_key(member.as_str())
                    && reported.insert(("member".to_owned(), member.clone()))
                {
                    self.emit(
                        CheckId::MissingImport,
                        LintSeverity::Warning,
                        Some(member.clone()),
                        format!(
                            "Member '{member}' (referenced by '{}') is not defined locally or imported",
                            obj.name
                        ),
                        Some(obj.span),
                    );
                }
            }
        }
    }

    fn check_unresolvable_oids(&mut self) {
        let all_nodes = self
            .module
            .objects
            .values()
            .chain(self.module.notifications.values());

        for obj in all_nodes {
            if obj.oid_path.is_empty() && obj.oid.is_none() {
                let parent_info = obj
                    .oid_parent
                    .as_deref()
                    .or(obj.enterprise.as_deref())
                    .map_or_else(String::new, |p| format!(" (parent '{p}')"));
                self.emit(
                    CheckId::UnresolvableOid,
                    LintSeverity::Error,
                    Some(obj.name.clone()),
                    format!("OID for '{}' could not be resolved{parent_info}", obj.name),
                    Some(obj.span),
                );
            }
        }
    }

    fn check_unused_imports(&mut self) {
        let used = collect_used_symbols(self.module);
        for (imp_mod, syms) in &self.module.imports {
            for sym in syms {
                if !used.contains(sym.as_str()) {
                    self.emit(
                        CheckId::UnusedImport,
                        LintSeverity::Warning,
                        Some(sym.clone()),
                        format!("Imported symbol '{sym}' from '{imp_mod}' is never used"),
                        None,
                    );
                }
            }
        }
    }

    fn check_duplicate_oid_arcs(&mut self) {
        let mut by_resolved: BTreeMap<&[u32], Vec<&MibObject>> = BTreeMap::new();
        let mut by_unresolved: BTreeMap<(&str, &[u32]), Vec<&MibObject>> = BTreeMap::new();

        for obj in self
            .module
            .objects
            .values()
            .chain(self.module.notifications.values())
        {
            if !obj.oid_path.is_empty() {
                by_resolved
                    .entry(obj.oid_path.as_slice())
                    .or_default()
                    .push(obj);
            } else if let Some(parent) = obj.oid_parent.as_deref()
                && !obj.oid_subids.is_empty()
            {
                by_unresolved
                    .entry((parent, obj.oid_subids.as_slice()))
                    .or_default()
                    .push(obj);
            }
        }

        for (oid_path, nodes) in by_resolved {
            if nodes.len() > 1 {
                let oid_str = format_oid(oid_path);
                let first_name = &nodes[0].name;
                for dup in &nodes[1..] {
                    self.emit(
                        CheckId::DuplicateOidArc,
                        LintSeverity::Warning,
                        Some(dup.name.clone()),
                        format!(
                            "Duplicate OID '{oid_str}' on '{}' (already assigned to '{first_name}')",
                            dup.name
                        ),
                        Some(dup.span),
                    );
                }
            }
        }

        for ((parent, subids), nodes) in by_unresolved {
            if nodes.len() > 1 {
                let sub_str = subids
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" ");
                let first_name = &nodes[0].name;
                for dup in &nodes[1..] {
                    self.emit(
                        CheckId::DuplicateOidArc,
                        LintSeverity::Warning,
                        Some(dup.name.clone()),
                        format!(
                            "Duplicate unresolved OID '{{ {parent} {sub_str} }}' on '{}' (already assigned to '{first_name}')",
                            dup.name
                        ),
                        Some(dup.span),
                    );
                }
            }
        }
    }

    fn check_missing_status(&mut self) {
        for obj in self.module.objects.values() {
            if STATUS_REQUIRED_OBJECT_TYPES.contains(&obj.object_type.as_str())
                && is_blank(obj.status.as_deref())
            {
                self.emit(
                    CheckId::MissingStatus,
                    LintSeverity::Warning,
                    Some(obj.name.clone()),
                    format!(
                        "{} '{}' is missing a STATUS clause",
                        obj.object_type, obj.name
                    ),
                    Some(obj.span),
                );
            }
        }
        for notif in self.module.notifications.values() {
            if notif.object_type == "NOTIFICATION-TYPE" && is_blank(notif.status.as_deref()) {
                self.emit(
                    CheckId::MissingStatus,
                    LintSeverity::Warning,
                    Some(notif.name.clone()),
                    format!(
                        "NOTIFICATION-TYPE '{}' is missing a STATUS clause",
                        notif.name
                    ),
                    Some(notif.span),
                );
            }
        }
        for typ in self.module.types.values() {
            if typ.is_textual_convention && is_blank(typ.status.as_deref()) {
                self.emit(
                    CheckId::MissingStatus,
                    LintSeverity::Warning,
                    Some(typ.name.clone()),
                    format!(
                        "TEXTUAL-CONVENTION '{}' is missing a STATUS clause",
                        typ.name
                    ),
                    Some(typ.span),
                );
            }
        }
    }

    fn check_missing_description(&mut self) {
        for obj in self.module.objects.values() {
            if DESCRIPTION_REQUIRED_OBJECT_TYPES.contains(&obj.object_type.as_str())
                && is_blank(obj.description.as_deref())
            {
                self.emit(
                    CheckId::MissingDescription,
                    LintSeverity::Warning,
                    Some(obj.name.clone()),
                    format!(
                        "{} '{}' is missing a DESCRIPTION clause",
                        obj.object_type, obj.name
                    ),
                    Some(obj.span),
                );
            }
        }
        for notif in self.module.notifications.values() {
            if (notif.object_type == "NOTIFICATION-TYPE" || notif.object_type == "TRAP-TYPE")
                && is_blank(notif.description.as_deref())
            {
                self.emit(
                    CheckId::MissingDescription,
                    LintSeverity::Warning,
                    Some(notif.name.clone()),
                    format!(
                        "{} '{}' is missing a DESCRIPTION clause",
                        notif.object_type, notif.name
                    ),
                    Some(notif.span),
                );
            }
        }
        for typ in self.module.types.values() {
            if typ.is_textual_convention && is_blank(typ.description.as_deref()) {
                self.emit(
                    CheckId::MissingDescription,
                    LintSeverity::Warning,
                    Some(typ.name.clone()),
                    format!(
                        "TEXTUAL-CONVENTION '{}' is missing a DESCRIPTION clause",
                        typ.name
                    ),
                    Some(typ.span),
                );
            }
        }
    }

    fn check_duplicate_enum_labels(&mut self) {
        for dup in &self.module.duplicate_enum_labels {
            self.emit(
                CheckId::DuplicateEnumLabel,
                LintSeverity::Error,
                Some(dup.owner.clone()),
                format!(
                    "Duplicate enum/BITS label '{}' in '{}' (values {} and {})",
                    dup.label, dup.owner, dup.first_value, dup.duplicate_value
                ),
                dup.span,
            );
        }
    }

    fn check_invalid_named_number_labels(&mut self) {
        for obj in self
            .module
            .objects
            .values()
            .chain(self.module.notifications.values())
        {
            for label in obj.enums.keys() {
                if !is_valid_named_number_label(label) {
                    self.emit(
                        CheckId::InvalidNamedNumberLabel,
                        LintSeverity::Warning,
                        Some(label.clone()),
                        format!(
                            "Invalid named-number label '{label}' on '{}' (must start with lowercase ASCII letter and contain no trailing or consecutive hyphens)",
                            obj.name
                        ),
                        Some(obj.span),
                    );
                }
            }
        }
        for typ in self.module.types.values() {
            for label in typ.enums.keys() {
                if !is_valid_named_number_label(label) {
                    self.emit(
                        CheckId::InvalidNamedNumberLabel,
                        LintSeverity::Warning,
                        Some(label.clone()),
                        format!(
                            "Invalid named-number label '{label}' on type '{}' (must start with lowercase ASCII letter and contain no trailing or consecutive hyphens)",
                            typ.name
                        ),
                        Some(typ.span),
                    );
                }
            }
        }
    }

    fn check_identifier_lengths(&mut self) {
        if self.module.name.len() > MAX_SMI_IDENTIFIER_LEN {
            self.emit(
                CheckId::IdentifierLength,
                LintSeverity::Warning,
                Some(self.module.name.clone()),
                format!(
                    "Module name '{}' has length {} (exceeds RFC 2578 limit of {MAX_SMI_IDENTIFIER_LEN})",
                    self.module.name,
                    self.module.name.len()
                ),
                None,
            );
        }

        for obj in self
            .module
            .objects
            .values()
            .chain(self.module.notifications.values())
        {
            if obj.name.len() > MAX_SMI_IDENTIFIER_LEN {
                self.emit(
                    CheckId::IdentifierLength,
                    LintSeverity::Warning,
                    Some(obj.name.clone()),
                    format!(
                        "Identifier '{}' has length {} (exceeds RFC 2578 limit of {MAX_SMI_IDENTIFIER_LEN})",
                        obj.name,
                        obj.name.len()
                    ),
                    Some(obj.span),
                );
            }
            for label in obj.enums.keys() {
                if label.len() > MAX_SMI_IDENTIFIER_LEN {
                    self.emit(
                        CheckId::IdentifierLength,
                        LintSeverity::Warning,
                        Some(label.clone()),
                        format!(
                            "Enum label '{label}' on '{}' has length {} (exceeds RFC 2578 limit of {MAX_SMI_IDENTIFIER_LEN})",
                            obj.name,
                            label.len()
                        ),
                        Some(obj.span),
                    );
                }
            }
        }

        for typ in self.module.types.values() {
            if typ.name.len() > MAX_SMI_IDENTIFIER_LEN {
                self.emit(
                    CheckId::IdentifierLength,
                    LintSeverity::Warning,
                    Some(typ.name.clone()),
                    format!(
                        "Type identifier '{}' has length {} (exceeds RFC 2578 limit of {MAX_SMI_IDENTIFIER_LEN})",
                        typ.name,
                        typ.name.len()
                    ),
                    Some(typ.span),
                );
            }
            for label in typ.enums.keys() {
                if label.len() > MAX_SMI_IDENTIFIER_LEN {
                    self.emit(
                        CheckId::IdentifierLength,
                        LintSeverity::Warning,
                        Some(label.clone()),
                        format!(
                            "Enum label '{label}' on type '{}' has length {} (exceeds RFC 2578 limit of {MAX_SMI_IDENTIFIER_LEN})",
                            typ.name,
                            label.len()
                        ),
                        Some(typ.span),
                    );
                }
            }
        }
    }

    fn check_duplicate_enum_values(&mut self) {
        let mut findings: Vec<(String, String, Span)> = Vec::new();
        let mut collect_dups = |owner: &str, enums: &BTreeMap<String, i64>, span: Span| {
            let mut by_val: BTreeMap<i64, Vec<&str>> = BTreeMap::new();
            for (label, &val) in enums {
                by_val.entry(val).or_default().push(label.as_str());
            }
            for (val, labels) in by_val {
                if labels.len() > 1 {
                    findings.push((
                        owner.to_owned(),
                        format!(
                            "Duplicate enum/BITS value {val} on '{owner}' shared by labels: {}",
                            labels.join(", ")
                        ),
                        span,
                    ));
                }
            }
        };

        for obj in self
            .module
            .objects
            .values()
            .chain(self.module.notifications.values())
        {
            if !obj.enums.is_empty() {
                collect_dups(&obj.name, &obj.enums, obj.span);
            }
        }
        for typ in self.module.types.values() {
            if !typ.enums.is_empty() {
                collect_dups(&typ.name, &typ.enums, typ.span);
            }
        }

        for (owner, msg, span) in findings {
            self.emit(
                CheckId::DuplicateEnumValue,
                LintSeverity::Warning,
                Some(owner),
                msg,
                Some(span),
            );
        }
    }

    fn check_invalid_index_references(&mut self, imported_map: &BTreeMap<&str, &str>) {
        for obj in self.module.objects.values() {
            for idx in &obj.index {
                let target = idx.object.trim();
                if is_builtin_asn1_type(target) || KNOWN_BASE_SMI_TYPES.contains(&target) {
                    continue;
                }

                if let Some(local_obj) = self.module.objects.get(target) {
                    if local_obj.object_type != "OBJECT-TYPE" {
                        self.emit(
                            CheckId::InvalidIndexReference,
                            LintSeverity::Error,
                            Some(target.to_owned()),
                            format!(
                                "INDEX '{target}' on '{}' refers to a {}, expected OBJECT-TYPE",
                                obj.name, local_obj.object_type
                            ),
                            Some(obj.span),
                        );
                    }
                    continue;
                }

                if self.module.notifications.contains_key(target) {
                    self.emit(
                        CheckId::InvalidIndexReference,
                        LintSeverity::Error,
                        Some(target.to_owned()),
                        format!(
                            "INDEX '{target}' on '{}' refers to a notification, expected OBJECT-TYPE",
                            obj.name
                        ),
                        Some(obj.span),
                    );
                    continue;
                }

                if let Some(&from_mod) = imported_map.get(target) {
                    let resolved_mod = self
                        .closure
                        .aliases
                        .get(from_mod)
                        .map_or(from_mod, String::as_str);
                    if let Some(provider) = self.closure.modules.get(resolved_mod) {
                        if let Some(ext_obj) = provider.objects.get(target) {
                            if ext_obj.object_type != "OBJECT-TYPE" {
                                self.emit(
                                    CheckId::InvalidIndexReference,
                                    LintSeverity::Error,
                                    Some(target.to_owned()),
                                    format!(
                                        "INDEX '{target}' on '{}' refers to a {} in '{from_mod}', expected OBJECT-TYPE",
                                        obj.name, ext_obj.object_type
                                    ),
                                    Some(obj.span),
                                );
                            }
                        } else {
                            self.emit(
                                CheckId::InvalidIndexReference,
                                LintSeverity::Error,
                                Some(target.to_owned()),
                                format!(
                                    "INDEX '{target}' on '{}' is imported from '{from_mod}' but not defined as an OBJECT-TYPE there",
                                    obj.name
                                ),
                                Some(obj.span),
                            );
                        }
                    }
                    continue;
                }

                // Neither local nor imported.
                self.emit(
                    CheckId::InvalidIndexReference,
                    LintSeverity::Error,
                    Some(target.to_owned()),
                    format!(
                        "INDEX '{target}' on '{}' does not refer to any defined or imported OBJECT-TYPE",
                        obj.name
                    ),
                    Some(obj.span),
                );
            }
        }
    }
}

/// Computes and optionally applies mechanical auto-fixes (`--fix` / `--diff`) for a module.
///
/// Safety policy:
/// - Applies **ONLY** to local files (`source.is_local_file == true` with `local_path: Some(...)`).
/// - Requires at least one configured `--mib-dir` root in `allowed_mib_dirs` and verifies
///   the canonicalized path resides inside one of those roots (fail-closed when empty).
/// - Never modifies HTTP, ZIP, or read-only sources.
/// - Fixes:
///   1. Type-role `missing-import` when there is a **unique** provider in `closure`.
///   2. `unused-import` (removes unused symbols, drops empty `FROM <Module>` clauses, and drops
///      empty `IMPORTS ...;` blocks while preserving all surrounding comments and formatting).
///
/// # Errors
///
/// Returns [`TrishulError::Writer`] if `write == true` and atomic file replacement fails.
#[allow(clippy::too_many_lines)]
pub fn apply_fixes(
    module: &MibModule,
    closure: &ClosureContext,
    source: &FixSource,
    allowed_mib_dirs: &[PathBuf],
    write: bool,
) -> Result<FixResult, TrishulError> {
    if !source.is_local_file {
        return Ok(FixResult {
            module: module.name.clone(),
            target: source.origin.clone(),
            applied_fixes: Vec::new(),
            diff: String::new(),
            updated_content: None,
            written: false,
            skipped_reason: Some(format!(
                "auto-fix skipped for non-local source '{}'",
                source.origin
            )),
        });
    }

    let Some(local_path) = source.local_path.as_deref() else {
        return Ok(FixResult {
            module: module.name.clone(),
            target: source.origin.clone(),
            applied_fixes: Vec::new(),
            diff: String::new(),
            updated_content: None,
            written: false,
            skipped_reason: Some("auto-fix skipped: no local file path available".to_owned()),
        });
    };

    if allowed_mib_dirs.is_empty() || !is_within_allowed_dirs(local_path, allowed_mib_dirs) {
        let reason = if allowed_mib_dirs.is_empty() {
            "auto-fix skipped: no allowed --mib-dir roots configured".to_owned()
        } else {
            format!(
                "auto-fix skipped: '{}' is outside configured --mib-dir roots",
                local_path.display()
            )
        };
        return Ok(FixResult {
            module: module.name.clone(),
            target: local_path.display().to_string(),
            applied_fixes: Vec::new(),
            diff: String::new(),
            updated_content: None,
            written: false,
            skipped_reason: Some(reason),
        });
    }

    // 1. Collect unused imports to remove.
    let used = collect_used_symbols(module);
    let mut unused_to_remove: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (imp_mod, syms) in &module.imports {
        for sym in syms {
            if !used.contains(sym.as_str()) {
                unused_to_remove
                    .entry(imp_mod.clone())
                    .or_default()
                    .insert(sym.clone());
            }
        }
    }

    // 2. Collect type-role missing imports that have a unique provider in closure.
    let local_symbols = collect_local_symbols(module);
    let imported_map = collect_imported_map(module);
    let mut missing_to_add: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for obj in module.objects.values() {
        if let Some(syntax) = obj.syntax.as_deref()
            && let Some(type_name) = extract_referenced_type_name(syntax)
        {
            consider_unique_type_provider(
                &type_name,
                module,
                closure,
                &local_symbols,
                &imported_map,
                &mut missing_to_add,
            );
        }
    }
    for typ in module.types.values() {
        if let Some(base) = typ.base_type.as_deref()
            && let Some(type_name) = extract_referenced_type_name(base)
        {
            consider_unique_type_provider(
                &type_name,
                module,
                closure,
                &local_symbols,
                &imported_map,
                &mut missing_to_add,
            );
        }
    }

    if unused_to_remove.is_empty() && missing_to_add.is_empty() {
        return Ok(FixResult {
            module: module.name.clone(),
            target: local_path.display().to_string(),
            applied_fixes: Vec::new(),
            diff: String::new(),
            updated_content: None,
            written: false,
            skipped_reason: None,
        });
    }

    let (updated, applied_fixes) =
        rewrite_imports_block(&source.content, &unused_to_remove, &missing_to_add);

    if updated == source.content || applied_fixes.is_empty() {
        return Ok(FixResult {
            module: module.name.clone(),
            target: local_path.display().to_string(),
            applied_fixes: Vec::new(),
            diff: String::new(),
            updated_content: None,
            written: false,
            skipped_reason: None,
        });
    }

    let display_name = local_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&module.name);
    let diff = unified_diff(display_name, &source.content, &updated);

    let mut written = false;
    if write {
        atomic_write_file(&module.name, local_path, updated.as_bytes())?;
        written = true;
    }

    Ok(FixResult {
        module: module.name.clone(),
        target: local_path.display().to_string(),
        applied_fixes,
        diff,
        updated_content: Some(updated),
        written,
        skipped_reason: None,
    })
}

fn consider_unique_type_provider(
    type_name: &str,
    module: &MibModule,
    closure: &ClosureContext,
    local_symbols: &BTreeSet<&str>,
    imported_map: &BTreeMap<&str, &str>,
    missing_to_add: &mut BTreeMap<String, BTreeSet<String>>,
) {
    if is_builtin_asn1_type(type_name)
        || local_symbols.contains(type_name)
        || imported_map.contains_key(type_name)
    {
        return;
    }
    let providers = find_symbol_providers(type_name, &module.name, closure);
    if providers.len() == 1 {
        missing_to_add
            .entry(providers[0].clone())
            .or_default()
            .insert(type_name.to_owned());
    }
}

fn is_within_allowed_dirs(path: &Path, allowed_dirs: &[PathBuf]) -> bool {
    let Ok(canon_file) = fs::canonicalize(path) else {
        return false;
    };
    allowed_dirs
        .iter()
        .any(|dir| fs::canonicalize(dir).is_ok_and(|canon_dir| canon_file.starts_with(&canon_dir)))
}

#[derive(Clone, Debug)]
struct RawImportClause {
    symbols: Vec<String>,
    from_module: String,
}

#[derive(Clone, Debug)]
struct ParsedImportSymbol {
    name: String,
    start: usize,
    end: usize,
    trailing_comma: Option<(usize, usize)>,
}

#[derive(Clone, Debug)]
struct ParsedImportClause {
    symbols: Vec<ParsedImportSymbol>,
    from_module: String,
    clause_start: usize,
    clause_end: usize,
}

#[derive(Clone, Debug)]
struct SourceToken<'a> {
    text: &'a str,
    start: usize,
    end: usize,
}

/// Scans MIB source skipping `--` comments and quoted strings, returning identifier/punctuation tokens.
fn scan_header_tokens(src: &str) -> Vec<SourceToken<'_>> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut tokens = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // ASN.1 `--` comment (dual-terminator: EOL or next `--`).
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len {
                if bytes[i] == b'\n' {
                    i += 1;
                    break;
                }
                if bytes[i] == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }
        // Quoted string (O(N) forward escape skip for `\"`, `\\`, etc.).
        if b == b'"' {
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        // `::=`
        if b == b':' && i + 2 < len && bytes[i + 1] == b':' && bytes[i + 2] == b'=' {
            tokens.push(SourceToken {
                text: &src[i..i + 3],
                start: i,
                end: i + 3,
            });
            i += 3;
            continue;
        }
        // Single-char punctuation relevant to header / IMPORTS.
        if matches!(b, b',' | b';' | b'{' | b'}') {
            tokens.push(SourceToken {
                text: &src[i..=i],
                start: i,
                end: i + 1,
            });
            i += 1;
            continue;
        }
        // Identifier.
        if b.is_ascii_alphanumeric() || b == b'_' {
            let start = i;
            i += 1;
            while i < len {
                let c = bytes[i];
                if c == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                    break;
                }
                if c.is_ascii_alphanumeric() || c == b'-' || c == b'_' {
                    i += 1;
                } else {
                    break;
                }
            }
            tokens.push(SourceToken {
                text: &src[start..i],
                start,
                end: i,
            });
            continue;
        }
        i += 1;
    }

    tokens
}

fn line_indent_start_if_sole_prefix(src: &str, pos: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = pos;
    while i > 0 && matches!(bytes[i - 1], b' ' | b'\t') {
        i -= 1;
    }
    if i == 0 || bytes[i - 1] == b'\n' {
        Some(i)
    } else {
        None
    }
}

fn consume_trailing_horizontal_and_eol(src: &str, pos: usize) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut i = pos;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'\r' {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'\n' {
        Some(i + 1)
    } else {
        None
    }
}

fn consume_horizontal_spaces(src: &str, pos: usize) -> usize {
    let bytes = src.as_bytes();
    let mut i = pos;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    i
}

fn parse_import_clauses(
    tokens: &[SourceToken<'_>],
    imp_start_tok: usize,
    semi_tok: usize,
) -> Vec<ParsedImportClause> {
    let mut clauses = Vec::new();
    let mut current_syms: Vec<ParsedImportSymbol> = Vec::new();
    let mut idx = imp_start_tok + 1;

    while idx < semi_tok {
        let tok = &tokens[idx];
        if tok.text == "," {
            idx += 1;
            continue;
        }
        if tok.text == "FROM" {
            if idx + 1 < semi_tok {
                let from_mod = tokens[idx + 1].text.to_owned();
                let mut clause_end = tokens[idx + 1].end;
                idx += 2;

                // Optional module OID `{ iso org(3) dod(6) 1 }` after `FROM <Module>`.
                if idx < semi_tok && tokens[idx].text == "{" {
                    let mut depth = 1usize;
                    idx += 1;
                    while idx < semi_tok && depth > 0 {
                        if tokens[idx].text == "{" {
                            depth += 1;
                        } else if tokens[idx].text == "}" {
                            depth -= 1;
                            if depth == 0 {
                                clause_end = tokens[idx].end;
                            }
                        }
                        idx += 1;
                    }
                }

                let clause_start = current_syms.first().map_or(tok.start, |first| first.start);
                clauses.push(ParsedImportClause {
                    symbols: std::mem::take(&mut current_syms),
                    from_module: from_mod,
                    clause_start,
                    clause_end,
                });
                continue;
            }
            break;
        }

        let trailing_comma = if idx + 1 < semi_tok && tokens[idx + 1].text == "," {
            Some((tokens[idx + 1].start, tokens[idx + 1].end))
        } else {
            None
        };
        current_syms.push(ParsedImportSymbol {
            name: tok.text.to_owned(),
            start: tok.start,
            end: tok.end,
            trailing_comma,
        });
        idx += 1;
    }

    clauses
}

#[allow(clippy::too_many_lines)]
fn rewrite_imports_block(
    src: &str,
    unused_to_remove: &BTreeMap<String, BTreeSet<String>>,
    missing_to_add: &BTreeMap<String, BTreeSet<String>>,
) -> (String, Vec<String>) {
    let tokens = scan_header_tokens(src);
    let mut applied = Vec::new();

    // Locate module header `DEFINITIONS ::= BEGIN`, then skip optional `EXPORTS ...;`.
    let begin_pos = tokens
        .windows(3)
        .position(|w| w[0].text == "DEFINITIONS" && w[1].text == "::=" && w[2].text == "BEGIN");
    let Some(pos) = begin_pos else {
        return (src.to_owned(), Vec::new());
    };

    let mut header_idx = pos + 3;
    let mut insert_after_tok = pos + 2; // `BEGIN`

    if tokens.get(header_idx).is_some_and(|t| t.text == "EXPORTS") {
        let Some(semi_rel) = tokens[header_idx + 1..].iter().position(|t| t.text == ";") else {
            return (src.to_owned(), Vec::new());
        };
        let exports_semi = header_idx + 1 + semi_rel;
        insert_after_tok = exports_semi;
        header_idx = exports_semi + 1;
    }

    // Only inspect `IMPORTS` at the module header position (never inside a later `MACRO` body).
    if tokens.get(header_idx).is_some_and(|t| t.text == "IMPORTS") {
        let imp_start_tok = header_idx;
        let Some(semi_rel) = tokens[imp_start_tok + 1..]
            .iter()
            .position(|t| t.text == ";")
        else {
            return (src.to_owned(), Vec::new());
        };
        let semi_tok = imp_start_tok + 1 + semi_rel;

        let clauses = parse_import_clauses(&tokens, imp_start_tok, semi_tok);

        // Determine per-clause removals and additions.
        let mut edits: Vec<(usize, usize, String)> = Vec::new();
        let mut remaining_existing_clauses = 0usize;
        let mut handled_providers: BTreeSet<String> = BTreeSet::new();

        for clause in &clauses {
            let remove_set = unused_to_remove.get(&clause.from_module);
            let mut kept_indices = Vec::new();
            let mut removed_indices = Vec::new();

            for (idx, sym) in clause.symbols.iter().enumerate() {
                if remove_set.is_some_and(|set| set.contains(&sym.name)) {
                    removed_indices.push(idx);
                    applied.push(format!(
                        "Removed unused import '{}' from '{}'",
                        sym.name, clause.from_module
                    ));
                } else {
                    kept_indices.push(idx);
                }
            }

            let mut to_add_here: Vec<String> = Vec::new();
            if handled_providers.insert(clause.from_module.clone())
                && let Some(add_set) = missing_to_add.get(&clause.from_module)
            {
                for sym in add_set {
                    if !clause.symbols.iter().any(|s| s.name == *sym) {
                        to_add_here.push(sym.clone());
                        applied.push(format!(
                            "Added missing import '{sym}' from '{}'",
                            clause.from_module
                        ));
                    }
                }
            }

            if kept_indices.is_empty() && to_add_here.is_empty() {
                // Entire `FROM <Module>` clause is now empty -> drop its span cleanly.
                let drop_start = line_indent_start_if_sole_prefix(src, clause.clause_start)
                    .unwrap_or(clause.clause_start);
                let drop_end = consume_trailing_horizontal_and_eol(src, clause.clause_end)
                    .unwrap_or(clause.clause_end);
                edits.push((drop_start, drop_end, String::new()));
                continue;
            }

            remaining_existing_clauses += 1;

            if kept_indices.is_empty() {
                // All old symbols removed, replaced by newly added symbols.
                if let (Some(first), Some(last)) = (clause.symbols.first(), clause.symbols.last()) {
                    edits.push((first.start, last.end, to_add_here.join(", ")));
                }
                continue;
            }

            let last_kept = kept_indices[kept_indices.len() - 1];
            let mut last_kept_insertion_merged = false;

            for &r in &removed_indices {
                let sym = &clause.symbols[r];
                if r < last_kept {
                    // There is a kept symbol after `r`: drop `sym` + its trailing comma.
                    let after_comma = sym.trailing_comma.map_or(sym.end, |(_, c_end)| c_end);
                    let sole_prefix = line_indent_start_if_sole_prefix(src, sym.start);
                    let eol_after = consume_trailing_horizontal_and_eol(src, after_comma);
                    if let (Some(line_start), Some(line_end)) = (sole_prefix, eol_after) {
                        edits.push((line_start, line_end, String::new()));
                    } else {
                        let next_start = consume_horizontal_spaces(src, after_comma);
                        edits.push((sym.start, next_start, String::new()));
                    }
                } else if r == last_kept + 1 {
                    // First trailing removed symbol after `last_kept`.
                    let prev = &clause.symbols[last_kept];
                    let between = &src[prev.end..sym.start];
                    let del_end = sym.trailing_comma.map_or(sym.end, |(_, c_end)| c_end);
                    let replacement = if to_add_here.is_empty() {
                        String::new()
                    } else {
                        last_kept_insertion_merged = true;
                        format!(", {}", to_add_here.join(", "))
                    };
                    if between.contains("--") {
                        // Preserve `--` comment between `last_kept` and `sym`.
                        if let Some((c_start, c_end)) = prev.trailing_comma {
                            edits.push((c_start, c_end, replacement));
                        } else if !replacement.is_empty() {
                            edits.push((prev.end, prev.end, replacement));
                        }
                        let sole_prefix = line_indent_start_if_sole_prefix(src, sym.start);
                        let eol_after = consume_trailing_horizontal_and_eol(src, del_end);
                        if let (Some(line_start), Some(line_end)) = (sole_prefix, eol_after) {
                            edits.push((line_start, line_end, String::new()));
                        } else {
                            edits.push((sym.start, del_end, String::new()));
                        }
                    } else {
                        edits.push((prev.end, del_end, replacement));
                    }
                } else {
                    // Additional trailing removed symbol after `last_kept + 1`.
                    let del_end = sym.trailing_comma.map_or(sym.end, |(_, c_end)| c_end);
                    let sole_prefix = line_indent_start_if_sole_prefix(src, sym.start);
                    let eol_after = consume_trailing_horizontal_and_eol(src, del_end);
                    if let (Some(line_start), Some(line_end)) = (sole_prefix, eol_after) {
                        edits.push((line_start, line_end, String::new()));
                    } else {
                        edits.push((sym.start, del_end, String::new()));
                    }
                }
            }

            if !to_add_here.is_empty() && !last_kept_insertion_merged {
                let anchor = clause.symbols[last_kept].end;
                edits.push((anchor, anchor, format!(", {}", to_add_here.join(", "))));
            }
        }

        // Collect new `FROM <Provider>` clauses for providers not yet in `IMPORTS`.
        let mut new_clauses: Vec<RawImportClause> = Vec::new();
        for (provider, syms) in missing_to_add {
            if handled_providers.contains(provider) {
                continue;
            }
            let mut list = Vec::new();
            for sym in syms {
                list.push(sym.clone());
                applied.push(format!("Added missing import '{sym}' from '{provider}'"));
            }
            if !list.is_empty() {
                new_clauses.push(RawImportClause {
                    symbols: list,
                    from_module: provider.clone(),
                });
            }
        }

        if applied.is_empty() {
            return (src.to_owned(), Vec::new());
        }

        let block_start = tokens[imp_start_tok].start;
        let block_end = tokens[semi_tok].end;

        // If every clause in `IMPORTS` is gone and no new clauses are added, drop the entire block.
        if remaining_existing_clauses == 0 && new_clauses.is_empty() {
            let drop_start =
                line_indent_start_if_sole_prefix(src, block_start).unwrap_or(block_start);
            let drop_end = consume_trailing_horizontal_and_eol(src, block_end).unwrap_or(block_end);
            let mut out = String::with_capacity(src.len());
            out.push_str(&src[..drop_start]);
            out.push_str(&src[drop_end..]);
            return (out, applied);
        }

        // If all existing clauses were dropped but new clauses are being added, render cleanly.
        if remaining_existing_clauses == 0 {
            let mut out = String::with_capacity(src.len() + 128);
            out.push_str(&src[..block_start]);
            out.push_str(&render_imports_block(&new_clauses));
            out.push_str(&src[block_end..]);
            return (out, applied);
        }

        // Append any brand-new `FROM <Provider>` clauses right before `;`.
        if !new_clauses.is_empty() {
            let mut extra = String::new();
            for clause in &new_clauses {
                extra.push('\n');
                extra.push_str("    ");
                extra.push_str(&clause.symbols.join(", "));
                extra.push('\n');
                extra.push_str("        FROM ");
                extra.push_str(&clause.from_module);
            }
            let semi_pos = tokens[semi_tok].start;
            edits.push((semi_pos, semi_pos, extra));
        }

        // Apply non-overlapping edits from highest byte offset to lowest.
        edits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        let mut out = src.to_owned();
        for (start, end, replacement) in edits {
            out.replace_range(start..end, &replacement);
        }
        return (out, applied);
    }

    // No header `IMPORTS` block: only possible fix is adding missing imports after `BEGIN` or `EXPORTS ...;`.
    if missing_to_add.is_empty() {
        return (src.to_owned(), Vec::new());
    }

    let mut insert_at = tokens[insert_after_tok].end;
    if src[insert_at..].starts_with("\r\n") {
        insert_at += 2;
    } else if src[insert_at..].starts_with('\n') {
        insert_at += 1;
    }

    let mut clauses = Vec::new();
    for (provider, syms) in missing_to_add {
        let mut list = Vec::new();
        for sym in syms {
            list.push(sym.clone());
            applied.push(format!("Added missing import '{sym}' from '{provider}'"));
        }
        clauses.push(RawImportClause {
            symbols: list,
            from_module: provider.clone(),
        });
    }

    let mut out = String::with_capacity(src.len() + 128);
    out.push_str(&src[..insert_at]);
    out.push_str(&render_imports_block(&clauses));
    out.push('\n');
    out.push_str(&src[insert_at..]);
    (out, applied)
}

fn render_imports_block(clauses: &[RawImportClause]) -> String {
    let mut out = String::from("IMPORTS\n");
    for (idx, clause) in clauses.iter().enumerate() {
        out.push_str("    ");
        out.push_str(&clause.symbols.join(", "));
        out.push('\n');
        out.push_str("        FROM ");
        out.push_str(&clause.from_module);
        if idx + 1 == clauses.len() {
            out.push(';');
        } else {
            out.push('\n');
        }
    }
    out
}

/// Generates a clean unified diff (`--- a/<name>` / `+++ b/<name>`) between `old` and `new`.
#[must_use]
pub fn unified_diff(filename: &str, old: &str, new: &str) -> String {
    if old == new {
        return String::new();
    }
    let old_lines: Vec<&str> = old.lines().collect();
    let new_lines: Vec<&str> = new.lines().collect();

    // Find common prefix and common suffix lines.
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix + prefix < old_lines.len()
        && suffix + prefix < new_lines.len()
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let ctx = 3usize;
    let hunk_old_start = prefix.saturating_sub(ctx);
    let hunk_new_start = prefix.saturating_sub(ctx);
    let hunk_old_end = (old_lines.len() - suffix + ctx).min(old_lines.len());
    let hunk_new_end = (new_lines.len() - suffix + ctx).min(new_lines.len());

    let old_count = hunk_old_end - hunk_old_start;
    let new_count = hunk_new_end - hunk_new_start;

    let mut out = String::new();
    let _ = writeln!(out, "--- a/{filename}");
    let _ = writeln!(out, "+++ b/{filename}");
    let _ = writeln!(
        out,
        "@@ -{},{} +{},{} @@",
        hunk_old_start + 1,
        old_count,
        hunk_new_start + 1,
        new_count
    );

    for line in &old_lines[hunk_old_start..prefix] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[prefix..old_lines.len() - suffix] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in &new_lines[prefix..new_lines.len() - suffix] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[old_lines.len() - suffix..hunk_old_end] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }

    out
}

// ============================================================================
// Formatting (text, json, SARIF 2.1.0)
// ============================================================================

fn format_text(report: &LintReport) -> String {
    let mut out = String::new();
    for d in &report.diagnostics {
        let loc = match (&d.file, d.line, d.column) {
            (Some(f), Some(l), Some(c)) => format!("{f}:{l}:{c}"),
            (Some(f), Some(l), None) => format!("{f}:{l}"),
            (Some(f), None, _) => f.clone(),
            (None, Some(l), Some(c)) => format!("{}:{l}:{c}", d.module),
            (None, _, _) => d.module.clone(),
        };
        let _ = writeln!(out, "{loc}: {}[{}]: {}", d.severity, d.check, d.message);
    }
    out
}

#[derive(Serialize)]
struct JsonLintPayload<'a> {
    modules_checked: &'a [String],
    error_count: usize,
    warning_count: usize,
    diagnostics: &'a [LintDiagnostic],
}

fn format_json(report: &LintReport) -> Result<String, TrishulError> {
    let payload = JsonLintPayload {
        modules_checked: &report.modules_checked,
        error_count: report.error_count(),
        warning_count: report.warning_count(),
        diagnostics: &report.diagnostics,
    };
    serde_json::to_string_pretty(&payload).map_err(|err| TrishulError::CodeGen {
        module: "linter".to_owned(),
        message: format!("failed to serialize lint JSON report: {err}"),
    })
}

#[derive(Serialize)]
struct SarifLog<'a> {
    #[serde(rename = "$schema")]
    schema: &'static str,
    version: &'static str,
    runs: Vec<SarifRun<'a>>,
}

#[derive(Serialize)]
struct SarifRun<'a> {
    tool: SarifTool,
    results: Vec<SarifResult<'a>>,
}

#[derive(Serialize)]
struct SarifTool {
    driver: SarifDriver,
}

#[derive(Serialize)]
struct SarifDriver {
    name: &'static str,
    version: &'static str,
    #[serde(rename = "informationUri")]
    information_uri: &'static str,
    rules: Vec<SarifRule>,
}

#[derive(Serialize)]
struct SarifRule {
    id: &'static str,
    name: &'static str,
    #[serde(rename = "shortDescription")]
    short_description: SarifMessage<'static>,
    #[serde(rename = "defaultConfiguration")]
    default_configuration: SarifRuleConfig,
}

#[derive(Serialize)]
struct SarifRuleConfig {
    level: &'static str,
}

#[derive(Serialize)]
struct SarifMessage<'a> {
    text: &'a str,
}

#[derive(Serialize)]
struct SarifResult<'a> {
    #[serde(rename = "ruleId")]
    rule_id: &'static str,
    level: &'static str,
    message: SarifMessage<'a>,
    locations: Vec<SarifLocation>,
}

#[derive(Serialize)]
struct SarifLocation {
    #[serde(rename = "physicalLocation")]
    physical_location: SarifPhysicalLocation,
}

#[derive(Serialize)]
struct SarifPhysicalLocation {
    #[serde(rename = "artifactLocation")]
    artifact_location: SarifArtifactLocation,
    #[serde(skip_serializing_if = "Option::is_none")]
    region: Option<SarifRegion>,
}

#[derive(Serialize)]
struct SarifArtifactLocation {
    uri: String,
}

#[derive(Serialize)]
struct SarifRegion {
    #[serde(rename = "startLine")]
    start_line: usize,
    #[serde(rename = "startColumn", skip_serializing_if = "Option::is_none")]
    start_column: Option<usize>,
}

fn format_sarif(report: &LintReport) -> Result<String, TrishulError> {
    let rules: Vec<SarifRule> = CheckId::ALL
        .iter()
        .map(|&check| SarifRule {
            id: check.as_str(),
            name: check.as_str(),
            short_description: SarifMessage {
                text: check.description(),
            },
            default_configuration: SarifRuleConfig {
                level: check.default_severity().sarif_level(),
            },
        })
        .collect();

    let results: Vec<SarifResult<'_>> = report
        .diagnostics
        .iter()
        .map(|d| {
            let uri = d
                .file
                .as_deref()
                .map_or_else(|| format!("{}.mib", d.module), |f| f.replace('\\', "/"));
            let region = d.line.map(|l| SarifRegion {
                start_line: l,
                start_column: d.column,
            });
            SarifResult {
                rule_id: d.check.as_str(),
                level: d.severity.sarif_level(),
                message: SarifMessage { text: &d.message },
                locations: vec![SarifLocation {
                    physical_location: SarifPhysicalLocation {
                        artifact_location: SarifArtifactLocation { uri },
                        region,
                    },
                }],
            }
        })
        .collect();

    let log = SarifLog {
        schema: "https://json.schemastore.org/sarif-2.1.0.json",
        version: "2.1.0",
        runs: vec![SarifRun {
            tool: SarifTool {
                driver: SarifDriver {
                    name: "trishul-smi",
                    version: VERSION,
                    information_uri: "https://github.com/tosumitdhaka/trishul-smi-rust",
                    rules,
                },
            },
            results,
        }],
    };

    serde_json::to_string_pretty(&log).map_err(|err| TrishulError::CodeGen {
        module: "linter".to_owned(),
        message: format!("failed to serialize SARIF 2.1.0 report: {err}"),
    })
}

// ============================================================================
// Helper predicates
// ============================================================================

fn is_blank(s: Option<&str>) -> bool {
    s.is_none_or(|v| v.trim().is_empty())
}

fn is_builtin_asn1_type(name: &str) -> bool {
    BUILTIN_ASN1_TYPES
        .iter()
        .any(|b| b.eq_ignore_ascii_case(name.trim()))
}

fn is_builtin_oid_root(name: &str) -> bool {
    BUILTIN_ASN1_OID_ROOTS.contains(&name)
}

/// Extracts the primary referenced type name from a `SYNTAX` or `base_type` expression.
fn extract_referenced_type_name(syntax: &str) -> Option<String> {
    let mut s = syntax.trim();
    if s.is_empty() {
        return None;
    }
    // Strip `SEQUENCE OF ` prefix.
    if s.len() >= 12 && s.as_bytes()[..12].eq_ignore_ascii_case(b"SEQUENCE OF ") {
        s = s[12..].trim();
    }
    // Strip trailing constraints or enum braces if present.
    if let Some(idx) = s.find(['(', '{']) {
        s = s[..idx].trim();
    }
    if s.is_empty() || is_builtin_asn1_type(s) {
        return None;
    }
    // Ignore `SEQUENCE { ... }` or `CHOICE { ... }` bare structural headers.
    if s.eq_ignore_ascii_case("SEQUENCE") || s.eq_ignore_ascii_case("CHOICE") {
        return None;
    }
    Some(s.to_owned())
}

fn collect_local_symbols(module: &MibModule) -> BTreeSet<&str> {
    let mut set = BTreeSet::new();
    set.insert(module.name.as_str());
    for k in module.objects.keys() {
        set.insert(k.as_str());
    }
    for k in module.notifications.keys() {
        set.insert(k.as_str());
    }
    for k in module.types.keys() {
        set.insert(k.as_str());
    }
    for k in &module.macro_body_symbols {
        set.insert(k.as_str());
    }
    set
}

fn collect_imported_map(module: &MibModule) -> BTreeMap<&str, &str> {
    let mut map = BTreeMap::new();
    for (imp_mod, syms) in &module.imports {
        for sym in syms {
            map.entry(sym.as_str()).or_insert(imp_mod.as_str());
        }
    }
    map
}

fn module_defines_symbol(module: &MibModule, sym: &str) -> bool {
    module.types.contains_key(sym)
        || module.objects.contains_key(sym)
        || module.notifications.contains_key(sym)
        || module.macro_body_symbols.contains(sym)
}

fn find_symbol_providers(
    sym: &str,
    excluding_module: &str,
    closure: &ClosureContext,
) -> Vec<String> {
    let mut providers = Vec::new();
    for (name, m) in &closure.modules {
        if name == excluding_module {
            continue;
        }
        if module_defines_symbol(m, sym) {
            providers.push(name.clone());
        }
    }
    providers
}

fn collect_used_symbols(module: &MibModule) -> BTreeSet<String> {
    let mut used = BTreeSet::new();

    for sym in &module.referenced_symbols {
        used.insert(sym.clone());
    }

    for obj in module.objects.values().chain(module.notifications.values()) {
        used.insert(obj.object_type.clone());
        if let Some(syntax) = obj.syntax.as_deref()
            && let Some(t) = extract_referenced_type_name(syntax)
        {
            used.insert(t);
        }
        if let Some(parent) = &obj.oid_parent {
            used.insert(parent.clone());
        }
        if let Some(ent) = &obj.enterprise {
            used.insert(ent.clone());
        }
        if let Some(aug) = &obj.augments {
            used.insert(aug.clone());
        }
        for idx in &obj.index {
            used.insert(idx.object.clone());
        }
        for member in &obj.members {
            used.insert(member.clone());
        }
    }

    for typ in module.types.values() {
        if typ.is_textual_convention {
            used.insert("TEXTUAL-CONVENTION".to_owned());
        }
        if let Some(base) = typ.base_type.as_deref()
            && let Some(t) = extract_referenced_type_name(base)
        {
            used.insert(t);
        }
    }

    used
}

/// Validates an RFC 2578 named-number label (`^[a-z][A-Za-z0-9-]*$`, no trailing `-`, no `--`).
#[must_use]
pub fn is_valid_named_number_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_lowercase() {
        return false;
    }
    if bytes.last() == Some(&b'-') {
        return false;
    }
    let mut prev_hyphen = false;
    for &b in &bytes[1..] {
        if b == b'-' {
            if prev_hyphen {
                return false;
            }
            prev_hyphen = true;
        } else if b.is_ascii_alphanumeric() {
            prev_hyphen = false;
        } else {
            return false;
        }
    }
    true
}

/// Convenience helper for reading a local file into a [`FixSource`].
///
/// # Errors
///
/// Returns [`TrishulError::Writer`] if the file cannot be read as UTF-8.
pub fn read_local_fix_source(path: &Path) -> Result<FixSource, TrishulError> {
    let content = fs::read_to_string(path).map_err(|err| TrishulError::Writer {
        module: path.display().to_string(),
        path: path.to_path_buf(),
        source: Arc::new(err),
    })?;
    Ok(FixSource {
        content,
        local_path: Some(path.to_path_buf()),
        is_local_file: true,
        origin: path.display().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::scan_header_tokens;

    #[test]
    fn scan_header_tokens_handles_escaped_quotes() {
        let src = r#"
ESC-MIB DEFINITIONS ::= BEGIN
-- "comment with \"quote\""
DESCRIPTION "hello \"world\""
IMPORTS
    OBJECT-TYPE FROM SNMPv2-SMI;
END
"#;
        let tokens = scan_header_tokens(src);
        let texts: Vec<&str> = tokens.iter().map(|t| t.text).collect();
        assert!(texts.contains(&"IMPORTS"), "got tokens: {texts:?}");
        assert!(texts.contains(&"OBJECT-TYPE"), "got tokens: {texts:?}");
        assert!(texts.contains(&"SNMPv2-SMI"), "got tokens: {texts:?}");

        let trailing_bs = r#"A "path\\" B"#;
        let texts2: Vec<&str> = scan_header_tokens(trailing_bs)
            .into_iter()
            .map(|t| t.text)
            .collect();
        assert_eq!(texts2, vec!["A", "B"]);
    }

    #[test]
    fn scan_header_tokens_handles_escape_edge_cases() {
        // Triple backslash before quote escapes the quote; string closes at the following `"`.
        let triple_bs = r#"A "a\\\"b" B"#;
        let tokens: Vec<&str> = scan_header_tokens(triple_bs)
            .into_iter()
            .map(|t| t.text)
            .collect();
        assert_eq!(tokens, vec!["A", "B"]);

        // Escaped quote at index 0 of string body does not prematurely close the string.
        let leading_escaped = r#""\" still-in-string" A"#;
        let tokens: Vec<&str> = scan_header_tokens(leading_escaped)
            .into_iter()
            .map(|t| t.text)
            .collect();
        assert_eq!(tokens, vec!["A"]);

        // Leading backslash at index 0 outside a string is skipped, so `"A"` is scanned as a string.
        let escaped_at_zero = r#"\"A" B"#;
        let tokens: Vec<&str> = scan_header_tokens(escaped_at_zero)
            .into_iter()
            .map(|t| t.text)
            .collect();
        assert_eq!(tokens, vec!["B"]);

        // Unterminated strings at EOF terminate cleanly without panic or out-of-bounds.
        for eof_case in [
            r#"A "unterminated"#,
            r#"A "trailing-bs\"#,
            r#"A "end-bs\\"#,
        ] {
            let tokens: Vec<&str> = scan_header_tokens(eof_case)
                .into_iter()
                .map(|t| t.text)
                .collect();
            assert_eq!(tokens, vec!["A"], "case: {eof_case}");
        }
    }
}
