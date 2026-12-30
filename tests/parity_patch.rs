//! Regression cases for the patch release; native Rust AST, parser modes, and private cache.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use trishul_smi::{CompileMode, parse_mib};
const MODES: [CompileMode; 2] = [CompileMode::Strict, CompileMode::Permissive];

fn object_source(declarations: &str, syntax: &str, literal: &str) -> String {
    format!(
        "PARITY-MIB DEFINITIONS ::= BEGIN\nIMPORTS DisplayString FROM SNMPv2-TC;\n{declarations}\nx OBJECT-TYPE SYNTAX {syntax} MAX-ACCESS read-only STATUS current DESCRIPTION \"x\" DEFVAL {{ {literal} }} ::= {{ iso 3 }}\nEND"
    )
}

#[test]
fn octet_defaults_allow_true_zero_digits_without_warnings() {
    for (decl, syntax) in [
        ("", "OCTET STRING"),
        ("", "OCTET STRING (SIZE (0..32))"),
        ("", "DisplayString (SIZE (0..255))"),
        ("AnyBytes ::= OCTET STRING (SIZE (0 | 4 | 16))", "AnyBytes"),
        (
            "AnyBytes ::= OCTET STRING (SIZE (0 | 4 | 16))\nAliasBytes ::= AnyBytes",
            "AliasBytes",
        ),
    ] {
        for literal in ["''H", "''h", "''B", "''b", "'00'H", "'00000000'B"] {
            for mode in MODES {
                let result = parse_mib(&object_source(decl, syntax, literal), mode);
                assert!(result.is_ok(), "{syntax} {literal} {mode:?}: {result:?}");
                let m = result.unwrap();
                assert_eq!(m.objects["x"].defval.as_deref(), Some(literal));
                assert!(
                    m.parser_warnings.is_empty(),
                    "{syntax} {literal}: {:?}",
                    m.parser_warnings
                );
            }
        }
    }
}

#[test]
fn invalid_or_ambiguous_empty_defaults_are_not_widened() {
    for (decl, syntax, literal) in [
        ("", "OCTET STRING", "'  'H"),
        ("", "OCTET STRING (SIZE (1..32))", "''b"),
        ("Fixed ::= OCTET STRING (SIZE (4 | 16))", "Fixed", "''B"),
        ("", "INTEGER", "''H"),
        ("", "BITS { enabled(1) }", "''H"),
        ("", "UnknownType", "''H"),
        ("One ::= Two\nTwo ::= One", "One", "''H"),
        ("", "OCTET STRING", "{ ''H }"),
        ("", "OCTET STRING", "'xx'H"),
        ("", "OCTET STRING", "'2'B"),
    ] {
        assert!(
            parse_mib(&object_source(decl, syntax, literal), CompileMode::Strict).is_err(),
            "{syntax} {literal}"
        );
    }
    for text in ["n INTEGER ::= ''H", "Bad ::= INTEGER (''B..10)"] {
        assert!(
            parse_mib(
                &format!("P-MIB DEFINITIONS ::= BEGIN\n{text}\nEND"),
                CompileMode::Strict
            )
            .is_err()
        );
    }
}

