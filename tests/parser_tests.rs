//! Comprehensive integration tests for the Phase 3 SMIv1/SMIv2 parser,
//! diagnostics, `MAX_DEPTH` guard, strict vs permissive modes, and `validate_mib`.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::needless_raw_string_hashes
)]

use trishul_smi::{CompileMode, MAX_DEPTH, MibLanguage, TrishulError, parse_mib, validate_mib};

#[test]
fn parses_full_smiv2_constructs() {
    let src = r#"
COMPREHENSIVE-SMIV2-MIB DEFINITIONS ::= BEGIN

EXPORTS
    compMIB, compEntry;

IMPORTS
    MODULE-IDENTITY, OBJECT-IDENTITY, OBJECT-TYPE, NOTIFICATION-TYPE,
    Integer32, Unsigned32, Counter32, Counter64, Gauge32, TimeTicks,
    IpAddress, Opaque, mib-2
        FROM SNMPv2-SMI
    TEXTUAL-CONVENTION, DisplayString, TruthValue
        FROM SNMPv2-TC
    OBJECT-GROUP, NOTIFICATION-GROUP, MODULE-COMPLIANCE, AGENT-CAPABILITIES
        FROM SNMPv2-CONF;

compMIB MODULE-IDENTITY
    LAST-UPDATED "202612110000Z"
    ORGANIZATION "Trishul Developers"
    CONTACT-INFO "dev@trishul-dev.com"
    DESCRIPTION  "Comprehensive SMIv2 test module"
    REVISION     "202612110000Z"
    DESCRIPTION  "Initial revision"
    ::= { mib-2 999 }

compObjects       OBJECT IDENTIFIER ::= { compMIB 1 }
compNotifications OBJECT IDENTIFIER ::= { compMIB 2 }
compConformance   OBJECT IDENTIFIER ::= { compMIB 3 }

compIdentity OBJECT-IDENTITY
    STATUS      current
    DESCRIPTION "Identity node"
    REFERENCE   "RFC 2578"
    ::= { compObjects 1 }

CompStatus ::= TEXTUAL-CONVENTION
    DISPLAY-HINT "d"
    STATUS       current
    DESCRIPTION  "Custom status TC"
    SYNTAX       INTEGER { up(1), down(2), testing(3) }

CompAlias ::= OCTET STRING (SIZE (0..64 | 128..255))

CompChoice ::= CHOICE {
    intVal Integer32,
    strVal DisplayString
}

compScalar OBJECT-TYPE
    SYNTAX      Unsigned32 (0..255 | 512..1024)
    UNITS       "packets"
    MAX-ACCESS  read-write
    STATUS      current
    DESCRIPTION "A scalar with units and range union"
    REFERENCE   "Internal spec"
    DEFVAL      { 42 }
    ::= { compObjects 2 }

compNegDefault OBJECT-TYPE
    SYNTAX      Integer32 (-100..100)
    MAX-ACCESS  read-only
    STATUS      current
    DESCRIPTION "Negative defval test"
    DEFVAL      { -1 }
    ::= { compObjects 3 }

compBitsObj OBJECT-TYPE
    SYNTAX      BITS { flagAlpha(0), flagBeta(1) }
    MAX-ACCESS  read-create
    STATUS      current
    DESCRIPTION "BITS with nested brace DEFVAL"
    DEFVAL      { { flagAlpha, flagBeta } }
    ::= { compObjects 4 }

compTable OBJECT-TYPE
    SYNTAX      SEQUENCE OF CompEntry
    MAX-ACCESS  not-accessible
    STATUS      current
    DESCRIPTION "Sample table"
    ::= { compObjects 5 }

compEntry OBJECT-TYPE
    SYNTAX      CompEntry
    MAX-ACCESS  not-accessible
    STATUS      current
    DESCRIPTION "Sample row"
    INDEX       { IMPLIED compIndex }
    ::= { compTable 1 }

CompEntry ::= SEQUENCE {
    compIndex   DisplayString,
    compCounter Counter64,
    compGauge   Gauge32,
    compTicks   TimeTicks,
    compAddr    IpAddress,
    compOpaque  Opaque,
    compTruth   TruthValue
}

compIndex OBJECT-TYPE
    SYNTAX      DisplayString (SIZE (1..32))
    MAX-ACCESS  not-accessible
    STATUS      current
    DESCRIPTION "Implied index column"
    ::= { compEntry 1 }

compAugEntry OBJECT-TYPE
    SYNTAX      CompAugEntry
    MAX-ACCESS  not-accessible
    STATUS      current
    DESCRIPTION "Augmented row"
    AUGMENTS    { compEntry }
    ::= { compObjects 6 }

CompAugEntry ::= SEQUENCE {
    compAugVal Counter32
}

compAugVal OBJECT-TYPE
    SYNTAX      Counter32
    MAX-ACCESS  read-only
    STATUS      current
    DESCRIPTION "Augmented column"
    ::= { compAugEntry 1 }

compEvent NOTIFICATION-TYPE
    OBJECTS     { compScalar, compIndex }
    STATUS      current
    DESCRIPTION "Sample notification"
    REFERENCE   "RFC 2578"
    ::= { compNotifications 1 }

compObjGroup OBJECT-GROUP
    OBJECTS     { compScalar, compNegDefault, compBitsObj, compAugVal }
    STATUS      current
    DESCRIPTION "Object group"
    ::= { compConformance 1 }

compNotifGroup NOTIFICATION-GROUP
    NOTIFICATIONS { compEvent }
    STATUS        current
    DESCRIPTION   "Notification group"
    ::= { compConformance 2 }

compCompliance MODULE-COMPLIANCE
    STATUS      current
    DESCRIPTION "Compliance statement"
    MODULE
        MANDATORY-GROUPS { compObjGroup, compNotifGroup }
        GROUP compObjGroup
            DESCRIPTION "Required group"
        OBJECT compScalar
            SYNTAX Unsigned32 (0..255)
            MIN-ACCESS read-only
            DESCRIPTION "Refined scalar"
    ::= { compConformance 3 }

compCapabilities AGENT-CAPABILITIES
    PRODUCT-RELEASE "Trishul 1.0"
    STATUS          current
    DESCRIPTION     "Agent capabilities"
    SUPPORTS        COMPREHENSIVE-SMIV2-MIB
        INCLUDES    { compObjGroup }
        VARIATION   compScalar
            SYNTAX  Unsigned32 (0..100)
            ACCESS  read-only
            DEFVAL  { 10 }
            DESCRIPTION "Read-only in v1.0"
    ::= { compConformance 4 }

END
"#;

    let module = parse_mib(src, CompileMode::Strict).expect("SMIv2 module should parse");
    assert_eq!(module.name, "COMPREHENSIVE-SMIV2-MIB");
    assert_eq!(module.language, MibLanguage::SmiV2);
    assert_eq!(module.compile_mode, CompileMode::Strict);
    assert_eq!(module.parser_warnings, Vec::<String>::new());

    assert_eq!(module.lastupdated.as_deref(), Some("202612110000Z"));
    assert_eq!(module.organization.as_deref(), Some("Trishul Developers"));
    assert_eq!(module.contactinfo.as_deref(), Some("dev@trishul-dev.com"));
    assert_eq!(module.revisions.len(), 1);
    assert_eq!(module.revisions[0].date, "202612110000Z");

    assert_eq!(module.imports.get("SNMPv2-TC").map(Vec::len), Some(3));
    assert_eq!(module.imports.get("SNMPv2-CONF").map(Vec::len), Some(4));

    let tc = module.types.get("CompStatus").expect("CompStatus TC");
    assert!(tc.is_textual_convention);
    assert_eq!(tc.display_hint.as_deref(), Some("d"));
    assert_eq!(tc.enums.get("up"), Some(&1));
    assert_eq!(tc.enums.get("testing"), Some(&3));

    let alias = module.types.get("CompAlias").expect("CompAlias");
    assert!(!alias.is_textual_convention);
    assert_eq!(alias.base_type.as_deref(), Some("OCTET STRING"));
    assert_eq!(alias.constraints.len(), 1);
    assert_eq!(alias.constraints[0].kind, "size");

    let choice = module.types.get("CompChoice").expect("CompChoice");
    assert_eq!(choice.base_type.as_deref(), Some("CHOICE"));

    let scalar = module.objects.get("compScalar").expect("compScalar");
    assert_eq!(scalar.units.as_deref(), Some("packets"));
    assert_eq!(scalar.defval.as_deref(), Some("42"));
    assert_eq!(scalar.constraints[0].kind, "range");

    let neg = module
        .objects
        .get("compNegDefault")
        .expect("compNegDefault");
    assert_eq!(neg.defval.as_deref(), Some("-1"));

    let bits = module.objects.get("compBitsObj").expect("compBitsObj");
    assert_eq!(bits.enums.get("flagAlpha"), Some(&0));
    assert_eq!(bits.enums.get("flagBeta"), Some(&1));
    assert_eq!(bits.defval.as_deref(), Some("{ flagAlpha , flagBeta }"));

    let entry = module.objects.get("compEntry").expect("compEntry");
    assert_eq!(entry.index.len(), 1);
    assert!(entry.index[0].implied);
    assert_eq!(entry.index[0].object, "compIndex");

    let aug = module.objects.get("compAugEntry").expect("compAugEntry");
    assert_eq!(aug.augments.as_deref(), Some("compEntry"));

    let notif = module.notifications.get("compEvent").expect("compEvent");
    assert_eq!(notif.object_type, "NOTIFICATION-TYPE");
    assert_eq!(notif.nodetype.as_deref(), Some("notification"));
    assert_eq!(notif.members, vec!["compScalar", "compIndex"]);

    assert!(module.objects.contains_key("compObjGroup"));
    assert!(module.objects.contains_key("compNotifGroup"));
    assert!(module.objects.contains_key("compCompliance"));
    assert!(module.objects.contains_key("compCapabilities"));

    // Referenced symbols harvesting
    assert!(module.referenced_symbols.contains("DisplayString"));
    assert!(module.referenced_symbols.contains("TruthValue"));
    assert!(module.referenced_symbols.contains("CompEntry"));
    assert!(module.referenced_symbols.contains("compEntry"));
    assert!(module.referenced_symbols.contains("compIndex"));
    assert!(module.referenced_symbols.contains("compScalar"));
    assert!(module.referenced_symbols.contains("mib-2"));
}

