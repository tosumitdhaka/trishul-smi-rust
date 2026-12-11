//! Integration tests for the Phase 2 lexer, `MACRO..END` preprocessor, and structural sniffer.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::borrow::Cow;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use trishul_smi::parser::lexer::{Keyword, Lexer, TokenKind};
use trishul_smi::parser::preprocessor::strip_macros;
use trishul_smi::parser::sniffer::detect_dialect;
use trishul_smi::{MibLanguage, TrishulError, is_mib_file, is_mib_source};

#[test]
fn comments_dual_terminator_eol_triple_dash_and_eof() {
    let src = b"-- inline -- A\n\
                -- to eol\r\n\
                ---- B\n\
                --- triple dash to eol\n\
                --- triple dash -- C\n\
                D -- trailing at eof without newline";
    let mut lexer = Lexer::new(src);
    let tokens = lexer.tokenize().unwrap();
    let idents: Vec<String> = tokens
        .iter()
        .map(|t| t.as_str_lossy().into_owned())
        .collect();
    assert_eq!(idents, vec!["A", "B", "C", "D"]);

    // Trailing `--` at EOF with no newline
    let mut eof_dash = Lexer::new(b"X --");
    let eof_tokens = eof_dash.tokenize().unwrap();
    assert_eq!(eof_tokens.len(), 1);
    assert_eq!(eof_tokens[0].raw, b"X");
}

#[test]
fn multiline_description_with_dashes_and_escaped_quotes() {
    let src = br#"
        sysDescr OBJECT-TYPE
            DESCRIPTION
                "First line -- not a comment
                Second line with \"escaped quote\" and \\ trailing backslash
                Third line"
            ::= { system 1 }
    "#;
    let mut lexer = Lexer::new(src);
    let tokens = lexer.tokenize().unwrap();
    let desc_idx = tokens
        .iter()
        .position(|t| t.kind == TokenKind::Keyword(Keyword::Description))
        .unwrap();
    let str_tok = &tokens[desc_idx + 1];
    assert_eq!(str_tok.kind, TokenKind::StringLiteral);
    let inner = std::str::from_utf8(str_tok.string_contents().unwrap()).unwrap();
    assert!(inner.contains("-- not a comment"));
    assert!(inner.contains("\\\"escaped quote\\\""));
    assert_eq!(tokens[desc_idx + 2].kind, TokenKind::Assign);
}

#[test]
fn unterminated_string_returns_parse_error() {
    let src = b"DESCRIPTION \"never closed\nnext line";
    let mut lexer = Lexer::new(src);
    let err = lexer.tokenize().unwrap_err();
    assert!(matches!(
        err,
        TrishulError::Parse {
            line: 1,
            column: 13,
            ..
        }
    ));
}

#[test]
fn punctuation_integers_negative_integers_and_radix_literals() {
    let src = b"SYNTAX INTEGER (-2147483648..2147483647) { a(0), b(-1) } ; | [1] '0A1B'H 'ff'h '0101'B '10'b ''H ''B";
    let mut lexer = Lexer::new(src);
    let tokens = lexer.tokenize().unwrap();

    let kinds: Vec<TokenKind> = tokens.iter().map(|t| t.kind).collect();
    assert_eq!(
        kinds,
        vec![
            TokenKind::Keyword(Keyword::Syntax),
            TokenKind::Keyword(Keyword::Integer),
            TokenKind::LParen,
            TokenKind::Number,
            TokenKind::DotDot,
            TokenKind::Number,
            TokenKind::RParen,
            TokenKind::LBrace,
            TokenKind::Ident,
            TokenKind::LParen,
            TokenKind::Number,
            TokenKind::RParen,
            TokenKind::Comma,
            TokenKind::Ident,
            TokenKind::LParen,
            TokenKind::Number,
            TokenKind::RParen,
            TokenKind::RBrace,
            TokenKind::Semicolon,
            TokenKind::Pipe,
            TokenKind::LBracket,
            TokenKind::Number,
            TokenKind::RBracket,
            TokenKind::HexString,
            TokenKind::HexString,
            TokenKind::BinString,
            TokenKind::BinString,
            TokenKind::HexString,
            TokenKind::BinString,
        ]
    );

    assert_eq!(tokens[3].parse_i64(), Some(-2_147_483_648));
    assert_eq!(tokens[5].parse_i64(), Some(2_147_483_647));
    assert_eq!(tokens[15].parse_i64(), Some(-1));
    assert_eq!(tokens[23].radix_digits(), Some(b"0A1B".as_slice()));
    assert_eq!(tokens[25].radix_digits(), Some(b"0101".as_slice()));
    assert_eq!(tokens[27].radix_digits(), Some(b"".as_slice()));
    assert_eq!(tokens[28].radix_digits(), Some(b"".as_slice()));
}

