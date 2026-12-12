//! Integration tests for the 12-rule semantic linter, auto-fixer, and formatters.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use trishul_smi::{
    CheckId, ClosureContext, CompileMode, CompilerConfig, FailLevel, FileReader, FixSource,
    LintConfig, LintFormat, LintProfile, LintReport, LintSeverity, MibResolver, apply_fixes,
    lint_closure, lint_module, parse_mib, read_local_fix_source, resolve_oids,
};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn make_temp_dir(tag: &str) -> PathBuf {
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "trishul_smi_p7_lint_{tag}_{}_{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn parse_and_resolve(sources: &[(&str, &str)], mode: CompileMode) -> ClosureContext {
    let mut ctx = ClosureContext::default();
    for &(_, src) in sources {
        let m = parse_mib(src, mode).unwrap();
        ctx.modules.insert(m.name.clone(), m);
    }
    resolve_oids(&mut ctx);
    ctx
}

const PROVIDER_SMI: &str = r#"
PROV-SMI DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, MODULE-IDENTITY, Integer32, enterprises
        FROM SNMPv2-SMI
    TEXTUAL-CONVENTION
        FROM SNMPv2-TC;

provRoot OBJECT IDENTIFIER ::= { enterprises 99991 }

ProvString ::= TEXTUAL-CONVENTION
    STATUS current
    DESCRIPTION "Provider string type."
    SYNTAX OCTET STRING (SIZE (0..64))

provIndex OBJECT-TYPE
    SYNTAX Integer32 (1..100)
    MAX-ACCESS not-accessible
    STATUS current
    DESCRIPTION "Provider index column."
    ::= { provRoot 1 }
END
"#;