#[test]
fn parses_smiv1_constructs_and_named_oid_arcs() {
    let src = r#"
LEGACY-SMIV1-MIB DEFINITIONS ::= BEGIN

IMPORTS
    enterprises, Counter, Gauge, NetworkAddress
        FROM RFC1155-SMI
    OBJECT-TYPE
        FROM RFC-1212
    TRAP-TYPE
        FROM RFC-1215;

orgRoot OBJECT IDENTIFIER ::= { iso org(3) dod(6) 1 }
vendorRoot OBJECT IDENTIFIER ::= { enterprises 4242 }

legacyCounter OBJECT-TYPE
    SYNTAX  Counter
    ACCESS  read-only
    STATUS  mandatory
    DESCRIPTION "SMIv1 counter"
    ::= { vendorRoot 1 }

legacyTrap TRAP-TYPE
    ENTERPRISE  vendorRoot
    VARIABLES   { legacyCounter }
    DESCRIPTION "SMIv1 enterprise trap"
    REFERENCE   "RFC 1215"
    ::= 6

END
"#;

    let module = parse_mib(src, CompileMode::Strict).expect("SMIv1 module should parse");
    assert_eq!(module.name, "LEGACY-SMIV1-MIB");
    assert_eq!(module.language, MibLanguage::SmiV1);

    let org_root = module.objects.get("orgRoot").expect("orgRoot");
    assert_eq!(org_root.oid_parent.as_deref(), Some("iso"));
    assert_eq!(org_root.oid_subids, vec![3, 6, 1]);

    let trap = module.notifications.get("legacyTrap").expect("legacyTrap");
    assert_eq!(trap.object_type, "TRAP-TYPE");
    assert_eq!(trap.nodetype.as_deref(), Some("notification"));
    assert_eq!(trap.enterprise.as_deref(), Some("vendorRoot"));
    assert_eq!(trap.trap_number, Some(6));
    assert_eq!(trap.members, vec!["legacyCounter"]);

    assert!(module.referenced_symbols.contains("vendorRoot"));
    assert!(module.referenced_symbols.contains("legacyCounter"));
    assert!(module.referenced_symbols.contains("Counter"));
}