#[test]
fn macro_stripping_preserves_line_numbers_and_byte_offsets() {
    let src = "\
SNMPv2-SMI DEFINITIONS ::= BEGIN

MODULE-IDENTITY MACRO ::= BEGIN
    TYPE NOTATION ::=
        \"LAST-UPDATED\" value(Update ExtUTCTime)
        \"END\" -- END inside string and comment
    VALUE NOTATION ::= value(VALUE OBJECT IDENTIFIER)
    Index ::= \"inner\"
END

internet OBJECT IDENTIFIER ::= { iso 3 6 1 }
END
";
    let res = strip_macros(src);
    assert!(matches!(res.cleaned, Cow::Owned(_)));
    assert_eq!(res.cleaned.len(), src.len());
    assert_eq!(res.cleaned.matches('\n').count(), src.matches('\n').count());
    assert!(res.macro_body_symbols.contains("MODULE-IDENTITY"));
    assert!(res.macro_body_symbols.contains("Index"));

    let mut orig_lex = Lexer::from_source(src);
    let orig_tokens = orig_lex.tokenize().unwrap();
    let orig_internet = orig_tokens.iter().find(|t| t.raw == b"internet").unwrap();

    let mut clean_lex = Lexer::from_source(&res.cleaned);
    let clean_tokens = clean_lex.tokenize().unwrap();
    let clean_internet = clean_tokens.iter().find(|t| t.raw == b"internet").unwrap();

    assert_eq!(orig_internet.line, clean_internet.line);
    assert_eq!(orig_internet.column, clean_internet.column);
    assert_eq!(orig_internet.span, clean_internet.span);
}

#[test]
fn latin1_and_invalid_utf8_in_comments_and_descriptions() {
    // 0xE9 = 'é' in ISO-8859-1 (invalid standalone UTF-8)
    let mut src = Vec::new();
    src.extend_from_slice(b"TEST-MIB DEFINITIONS ::= BEGIN\n");
    src.extend_from_slice(b"-- comment with caf\xE9 and \xFF\n");
    src.extend_from_slice(b"foo OBJECT-TYPE DESCRIPTION \"r\xE9sum\xE9\" ::= { 1 }\n");
    src.extend_from_slice(b"END\n");

    let mut lexer = Lexer::new(&src);
    let tokens = lexer.tokenize().unwrap();
    let desc_str = tokens
        .iter()
        .find(|t| t.kind == TokenKind::StringLiteral)
        .unwrap();
    assert_eq!(desc_str.as_str_lossy(), "\"résumé\"");
}