#[test]
fn scoped_notification_descriptor_and_member_rules() {
    for (declaration, members) in [
        ("n NOTIFICATION-TYPE", "OBJECTS"),
        ("n NOTIFICATION-GROUP", "NOTIFICATIONS"),
    ] {
        for member in ["DeviceX", "FROMAlarm"] {
            let text = format!(
                "P-MIB DEFINITIONS ::= BEGIN\n{declaration} {members} {{ x, {member}, x }} STATUS current DESCRIPTION \"x\" ::= {{ iso 3 }}\nEND"
            );
            assert!(parse_mib(&text, CompileMode::Strict).is_err(), "{text}");
            let m = parse_mib(&text, CompileMode::Permissive).unwrap();
            let o = m
                .notifications
                .get("n")
                .or_else(|| m.objects.get("n"))
                .unwrap();
            assert_eq!(o.members, vec!["x", member, "x"]);
            assert_eq!(m.parser_warnings.len(), 1);
        }
        for word in ["FROM", "Counter32", "STATUS", "OBJECT", "MACRO", "BOOLEAN"] {
            let text = format!(
                "P-MIB DEFINITIONS ::= BEGIN\n{declaration} {members} {{ {word} }} STATUS current DESCRIPTION \"x\" ::= {{ iso 3 }}\nEND"
            );
            for mode in MODES {
                assert!(parse_mib(&text, mode).is_err(), "{word} {mode:?}");
            }
        }
    }
    for word in ["FROM", "Counter32", "STATUS", "OBJECT", "MACRO", "BOOLEAN"] {
        let text = format!(
            "P-MIB DEFINITIONS ::= BEGIN\n{word} NOTIFICATION-TYPE STATUS current DESCRIPTION \"x\" ::= {{ iso 3 }}\nEND"
        );
        for mode in MODES {
            assert!(parse_mib(&text, mode).is_err(), "{word} {mode:?}");
        }
    }
}

#[test]
fn local_forward_types_and_diagnostics_keep_source_order() {
    let source = |syntax: &str, decl: &str| {
        format!(
            "P-MIB DEFINITIONS ::= BEGIN\nx OBJECT-TYPE SYNTAX {syntax} MAX-ACCESS read-only STATUS current DEFVAL {{ ''H }} ::= {{ iso 3 }}\nUpper NOTIFICATION-TYPE STATUS current DESCRIPTION \"warning\" ::= {{ iso 7 }}\n{decl}\nEND"
        )
    };
    for (syntax, decl) in [
        ("INTEGER", ""),
        ("Later", "Later ::= INTEGER"),
        ("Unknown", ""),
    ] {
        let result = parse_mib(&source(syntax, decl), CompileMode::Permissive).unwrap();
        assert_eq!(result.parser_warnings.len(), 2);
        assert!(
            result.parser_warnings[0].starts_with("line 2:"),
            "{:?}",
            result.parser_warnings
        );
        assert!(result.parser_warnings[1].starts_with("line 3:"));
    }
    assert!(
        parse_mib(&source("INTEGER", ""), CompileMode::Strict)
            .unwrap_err()
            .to_string()
            .contains("line 2")
    );
    let result = parse_mib(
        &source("Later", "Later ::= OCTET STRING (SIZE (0|3))"),
        CompileMode::Permissive,
    )
    .unwrap();
    assert_eq!(result.parser_warnings.len(), 1);
    assert!(result.parser_warnings[0].starts_with("line 3:"));
}

#[test]
fn missing_ambiguous_or_shadowed_standard_import_is_not_assumed() {
    let original = object_source("", "DisplayString", "''H");
    for bad in [
        original.replace(
            "DisplayString FROM SNMPv2-TC",
            "DisplayString FROM OTHER-MIB",
        ),
        original.replace(
            "DisplayString FROM SNMPv2-TC",
            "DisplayString FROM SNMPv2-TC DisplayString FROM OTHER-MIB",
        ),
        original.replace(";\n", ";\nDisplayString ::= INTEGER\n"),
        original.replace("IMPORTS DisplayString FROM SNMPv2-TC;", ""),
    ] {
        assert!(parse_mib(&bad, CompileMode::Strict).is_err(), "{bad}");
        let result = parse_mib(&bad, CompileMode::Permissive).unwrap();
        assert!(
            result
                .parser_warnings
                .iter()
                .any(|w| w.contains("empty hex/binary literal"))
        );
    }
}