#[test]
#[allow(clippy::too_many_lines)]
fn core_profile_covers_all_eight_rules_with_exact_severities() {
    let core_checks = LintProfile::Core.checks();
    assert_eq!(core_checks.len(), 8);
    let strict_checks = LintProfile::Strict.checks();
    assert_eq!(strict_checks.len(), 12);

    // 1. missing-import (type -> error, oid parent / member -> warning) + skip DEFVAL enum labels
    // 2. undefined-type (error)
    // 3. unresolvable-oid (error)
    // 4. unused-import (warning)
    // 5. duplicate-oid-arc (warning)
    // 6. missing-status (warning)
    // 7. missing-description (warning)
    // 8. duplicate-enum-label (error)
    let bad_mib = r#"
BAD-CORE-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, UnusedSymbol
        FROM SNMPv2-SMI;

badRoot OBJECT IDENTIFIER ::= { unknownParent 1 }

badScalarA OBJECT-TYPE
    SYNTAX ProvString
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Missing import for ProvString (type role -> error)."
    ::= { iso 3 6 1 4 1 99992 1 }

badScalarB OBJECT-TYPE
    SYNTAX TotallyBogusType
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Undefined type + duplicate OID arc with badScalarA."
    ::= { iso 3 6 1 4 1 99992 1 }

badNoStatusOrDesc OBJECT-TYPE
    SYNTAX INTEGER { up(1), down(2), up(3) }
    MAX-ACCESS read-only
    DEFVAL { up }
    ::= { iso 3 6 1 4 1 99992 2 }
END
"#;

    let ctx = parse_and_resolve(
        &[("PROV-SMI", PROVIDER_SMI), ("BAD-CORE-MIB", bad_mib)],
        CompileMode::Strict,
    );
    let module = &ctx.modules["BAD-CORE-MIB"];
    let core_diags = lint_module(
        module,
        &ctx,
        &LintConfig::new(LintProfile::Core),
        Some("BAD-CORE-MIB.mib"),
        Some(bad_mib),
    );

    let find =
        |check: CheckId| -> Vec<_> { core_diags.iter().filter(|d| d.check == check).collect() };

    // 1. missing-import: ProvString is error, unknownParent is warning, DEFVAL `up` is NOT flagged!
    let mi = find(CheckId::MissingImport);
    assert!(
        mi.iter()
            .any(|d| d.symbol.as_deref() == Some("ProvString") && d.severity == LintSeverity::Error),
        "expected type-role missing-import error for ProvString, got: {mi:?}"
    );
    assert!(
        mi.iter()
            .any(|d| d.symbol.as_deref() == Some("unknownParent")
                && d.severity == LintSeverity::Warning),
        "expected oid-parent missing-import warning for unknownParent, got: {mi:?}"
    );
    assert!(
        !mi.iter().any(|d| d.symbol.as_deref() == Some("up")),
        "DEFVAL/inline enum label 'up' must NOT trigger missing-import, got: {mi:?}"
    );

    // 2. undefined-type (error)
    let ut = find(CheckId::UndefinedType);
    assert_eq!(ut.len(), 1);
    assert_eq!(ut[0].severity, LintSeverity::Error);
    assert_eq!(ut[0].symbol.as_deref(), Some("TotallyBogusType"));

    // 3. unresolvable-oid (error)
    let uo = find(CheckId::UnresolvableOid);
    assert_eq!(uo.len(), 1);
    assert_eq!(uo[0].severity, LintSeverity::Error);
    assert_eq!(uo[0].symbol.as_deref(), Some("badRoot"));

    // 4. unused-import (warning)
    let ui = find(CheckId::UnusedImport);
    assert_eq!(ui.len(), 1);
    assert_eq!(ui[0].severity, LintSeverity::Warning);
    assert_eq!(ui[0].symbol.as_deref(), Some("UnusedSymbol"));

    // 5. duplicate-oid-arc (warning)
    let doa = find(CheckId::DuplicateOidArc);
    assert_eq!(doa.len(), 1);
    assert_eq!(doa[0].severity, LintSeverity::Warning);

    // 6. missing-status (warning)
    let ms = find(CheckId::MissingStatus);
    assert_eq!(ms.len(), 1);
    assert_eq!(ms[0].severity, LintSeverity::Warning);
    assert_eq!(ms[0].symbol.as_deref(), Some("badNoStatusOrDesc"));

    // 7. missing-description (warning)
    let md = find(CheckId::MissingDescription);
    assert_eq!(md.len(), 1);
    assert_eq!(md[0].severity, LintSeverity::Warning);
    assert_eq!(md[0].symbol.as_deref(), Some("badNoStatusOrDesc"));

    // 8. duplicate-enum-label (error)
    let del = find(CheckId::DuplicateEnumLabel);
    assert_eq!(del.len(), 1);
    assert_eq!(del[0].severity, LintSeverity::Error);
    assert_eq!(del[0].symbol.as_deref(), Some("badNoStatusOrDesc"));
    assert!(del[0].line.is_some());

    // Strict profile must NOT mutate any core rule severities.
    let strict_diags = lint_module(
        module,
        &ctx,
        &LintConfig::new(LintProfile::Strict),
        Some("BAD-CORE-MIB.mib"),
        Some(bad_mib),
    );
    for core_d in &core_diags {
        assert!(
            strict_diags.iter().any(|sd| sd.check == core_d.check
                && sd.symbol == core_d.symbol
                && sd.severity == core_d.severity),
            "strict profile mutated core diagnostic: {core_d:?}"
        );
    }
}