#[test]
fn sniffer_is_mib_source_and_is_mib_file() {
    assert!(is_mib_source(
        "-- RFC 1213\n-- another comment --\nRFC1213-MIB DEFINITIONS ::= BEGIN\nEND\n"
    ));
    assert!(is_mib_source(
        "ASN1-MOD { iso org(3) } DEFINITIONS ::= BEGIN\nEND\n"
    ));

    assert!(!is_mib_source(""));
    assert!(!is_mib_source("{\"name\": \"IF-MIB\"}"));
    assert!(!is_mib_source("<!DOCTYPE html><html></html>"));
    assert!(!is_mib_source(
        "import sys\nprint('DEFINITIONS ::= BEGIN')\n"
    ));
    assert!(!is_mib_source("-- DEFINITIONS ::= BEGIN\nnot a mib\n"));

    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("trishul_sniffer_test_{unique}"));
    std::fs::create_dir_all(&dir).unwrap();

    let valid_path = dir.join("VALID-MIB.mib");
    let mut f1 = std::fs::File::create(&valid_path).unwrap();
    f1.write_all(b"-- Latin-1 \xE9\nVALID-MIB DEFINITIONS ::= BEGIN\nEND\n")
        .unwrap();
    assert!(is_mib_file(&valid_path).unwrap());

    let bin_path = dir.join("binary.bin");
    let mut f2 = std::fs::File::create(&bin_path).unwrap();
    f2.write_all(b"\x7FELF\x00\x01\x02DEFINITIONS ::= BEGIN")
        .unwrap();
    assert!(!is_mib_file(&bin_path).unwrap());

    let missing = Path::new("/nonexistent_trishul_path_xyz/MISSING.mib");
    assert!(matches!(
        is_mib_file(missing),
        Err(TrishulError::Writer { .. })
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sniffer_detect_dialect_smiv1_and_smiv2() {
    let smiv1 = "\
OLD-MIB DEFINITIONS ::= BEGIN
IMPORTS
    enterprises, Counter
        FROM RFC1155-SMI;
myTrap TRAP-TYPE
    ENTERPRISE enterprises
    ::= 1
END
";
    assert_eq!(detect_dialect(smiv1), MibLanguage::SmiV1);

    let smiv2 = "\
NEW-MIB DEFINITIONS ::= BEGIN
IMPORTS
    MODULE-IDENTITY, OBJECT-TYPE, Counter32
        FROM SNMPv2-SMI;
newMod MODULE-IDENTITY
    ::= { 1 3 6 1 }
END
";
    assert_eq!(detect_dialect(smiv2), MibLanguage::SmiV2);
}

#[test]
fn rejects_invalid_hex_and_binary_radix_digits() {
    let valid_src = b"DEFVAL { 'DE AD BE EF'H } DEFVAL { '0101 1010'B } DEFVAL { 'cafe'h }";
    let mut valid_lexer = Lexer::new(valid_src);
    let tokens = valid_lexer.tokenize().unwrap();
    let hex_count = tokens
        .iter()
        .filter(|t| t.kind == TokenKind::HexString)
        .count();
    let bin_count = tokens
        .iter()
        .filter(|t| t.kind == TokenKind::BinString)
        .count();
    assert_eq!(hex_count, 2);
    assert_eq!(bin_count, 1);

    for bad in [
        b"DEFVAL { 'XYZ'H }".as_slice(),
        b"DEFVAL { '01G2'h }",
        b"DEFVAL { '123'B }",
        b"DEFVAL { '0102'b }",
    ] {
        let mut lex = Lexer::new(bad);
        assert!(
            matches!(lex.tokenize(), Err(TrishulError::Parse { .. })),
            "expected Parse error for {:?}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn lone_minus_advances_lexer_and_detect_dialect_recovers() {
    let mut lexer = Lexer::from_source("- myIdent");
    assert!(matches!(
        lexer.next_token(),
        Err(TrishulError::Parse { .. })
    ));
    let next = lexer.next_token().unwrap().unwrap();
    assert_eq!(next.kind, TokenKind::Ident);
    assert_eq!(next.raw, b"myIdent");
    assert!(lexer.next_token().unwrap().is_none());

    let malformed_v2 = "\
BROKEN-V2-MIB DEFINITIONS ::= BEGIN
ACCESS - 'XYZ'H '123'B
myMod MODULE-IDENTITY
    ::= { 1 3 6 1 }
END
";
    assert_eq!(detect_dialect(malformed_v2), MibLanguage::SmiV2);
}