#[test]
fn strips_macro_definitions_and_harvests_macro_symbols() {
    let src = r#"
WITH-MACRO-MIB DEFINITIONS ::= BEGIN

CUSTOM-MACRO MACRO ::=
BEGIN
    TYPE NOTATION ::= "SYNTAX" type
    VALUE NOTATION ::= value(VALUE OBJECT IDENTIFIER)
END

rootObj OBJECT IDENTIFIER ::= { iso 3 }

END
"#;

    let module = parse_mib(src, CompileMode::Strict).expect("module with MACRO should parse");
    assert!(module.macro_body_symbols.contains("CUSTOM-MACRO"));
    assert!(module.objects.contains_key("rootObj"));
}

#[test]
fn max_depth_prevents_stack_overflow_on_deep_parens_and_braces() {
    let open_parens = "(".repeat(MAX_DEPTH + 10);
    let close_parens = ")".repeat(MAX_DEPTH + 10);
    let deep_parens_mib = format!(
        "DEEP-MIB DEFINITIONS ::= BEGIN\n\
         deepObj OBJECT-TYPE\n\
         SYNTAX INTEGER {open_parens}0..10{close_parens}\n\
         MAX-ACCESS read-only\n\
         STATUS current\n\
         ::= {{ iso 1 }}\n\
         END\n"
    );

    let err = parse_mib(&deep_parens_mib, CompileMode::Strict).unwrap_err();
    match err {
        TrishulError::Parse { hint, .. } => {
            assert!(
                hint.as_deref()
                    .is_some_and(|h| h.contains(&MAX_DEPTH.to_string())),
                "unexpected hint: {hint:?}"
            );
        }
        other => unreachable!("expected Parse error, got {other:?}"),
    }

    let open_braces = "{ ".repeat(MAX_DEPTH + 10);
    let close_braces = " }".repeat(MAX_DEPTH + 10);
    let deep_braces_mib = format!(
        "DEEP-BRACES-MIB DEFINITIONS ::= BEGIN\n\
         deepObj OBJECT-TYPE\n\
         SYNTAX Integer32\n\
         MAX-ACCESS read-only\n\
         STATUS current\n\
         DEFVAL {{ {open_braces} 1 {close_braces} }}\n\
         ::= {{ iso 1 }}\n\
         END\n"
    );

    let err2 = parse_mib(&deep_braces_mib, CompileMode::Strict).unwrap_err();
    assert!(matches!(err2, TrishulError::Parse { .. }));
}