#[test]
fn strict_profile_adds_four_strict_only_rules() {
    // 65-character identifier (> 64)
    let long_ident = "a".repeat(65);
    let mib = format!(
        r#"
STRICT-TEST-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, Integer32
        FROM SNMPv2-SMI;

strictRoot OBJECT IDENTIFIER ::= {{ iso 3 6 1 4 1 99993 }}

{long_ident} OBJECT-TYPE
    SYNTAX INTEGER {{ UpperBad(1), dupOne(2), dupTwo(2) }}
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Triggers identifier-length, invalid-named-number-label, and duplicate-enum-value."
    ::= {{ strictRoot 1 }}

strictEntry OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS not-accessible
    STATUS current
    DESCRIPTION "Row with invalid INDEX references."
    INDEX {{ strictRoot, nonexistentIdx }}
    ::= {{ strictRoot 2 }}
END
"#
    );

    // Parse in Permissive mode so `UpperBad(1)` is rescued into `enums`.
    let ctx = parse_and_resolve(&[("STRICT-TEST-MIB", &mib)], CompileMode::Permissive);
    let module = &ctx.modules["STRICT-TEST-MIB"];

    let core_diags = lint_module(
        module,
        &ctx,
        &LintConfig::new(LintProfile::Core),
        None,
        None,
    );
    for strict_only in CheckId::STRICT_ONLY {
        assert!(
            !core_diags.iter().any(|d| d.check == strict_only),
            "core profile must not emit strict-only check {strict_only}"
        );
    }

    let strict_diags = lint_module(
        module,
        &ctx,
        &LintConfig::new(LintProfile::Strict),
        Some("STRICT-TEST-MIB.mib"),
        Some(&mib),
    );

    // 9. invalid-named-number-label (warning)
    let innl: Vec<_> = strict_diags
        .iter()
        .filter(|d| d.check == CheckId::InvalidNamedNumberLabel)
        .collect();
    assert_eq!(innl.len(), 1);
    assert_eq!(innl[0].severity, LintSeverity::Warning);
    assert_eq!(innl[0].symbol.as_deref(), Some("UpperBad"));

    // 10. identifier-length (warning)
    let idl: Vec<_> = strict_diags
        .iter()
        .filter(|d| d.check == CheckId::IdentifierLength)
        .collect();
    assert_eq!(idl.len(), 1);
    assert_eq!(idl[0].severity, LintSeverity::Warning);
    assert_eq!(idl[0].symbol.as_deref(), Some(long_ident.as_str()));

    // 11. duplicate-enum-value (warning)
    let dev: Vec<_> = strict_diags
        .iter()
        .filter(|d| d.check == CheckId::DuplicateEnumValue)
        .collect();
    assert_eq!(dev.len(), 1);
    assert_eq!(dev[0].severity, LintSeverity::Warning);

    // 12. invalid-index-reference (error) — both `strictRoot` (OBJECT IDENTIFIER, not OBJECT-TYPE) and `nonexistentIdx`
    let iir: Vec<_> = strict_diags
        .iter()
        .filter(|d| d.check == CheckId::InvalidIndexReference)
        .collect();
    assert_eq!(iir.len(), 2);
    assert!(iir.iter().all(|d| d.severity == LintSeverity::Error));
}

#[test]
fn select_ignore_and_fail_level_gating() {
    let mib = r"
FILTER-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, Integer32, UnusedSym
        FROM SNMPv2-SMI;

onlyWarn OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS read-only
    ::= { iso 3 6 1 4 1 99994 1 }
END
";
    let ctx = parse_and_resolve(&[("FILTER-MIB", mib)], CompileMode::Strict);
    let module = &ctx.modules["FILTER-MIB"];

    // Only select unused-import and missing-status, then ignore missing-status.
    let cfg = LintConfig {
        profile: LintProfile::Core,
        select: BTreeSet::from([CheckId::UnusedImport, CheckId::MissingStatus]),
        ignore: BTreeSet::from([CheckId::MissingStatus]),
        fail_level: FailLevel::Error,
    };
    let diags = lint_module(module, &ctx, &cfg, None, None);
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].check, CheckId::UnusedImport);

    let report = LintReport {
        modules_checked: vec!["FILTER-MIB".to_owned()],
        diagnostics: diags,
    };
    assert_eq!(report.error_count(), 0);
    assert_eq!(report.warning_count(), 1);
    assert!(!report.has_failures(FailLevel::Error));
    assert!(report.has_failures(FailLevel::All));
}