#[test]
fn ambiguous_syntax_does_not_grant_empty_octets() {
    let start = object_source("", "OCTET STRING", "''H");
    // This patch doesn't introduce general duplicate-clause validation.
    let ordinary = start
        .replace("''H", "'00'H")
        .replace("DEFVAL", "SYNTAX OCTET STRING DEFVAL");
    assert!(parse_mib(&ordinary, CompileMode::Strict).is_ok());
    let mut cases = vec![
        start.replace("SYNTAX OCTET STRING", "SYNTAX INTEGER SYNTAX OCTET STRING"),
        start.replace("DEFVAL { ''H }", "DEFVAL { ''H } SYNTAX INTEGER"),
        start.replace(
            "DEFVAL { ''H }",
            "DEFVAL { ''H } SYNTAX OCTET STRING (SIZE (1..8))",
        ),
        object_source("", "OCTET STRING { vendor(1) }", "''H"),
        object_source("Bytes ::= OCTET STRING { vendor(1) }", "Bytes", "''H"),
        object_source(
            "INTEGER ::= OCTET STRING\nAlias ::= INTEGER",
            "Alias",
            "''H",
        ),
    ];
    cases.push(
        object_source("Bytes ::= OCTET STRING", "Bytes", "''H")
            .replace("DEFVAL { ''H }", "DEFVAL { ''H } SYNTAX INTEGER"),
    );
    // ASN.1 reserved names and SMI application-wide primitives are not
    // user-defined octet aliases, even if the general parser retained a
    // malformed local assignment with the same spelling.
    for primitive in [
        "BOOLEAN",
        "Counter32",
        "Gauge32",
        "Integer32",
        "IpAddress",
        "Opaque",
        "TimeTicks",
        "Unsigned32",
    ] {
        cases.push(object_source(
            &format!("{primitive} ::= OCTET STRING\nAlias ::= {primitive}"),
            "Alias",
            "''H",
        ));
    }
    // The ordinary parser accepts a generic token inside a prior DEFVAL
    // and inside ASN.1 tag brackets. Neither is the declaration assignment.
    cases.push(start.replace(
        "DEFVAL { ''H }",
        "DEFVAL { ::= } DEFVAL { ''H } SYNTAX INTEGER",
    ));
    cases.push(
        start
            .replace(
                "SYNTAX OCTET STRING",
                "SYNTAX [APPLICATION ::= 1] OCTET STRING",
            )
            .replace("DEFVAL { ''H }", "DEFVAL { ''H } SYNTAX INTEGER"),
    );
    cases.push(start.replace("DEFVAL { ''H }", "DEFVAL { '00'H } DEFVAL { ''H }"));
    cases.push(start.replace("DEFVAL { ''H }", "DEFVAL { ''H } DEFVAL { '00'H }"));
    assert!(
        parse_mib(
            &start.replace("DEFVAL { ''H }", "DEFVAL { '00'H } DEFVAL { '01'H }"),
            CompileMode::Strict
        )
        .is_ok()
    );
    for text in cases {
        assert!(parse_mib(&text, CompileMode::Strict).is_err(), "{text}");
        assert!(
            parse_mib(&text, CompileMode::Permissive)
                .unwrap()
                .parser_warnings
                .iter()
                .any(|w| w.contains("empty hex/binary literal"))
        );
    }
}

#[test]
fn present_notification_lists_require_at_least_one_reference() {
    for (kind, clause) in [
        ("NOTIFICATION-TYPE", "OBJECTS"),
        ("NOTIFICATION-GROUP", "NOTIFICATIONS"),
    ] {
        for mode in MODES {
            let src = format!(
                "P-MIB DEFINITIONS ::= BEGIN\nn {kind} {clause} {{}} STATUS current DESCRIPTION \"x\" ::= {{ iso 3 }}\nEND"
            );
            assert!(parse_mib(&src, mode).is_err());
        }
    }
    for mode in MODES {
        for src in [
            "n NOTIFICATION-TYPE STATUS current DESCRIPTION \"x\" ::= { iso 3 }",
            "g OBJECT-GROUP OBJECTS {} STATUS current DESCRIPTION \"x\" ::= { iso 3 }",
        ] {
            assert!(parse_mib(&format!("P-MIB DEFINITIONS ::= BEGIN\n{src}\nEND"), mode).is_ok());
        }
    }
}