#[test]
fn strict_rejects_and_permissive_rescues_vendor_quirks() {
    let quirks = [
        (
            "uppercase enum label",
            r#"
QUIRK-MIB DEFINITIONS ::= BEGIN
qObj OBJECT-TYPE
    SYNTAX INTEGER { Up(1), down(2) }
    MAX-ACCESS read-only
    STATUS current
    ::= { iso 1 }
END
"#,
        ),
        (
            "uppercase descriptor",
            r#"
QUIRK-MIB DEFINITIONS ::= BEGIN
UpperObj OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS read-only
    STATUS current
    ::= { iso 1 }
END
"#,
        ),
        (
            "trailing comma in SEQUENCE",
            r#"
QUIRK-MIB DEFINITIONS ::= BEGIN
QuirkEntry ::= SEQUENCE {
    qIndex Integer32,
}
END
"#,
        ),
        (
            "whitespace-only hex literal",
            r#"
QUIRK-MIB DEFINITIONS ::= BEGIN
qObj OBJECT-TYPE
    SYNTAX OCTET STRING
    MAX-ACCESS read-only
    STATUS current
    DEFVAL { ' 'H }
    ::= { iso 1 }
END
"#,
        ),
        (
            "trailing single hyphen in identifier",
            r#"
QUIRK-MIB DEFINITIONS ::= BEGIN
badIdent- OBJECT IDENTIFIER ::= { iso 1 }
END
"#,
        ),
    ];

    for (label, src) in quirks {
        let strict_err = parse_mib(src, CompileMode::Strict)
            .expect_err(&format!("strict should reject {label}"));
        match strict_err {
            TrishulError::Parse { hint, excerpt, .. } => {
                assert!(
                    hint.as_deref().is_some_and(|h| h.contains("--permissive")),
                    "{label}: expected --permissive hint, got {hint:?}"
                );
                assert!(!excerpt.is_empty(), "{label}: expected non-empty excerpt");
            }
            other => unreachable!("{label}: expected Parse error, got {other:?}"),
        }

        let permissive_mod =
            parse_mib(src, CompileMode::Permissive).expect("permissive should rescue");
        assert_eq!(permissive_mod.compile_mode, CompileMode::Permissive);
        assert!(
            !permissive_mod.parser_warnings.is_empty(),
            "{label}: expected parser_warnings in permissive mode"
        );
    }
}