#[test]
fn autofix_modifies_local_file_and_skips_nonlocal_or_outside_dir() {
    let dir = make_temp_dir("autofix");
    let mib_path = dir.join("FIXABLE-MIB.mib");
    let original = r#"-- Leading license comment must be preserved
FIXABLE-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, UnusedFromSmi
        FROM SNMPv2-SMI
    CompletelyUnused
        FROM SNMPv2-TC;

-- Comment before scalar must be preserved
fixScalar OBJECT-TYPE
    SYNTAX ProvString
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Uses ProvString without importing it."
    ::= { iso 3 6 1 4 1 99995 1 }
END
"#;
    fs::write(&mib_path, original).unwrap();

    let ctx = parse_and_resolve(
        &[("PROV-SMI", PROVIDER_SMI), ("FIXABLE-MIB", original)],
        CompileMode::Strict,
    );
    let module = &ctx.modules["FIXABLE-MIB"];

    // 1. Non-local source (simulating ZIP or HTTP) must NEVER be modified.
    let zip_source = FixSource {
        content: original.to_owned(),
        local_path: None,
        is_local_file: false,
        origin: "zip:///tmp/archive.zip#FIXABLE-MIB.mib".to_owned(),
    };
    let zip_res = apply_fixes(module, &ctx, &zip_source, std::slice::from_ref(&dir), true).unwrap();
    assert!(!zip_res.written);
    assert!(zip_res.skipped_reason.is_some());
    assert_eq!(zip_res.diff, "");

    // 2. Local file outside allowed --mib-dir must be skipped.
    let other_dir = make_temp_dir("other_root");
    let local_source = read_local_fix_source(&mib_path).unwrap();
    let outside_res = apply_fixes(
        module,
        &ctx,
        &local_source,
        std::slice::from_ref(&other_dir),
        true,
    )
    .unwrap();
    assert!(!outside_res.written);
    assert!(outside_res.skipped_reason.is_some());

    // 3. --diff mode (write = false) generates unified diff without modifying disk.
    let diff_res = apply_fixes(
        module,
        &ctx,
        &local_source,
        std::slice::from_ref(&dir),
        false,
    )
    .unwrap();
    assert!(!diff_res.written);
    assert!(diff_res.skipped_reason.is_none());
    assert!(diff_res.diff.contains("--- a/FIXABLE-MIB.mib"));
    assert!(diff_res.diff.contains("+++ b/FIXABLE-MIB.mib"));
    assert!(diff_res.diff.contains("-    OBJECT-TYPE, UnusedFromSmi"));
    assert!(diff_res.diff.contains("FROM PROV-SMI"));
    assert_eq!(fs::read_to_string(&mib_path).unwrap(), original);

    // 4. --fix mode (write = true) atomically updates disk and preserves comments.
    let fix_res = apply_fixes(
        module,
        &ctx,
        &local_source,
        std::slice::from_ref(&dir),
        true,
    )
    .unwrap();
    assert!(fix_res.written);
    assert_eq!(fix_res.applied_fixes.len(), 3);
    let after = fs::read_to_string(&mib_path).unwrap();
    assert!(after.contains("-- Leading license comment must be preserved"));
    assert!(after.contains("-- Comment before scalar must be preserved"));
    assert!(!after.contains("UnusedFromSmi"));
    assert!(!after.contains("CompletelyUnused"));
    assert!(!after.contains("FROM SNMPv2-TC"));
    assert!(after.contains("ProvString"));
    assert!(after.contains("FROM PROV-SMI"));

    // Re-parse and re-lint fixed file: zero missing-import or unused-import diagnostics!
    let ctx_after = parse_and_resolve(
        &[("PROV-SMI", PROVIDER_SMI), ("FIXABLE-MIB", &after)],
        CompileMode::Strict,
    );
    let diags_after = lint_module(
        &ctx_after.modules["FIXABLE-MIB"],
        &ctx_after,
        &LintConfig::new(LintProfile::Core),
        Some("FIXABLE-MIB.mib"),
        Some(&after),
    );
    assert!(
        diags_after.is_empty(),
        "expected clean lint after auto-fix, got: {diags_after:?}"
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&other_dir);
}