#[test]
fn validate_mib_reports_valid_and_invalid_results() {
    let valid_src = r#"
VAL-MIB DEFINITIONS ::= BEGIN
valRoot OBJECT IDENTIFIER ::= { iso 99 }
END
"#;
    let res = validate_mib(valid_src, false);
    assert!(res.valid);
    assert_eq!(res.module_name.as_deref(), Some("VAL-MIB"));
    assert_eq!(res.dialect, Some(MibLanguage::SmiV2));
    assert!(res.error.is_none());

    let quirk_src = r#"
VAL-MIB DEFINITIONS ::= BEGIN
valObj OBJECT-TYPE
    SYNTAX INTEGER { Active(1) }
    MAX-ACCESS read-only
    STATUS current
    ::= { iso 1 }
END
"#;
    let strict_res = validate_mib(quirk_src, false);
    assert!(!strict_res.valid);
    assert!(strict_res.error.is_some());
    assert!(
        strict_res
            .hint
            .as_deref()
            .is_some_and(|h| h.contains("--permissive"))
    );

    let perm_res = validate_mib(quirk_src, true);
    assert!(perm_res.valid);
    assert_ne!(perm_res.warnings, Vec::<String>::new());
}

#[test]
fn rich_parse_error_excerpts_and_hints_on_missing_assign_and_end() {
    let missing_assign = "BAD-MIB DEFINITIONS\nBEGIN\nEND\n";
    let err = parse_mib(missing_assign, CompileMode::Strict).unwrap_err();
    match err {
        TrishulError::Parse {
            module,
            line,
            column,
            token,
            expected,
            hint,
            excerpt,
        } => {
            assert_eq!(module.as_deref(), Some("BAD-MIB"));
            assert_eq!(line, 2);
            assert_eq!(column, 1);
            assert_eq!(token, "BEGIN");
            assert_eq!(expected, vec!["::=".to_owned()]);
            assert!(hint.as_deref().is_some_and(|h| h.contains("::=")));
            assert!(excerpt.contains("   1 | BAD-MIB DEFINITIONS"));
            assert!(excerpt.contains("   2 | BEGIN"));
        }
        other => unreachable!("expected Parse error, got {other:?}"),
    }

    let missing_end = "TRUNC-MIB DEFINITIONS ::= BEGIN\n  a OBJECT IDENTIFIER ::= { iso 1 }";
    let err2 = parse_mib(missing_end, CompileMode::Strict).unwrap_err();
    match err2 {
        TrishulError::Parse {
            module,
            token,
            expected,
            hint,
            excerpt,
            ..
        } => {
            assert_eq!(module.as_deref(), Some("TRUNC-MIB"));
            assert_eq!(token, "<EOF>");
            assert_eq!(expected, vec!["END".to_owned()]);
            assert!(hint.as_deref().is_some_and(|h| h.contains("END")));
            assert!(excerpt.contains("OBJECT IDENTIFIER"));
        }
        other => unreachable!("expected Parse error, got {other:?}"),
    }
}

#[test]
fn records_duplicate_enum_and_bits_labels_with_provenance() {
    let src = r#"
DUP-ENUM-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE FROM SNMPv2-SMI
    TEXTUAL-CONVENTION FROM SNMPv2-TC;

MyFlags ::= TEXTUAL-CONVENTION
    STATUS current
    DESCRIPTION "Flags with duplicate bit label."
    SYNTAX BITS { flagA(0), flagB(1), flagA(2) }

dupObj OBJECT-TYPE
    SYNTAX INTEGER { up(1), down(2), up(3) }
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Object with duplicate enum label."
    ::= { iso 1 }
END
"#;
    let module = parse_mib(src, CompileMode::Strict).unwrap();
    assert_eq!(module.duplicate_enum_labels.len(), 2);

    let first = &module.duplicate_enum_labels[0];
    assert_eq!(first.owner, "MyFlags");
    assert_eq!(first.label, "flagA");
    assert_eq!(first.first_value, 0);
    assert_eq!(first.duplicate_value, 2);
    assert!(first.span.is_some());

    let second = &module.duplicate_enum_labels[1];
    assert_eq!(second.owner, "dupObj");
    assert_eq!(second.label, "up");
    assert_eq!(second.first_value, 1);
    assert_eq!(second.duplicate_value, 3);
    assert!(second.span.is_some());

    // BTreeMap retains the last inserted value without changing its type.
    assert_eq!(module.objects["dupObj"].enums.get("up"), Some(&3));
    assert_eq!(module.objects["dupObj"].enums.get("down"), Some(&2));

    // Clean MIB records no duplicates and round-trips cleanly through JSON.
    let clean_src = "CLEAN-MIB DEFINITIONS ::= BEGIN\na OBJECT IDENTIFIER ::= { iso 1 }\nEND\n";
    let clean = parse_mib(clean_src, CompileMode::Strict).unwrap();
    assert_eq!(clean.duplicate_enum_labels, Vec::new());
    let json = serde_json::to_string(&clean).unwrap();
    let decoded: trishul_smi::MibModule = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, clean);
}

#[test]
fn parses_smiv1_multi_token_index_types() {
    let src = r#"
SMIV1-IDX-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE FROM RFC-1212;

myEntry OBJECT-TYPE
    SYNTAX INTEGER
    ACCESS not-accessible
    STATUS mandatory
    DESCRIPTION "SMIv1 row with built-in IndexTypes."
    INDEX { OCTET STRING, OBJECT IDENTIFIER, INTEGER (1..10), IMPLIED ifIndex }
    ::= { iso 1 }
END
"#;
    let module = parse_mib(src, CompileMode::Strict).unwrap();
    let entry = &module.objects["myEntry"];
    assert_eq!(entry.index.len(), 4);
    assert_eq!(entry.index[0].object, "OCTET STRING");
    assert!(!entry.index[0].implied);
    assert_eq!(entry.index[1].object, "OBJECT IDENTIFIER");
    assert!(!entry.index[1].implied);
    assert_eq!(entry.index[2].object, "INTEGER");
    assert!(!entry.index[2].implied);
    assert_eq!(entry.index[3].object, "ifIndex");
    assert!(entry.index[3].implied);

    // Primitive keywords must not pollute referenced_symbols, while object names must be recorded.
    assert!(module.referenced_symbols.contains("ifIndex"));
    for primitive in [
        "OCTET",
        "STRING",
        "OCTET STRING",
        "OBJECT",
        "IDENTIFIER",
        "OBJECT IDENTIFIER",
        "INTEGER",
    ] {
        assert!(
            !module.referenced_symbols.contains(primitive),
            "primitive keyword {primitive:?} should not be in referenced_symbols"
        );
    }
}

#[test]
fn rejects_truncated_textual_convention_before_syntax() {
    let src = r#"
TRUNC-TC-MIB DEFINITIONS ::= BEGIN
MyTruncTC ::= TEXTUAL-CONVENTION
    STATUS current
    DESCRIPTION "Missing SYNTAX before EOF"
"#;
    let err = parse_mib(src, CompileMode::Strict).unwrap_err();
    match err {
        TrishulError::Parse {
            token, expected, ..
        } => {
            assert_eq!(token, "<EOF>");
            assert_eq!(expected, vec!["SYNTAX".to_owned()]);
        }
        other => unreachable!("expected Parse error, got {other:?}"),
    }
}