#[test]
fn sarif_2_1_0_json_and_text_formatters() {
    let mib = r#"
SARIF-TEST-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, UnusedOne
        FROM SNMPv2-SMI;

sarifObj OBJECT-TYPE
    SYNTAX MissingUnknownType
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Obj with undefined type."
    ::= { iso 3 6 1 4 1 99996 1 }
END
"#;
    let ctx = parse_and_resolve(&[("SARIF-TEST-MIB", mib)], CompileMode::Strict);
    let source_paths = BTreeMap::from([(
        "SARIF-TEST-MIB".to_owned(),
        "mibs/SARIF-TEST-MIB.mib".to_owned(),
    )]);
    let source_texts = BTreeMap::from([("SARIF-TEST-MIB".to_owned(), mib.to_owned())]);

    let report = lint_closure(
        &ctx,
        &["SARIF-TEST-MIB".to_owned()],
        &LintConfig::new(LintProfile::Core),
        &source_paths,
        &source_texts,
    );
    assert_eq!(report.error_count(), 1);
    assert_eq!(report.warning_count(), 1);

    // Text output
    let text = report.format(LintFormat::Text).unwrap();
    assert!(text.contains("error[undefined-type]"));
    assert!(text.contains("warning[unused-import]"));

    // JSON output
    let json_str = report.format(LintFormat::Json).unwrap();
    let json_val: serde_json::Value = serde_json::from_str(&json_str).unwrap();
    assert_eq!(json_val["error_count"], 1);
    assert_eq!(json_val["warning_count"], 1);
    assert_eq!(json_val["diagnostics"].as_array().unwrap().len(), 2);

    // SARIF 2.1.0 schema validation
    let sarif_str = report.format(LintFormat::Sarif).unwrap();
    let sarif: serde_json::Value = serde_json::from_str(&sarif_str).unwrap();
    assert_eq!(
        sarif["$schema"],
        "https://json.schemastore.org/sarif-2.1.0.json"
    );
    assert_eq!(sarif["version"], "2.1.0");
    let run = &sarif["runs"][0];
    assert_eq!(run["tool"]["driver"]["name"], "trishul-smi");
    let rules = run["tool"]["driver"]["rules"].as_array().unwrap();
    assert_eq!(rules.len(), 12);

    let results = run["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    let undef = results
        .iter()
        .find(|r| r["ruleId"] == "undefined-type")
        .unwrap();
    assert_eq!(undef["level"], "error");
    assert_eq!(
        undef["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
        "mibs/SARIF-TEST-MIB.mib"
    );
    assert!(
        undef["locations"][0]["physicalLocation"]["region"]["startLine"]
            .as_u64()
            .unwrap()
            >= 1
    );
}

#[test]
fn golden_fixture_mibs_have_zero_missing_import_or_undefined_type_errors() {
    let fixture_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mibs");
    let reader = FileReader::new(&fixture_dir, 10 * 1024 * 1024).unwrap();
    let cfg = CompilerConfig {
        cache_dir: None,
        ..CompilerConfig::default()
    };
    let resolver = MibResolver::new(&reader, &cfg);
    let outcome = resolver
        .resolve(&["IF-MIB", "SNMPv2-MIB", "IPV6-TC", "TEST-E2E-MIB"])
        .unwrap();

    for target in ["IF-MIB", "SNMPv2-MIB", "IPV6-TC", "TEST-E2E-MIB"] {
        let m = &outcome.context.modules[target];
        let diags = lint_module(
            m,
            &outcome.context,
            &LintConfig::new(LintProfile::Core),
            None,
            None,
        );
        let fatal: Vec<_> = diags
            .iter()
            .filter(|d| {
                matches!(
                    d.check,
                    CheckId::MissingImport | CheckId::UndefinedType | CheckId::UnresolvableOid
                ) && d.severity == LintSeverity::Error
            })
            .collect();
        assert!(
            fatal.is_empty(),
            "unexpected fatal lint errors in golden MIB {target}: {fatal:?}"
        );
    }
}

#[test]
fn autofix_drops_empty_imports_inserts_new_imports_and_skips_ambiguous_provider() {
    let dir = make_temp_dir("autofix_edge");

    // Case A: All imports unused -> drops entire IMPORTS ...; block.
    let drop_path = dir.join("DROP-EMPTY-MIB.mib");
    let drop_src = r"-- Keep header comment
DROP-EMPTY-MIB DEFINITIONS ::= BEGIN
IMPORTS
    UnusedOnly
        FROM SNMPv2-SMI;

dropRoot OBJECT IDENTIFIER ::= { iso 3 6 1 4 1 99997 }
END
";
    fs::write(&drop_path, drop_src).unwrap();
    let ctx_drop = parse_and_resolve(&[("DROP-EMPTY-MIB", drop_src)], CompileMode::Strict);
    let src_drop = read_local_fix_source(&drop_path).unwrap();
    let res_drop = apply_fixes(
        &ctx_drop.modules["DROP-EMPTY-MIB"],
        &ctx_drop,
        &src_drop,
        std::slice::from_ref(&dir),
        true,
    )
    .unwrap();
    assert!(res_drop.written);
    let drop_after = fs::read_to_string(&drop_path).unwrap();
    assert!(drop_after.contains("-- Keep header comment"));
    assert!(!drop_after.contains("IMPORTS"));
    assert!(parse_mib(&drop_after, CompileMode::Strict).is_ok());

    // Case B: No IMPORTS block + unique provider -> creates new IMPORTS block.
    let insert_path = dir.join("NO-IMPORTS-MIB.mib");
    let insert_src = r"NO-IMPORTS-MIB DEFINITIONS ::= BEGIN
MyDerived ::= ProvString
END
";
    fs::write(&insert_path, insert_src).unwrap();
    let ctx_ins = parse_and_resolve(
        &[("PROV-SMI", PROVIDER_SMI), ("NO-IMPORTS-MIB", insert_src)],
        CompileMode::Strict,
    );
    let src_ins = read_local_fix_source(&insert_path).unwrap();
    let res_ins = apply_fixes(
        &ctx_ins.modules["NO-IMPORTS-MIB"],
        &ctx_ins,
        &src_ins,
        std::slice::from_ref(&dir),
        true,
    )
    .unwrap();
    assert!(res_ins.written);
    let ins_after = fs::read_to_string(&insert_path).unwrap();
    assert!(ins_after.contains(
        "IMPORTS
    ProvString
        FROM PROV-SMI;"
    ));
    assert!(parse_mib(&ins_after, CompileMode::Strict).is_ok());

    // Case C: Ambiguous provider (2 modules define ProvString) -> NOT auto-fixed.
    let prov2 = PROVIDER_SMI.replace("PROV-SMI", "PROV2-SMI");
    let ambig_path = dir.join("AMBIG-MIB.mib");
    fs::write(
        &ambig_path,
        insert_src.replace("NO-IMPORTS-MIB", "AMBIG-MIB"),
    )
    .unwrap();
    let ambig_src_text = fs::read_to_string(&ambig_path).unwrap();
    let ctx_ambig = parse_and_resolve(
        &[
            ("PROV-SMI", PROVIDER_SMI),
            ("PROV2-SMI", &prov2),
            ("AMBIG-MIB", &ambig_src_text),
        ],
        CompileMode::Strict,
    );
    let src_ambig = read_local_fix_source(&ambig_path).unwrap();
    let res_ambig = apply_fixes(
        &ctx_ambig.modules["AMBIG-MIB"],
        &ctx_ambig,
        &src_ambig,
        std::slice::from_ref(&dir),
        true,
    )
    .unwrap();
    assert!(!res_ambig.written);
    assert_eq!(res_ambig.applied_fixes, Vec::<String>::new());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn autofix_inserts_imports_after_exports_and_ignores_macro_body_imports() {
    let dir = make_temp_dir("autofix_exports");
    let mib_path = dir.join("EXPORTS-FIRST-MIB.mib");
    let original = r"EXPORTS-FIRST-MIB DEFINITIONS ::= BEGIN
EXPORTS
    myDerivedType;

-- Later MACRO containing the word IMPORTS must not be mistaken for module-header IMPORTS
MY-MACRO MACRO ::= BEGIN
    TYPE NOTATION ::= IMPORTS
    VALUE NOTATION ::= value(VALUE INTEGER)
END

myDerivedType ::= ProvString
END
";
    fs::write(&mib_path, original).unwrap();

    let ctx = parse_and_resolve(
        &[("PROV-SMI", PROVIDER_SMI), ("EXPORTS-FIRST-MIB", original)],
        CompileMode::Strict,
    );
    let src = read_local_fix_source(&mib_path).unwrap();
    let res = apply_fixes(
        &ctx.modules["EXPORTS-FIRST-MIB"],
        &ctx,
        &src,
        std::slice::from_ref(&dir),
        true,
    )
    .unwrap();
    assert!(res.written);

    let after = fs::read_to_string(&mib_path).unwrap();
    let exports_pos = after.find("EXPORTS").unwrap();
    let exports_semi = after[exports_pos..].find(';').unwrap() + exports_pos;
    let imports_pos = after
        .find("IMPORTS\n    ProvString\n        FROM PROV-SMI;")
        .unwrap();
    assert!(
        imports_pos > exports_semi,
        "IMPORTS must be inserted after EXPORTS ...;, got:\n{after}"
    );
    assert!(
        after.contains("TYPE NOTATION ::= IMPORTS"),
        "MACRO body must remain untouched, got:\n{after}"
    );
    assert!(
        parse_mib(&after, CompileMode::Strict).is_ok(),
        "fixed MIB must re-parse cleanly, got:\n{after}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn autofix_preserves_from_module_oids_and_comments_inside_imports() {
    let dir = make_temp_dir("autofix_oid_comments");
    let mib_path = dir.join("COMMENTS-OID-MIB.mib");
    let original = r#"COMMENTS-OID-MIB DEFINITIONS ::= BEGIN
IMPORTS
    -- Keep this leading comment inside IMPORTS
    OBJECT-TYPE,
    -- Keep this mid-list comment
    UnusedSmiSym
        FROM SNMPv2-SMI -- keep inline FROM comment
    Counter
        FROM RFC1155-SMI { iso org(3) dod(6) 1 }
    UnusedFromTc
        FROM SNMPv2-TC;

oidCommentScalar OBJECT-TYPE
    SYNTAX ProvString
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Uses ProvString and Counter."
    ::= { iso 3 6 1 4 1 99998 1 }

oidCommentCounter OBJECT-TYPE
    SYNTAX Counter
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Uses Counter from RFC1155-SMI."
    ::= { iso 3 6 1 4 1 99998 2 }
END
"#;
    fs::write(&mib_path, original).unwrap();

    let ctx = parse_and_resolve(
        &[("PROV-SMI", PROVIDER_SMI), ("COMMENTS-OID-MIB", original)],
        CompileMode::Strict,
    );
    let src = read_local_fix_source(&mib_path).unwrap();
    let res = apply_fixes(
        &ctx.modules["COMMENTS-OID-MIB"],
        &ctx,
        &src,
        std::slice::from_ref(&dir),
        true,
    )
    .unwrap();
    assert!(res.written);

    let after = fs::read_to_string(&mib_path).unwrap();
    assert!(
        after.contains("-- Keep this leading comment inside IMPORTS"),
        "leading comment inside IMPORTS must be preserved:\n{after}"
    );
    assert!(
        after.contains("-- Keep this mid-list comment"),
        "mid-list comment inside IMPORTS must be preserved:\n{after}"
    );
    assert!(
        after.contains("-- keep inline FROM comment"),
        "inline FROM comment must be preserved:\n{after}"
    );
    assert!(
        after.contains("FROM RFC1155-SMI { iso org(3) dod(6) 1 }"),
        "module OID after FROM must be preserved:\n{after}"
    );
    assert!(
        !after.contains("UnusedSmiSym"),
        "unused symbol must be removed:\n{after}"
    );
    assert!(
        !after.contains("UnusedFromTc"),
        "unused TC symbol must be removed:\n{after}"
    );
    assert!(
        !after.contains("FROM SNMPv2-TC"),
        "empty FROM clause must be dropped:\n{after}"
    );
    assert!(
        after.contains("ProvString"),
        "missing type import must be added:\n{after}"
    );
    assert!(
        after.contains("FROM PROV-SMI"),
        "new FROM PROV-SMI clause must be added:\n{after}"
    );
    assert!(
        parse_mib(&after, CompileMode::Strict).is_ok(),
        "fixed MIB must re-parse cleanly:\n{after}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn autofix_fails_closed_when_allowed_mib_dirs_is_empty() {
    let dir = make_temp_dir("autofix_fail_closed");
    let mib_path = dir.join("FAIL-CLOSED-MIB.mib");
    let original = r"FAIL-CLOSED-MIB DEFINITIONS ::= BEGIN
    IMPORTS
        UnusedOnly
            FROM SNMPv2-SMI;

fcRoot OBJECT IDENTIFIER ::= { iso 3 6 1 4 1 99999 }
END
";
    fs::write(&mib_path, original).unwrap();

    let ctx = parse_and_resolve(&[("FAIL-CLOSED-MIB", original)], CompileMode::Strict);
    let src = read_local_fix_source(&mib_path).unwrap();

    // Empty allowed_mib_dirs must fail closed and NEVER modify disk.
    let refused = apply_fixes(&ctx.modules["FAIL-CLOSED-MIB"], &ctx, &src, &[], true).unwrap();
    assert!(!refused.written);
    assert!(refused.skipped_reason.is_some());
    assert_eq!(refused.diff, "");
    assert_eq!(fs::read_to_string(&mib_path).unwrap(), original);

    // When explicitly allowed, indented `    IMPORTS ...;` drops cleanly including leading spaces.
    let fixed = apply_fixes(
        &ctx.modules["FAIL-CLOSED-MIB"],
        &ctx,
        &src,
        std::slice::from_ref(&dir),
        true,
    )
    .unwrap();
    assert!(fixed.written);
    let after = fs::read_to_string(&mib_path).unwrap();
    assert!(!after.contains("IMPORTS"));
    assert!(!after.contains("    \n"));
    assert!(parse_mib(&after, CompileMode::Strict).is_ok());

    let _ = fs::remove_dir_all(&dir);
}
