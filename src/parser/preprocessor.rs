//! Quote- and comment-safe `MACRO ::= BEGIN ... END` preprocessor.
//!
//! Replaces stripped `MACRO` definitions with spaces while preserving every
//! `\n` byte so all downstream line numbers and byte offsets remain exact.

use std::borrow::Cow;
use std::collections::BTreeSet;

use memchr::{memchr, memchr2};

/// Output of [`strip_macros`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MacroStripResult<'a> {
    /// Preprocessed source with `MACRO ::= BEGIN ... END` blocks replaced by spaces.
    pub cleaned: Cow<'a, str>,
    /// Symbol names harvested from stripped `MACRO` definitions.
    pub macro_body_symbols: BTreeSet<String>,
}

#[inline]
const fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0B | 0x0C)
}

#[inline]
const fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic()
}

#[inline]
fn is_ident_cont(bytes: &[u8], pos: usize) -> bool {
    let b = bytes[pos];
    b.is_ascii_alphanumeric()
        || b == b'_'
        || (b == b'-' && bytes.get(pos + 1).copied() != Some(b'-'))
}

fn skip_comment(bytes: &[u8], mut pos: usize) -> usize {
    pos += 2; // skip `--`
    while pos < bytes.len() {
        let Some(rel) = memchr2(b'-', b'\n', &bytes[pos..]) else {
            return bytes.len();
        };
        let hit = pos + rel;
        if bytes[hit] == b'\n' {
            return hit + 1;
        }
        if bytes.get(hit + 1).copied() == Some(b'-') {
            return hit + 2;
        }
        pos = hit + 1;
    }
    bytes.len()
}

fn skip_string(bytes: &[u8], start: usize) -> usize {
    let mut cursor = start + 1;
    while cursor < bytes.len() {
        let Some(rel) = memchr(b'"', &bytes[cursor..]) else {
            return bytes.len();
        };
        let quote_pos = cursor + rel;
        let mut backslashes = 0usize;
        let mut check = quote_pos;
        while check > start + 1 && bytes[check - 1] == b'\\' {
            backslashes += 1;
            check -= 1;
        }
        if backslashes % 2 == 1 {
            cursor = quote_pos + 1;
            continue;
        }
        return quote_pos + 1;
    }
    bytes.len()
}

fn skip_trivia(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() {
        if is_ws(bytes[pos]) {
            pos += 1;
        } else if bytes[pos] == b'-' && bytes.get(pos + 1).copied() == Some(b'-') {
            pos = skip_comment(bytes, pos);
        } else {
            break;
        }
    }
    pos
}

fn scan_ident(bytes: &[u8], start: usize) -> usize {
    let mut pos = start + 1;
    while pos < bytes.len() && is_ident_cont(bytes, pos) {
        pos += 1;
    }
    pos
}

/// Strips `MACRO ::= BEGIN ... END` blocks from `src` while preserving exact line numbers and
/// byte offsets for all surrounding tokens.
#[must_use]
pub fn strip_macros(src: &str) -> MacroStripResult<'_> {
    if !src.contains("MACRO") {
        return MacroStripResult {
            cleaned: Cow::Borrowed(src),
            macro_body_symbols: BTreeSet::new(),
        };
    }

    let bytes = src.as_bytes();
    let mut macro_body_symbols = BTreeSet::new();
    let mut out: Vec<u8> = Vec::new();
    let mut last_copied = 0usize;
    let mut pos = 0usize;
    let mut prev_ident: Option<(usize, usize)> = None;

    while pos < bytes.len() {
        let b = bytes[pos];
        if is_ws(b) {
            pos += 1;
        } else if b == b'-' && bytes.get(pos + 1).copied() == Some(b'-') {
            pos = skip_comment(bytes, pos);
        } else if b == b'"' {
            prev_ident = None;
            pos = skip_string(bytes, pos);
        } else if is_ident_start(b) {
            let ident_start = pos;
            let ident_end = scan_ident(bytes, ident_start);
            let ident = &bytes[ident_start..ident_end];

            if ident == b"MACRO" {
                let after_macro = skip_trivia(bytes, ident_end);
                if bytes.get(after_macro..after_macro + 3) == Some(b"::=") {
                    let after_assign = skip_trivia(bytes, after_macro + 3);
                    if after_assign < bytes.len() && is_ident_start(bytes[after_assign]) {
                        let kw_end = scan_ident(bytes, after_assign);
                        if &bytes[after_assign..kw_end] == b"BEGIN" {
                            let strip_start = if let Some((ps, pe)) = prev_ident {
                                macro_body_symbols
                                    .insert(String::from_utf8_lossy(&bytes[ps..pe]).into_owned());
                                ps
                            } else {
                                ident_start
                            };

                            let strip_end = scan_macro_body(bytes, kw_end, &mut macro_body_symbols);

                            if out.is_empty() {
                                out.reserve(bytes.len());
                            }
                            out.extend_from_slice(&bytes[last_copied..strip_start]);
                            for &ch in &bytes[strip_start..strip_end] {
                                out.push(if ch == b'\n' { b'\n' } else { b' ' });
                            }
                            last_copied = strip_end;
                            pos = strip_end;
                            prev_ident = None;
                            continue;
                        }
                    }
                }
            }

            prev_ident = Some((ident_start, ident_end));
            pos = ident_end;
        } else {
            prev_ident = None;
            pos += 1;
        }
    }

    if last_copied == 0 {
        return MacroStripResult {
            cleaned: Cow::Borrowed(src),
            macro_body_symbols,
        };
    }

    out.extend_from_slice(&bytes[last_copied..]);
    let cleaned = String::from_utf8(out)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    MacroStripResult {
        cleaned: Cow::Owned(cleaned),
        macro_body_symbols,
    }
}

fn scan_macro_body(
    bytes: &[u8],
    mut pos: usize,
    macro_body_symbols: &mut BTreeSet<String>,
) -> usize {
    let mut depth = 1usize;
    let mut last_ident: Option<&[u8]> = None;

    while pos < bytes.len() {
        let b = bytes[pos];
        if is_ws(b) {
            pos += 1;
        } else if b == b'-' && bytes.get(pos + 1).copied() == Some(b'-') {
            last_ident = None;
            pos = skip_comment(bytes, pos);
        } else if b == b'"' {
            last_ident = None;
            pos = skip_string(bytes, pos);
        } else if bytes.get(pos..pos + 3) == Some(b"::=") {
            if let Some(name) = last_ident.take() {
                macro_body_symbols.insert(String::from_utf8_lossy(name).into_owned());
            }
            pos += 3;
        } else if is_ident_start(b) {
            let ident_start = pos;
            let ident_end = scan_ident(bytes, ident_start);
            let ident = &bytes[ident_start..ident_end];
            if ident == b"BEGIN" {
                depth += 1;
                last_ident = None;
            } else if ident == b"END" {
                depth -= 1;
                if depth == 0 {
                    return ident_end;
                }
                last_ident = None;
            } else {
                last_ident = Some(ident);
            }
            pos = ident_end;
        } else {
            last_ident = None;
            pos += 1;
        }
    }

    bytes.len()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn fast_path_borrows_without_allocation() {
        let src = "IF-MIB DEFINITIONS ::= BEGIN\nEND\n";
        let res = strip_macros(src);
        assert!(matches!(res.cleaned, Cow::Borrowed(_)));
        assert!(res.macro_body_symbols.is_empty());
    }

    #[test]
    fn strips_macro_and_preserves_line_numbers() {
        let src = "MY-SMI DEFINITIONS ::= BEGIN\n\nOBJECT-TYPE MACRO ::= BEGIN\n  TYPE NOTATION ::= \"END\"\n  -- END in comment\n  VALUE NOTATION ::= value(VALUE ObjectName)\nEND\n\nmyObj OBJECT IDENTIFIER ::= { 1 3 }\nEND\n";
        let res = strip_macros(src);
        assert!(matches!(res.cleaned, Cow::Owned(_)));
        assert_eq!(res.cleaned.len(), src.len());
        assert_eq!(res.cleaned.matches('\n').count(), src.matches('\n').count());
        assert!(!res.cleaned.contains("TYPE NOTATION"));
        assert!(res.cleaned.contains("myObj OBJECT IDENTIFIER ::= { 1 3 }"));
        assert!(res.macro_body_symbols.contains("OBJECT-TYPE"));
    }

    #[test]
    fn ignores_macro_keyword_inside_string_or_comment() {
        let src = "TEST-MIB DEFINITIONS ::= BEGIN\n-- OBJECT-TYPE MACRO ::= BEGIN END\nfoo OBJECT-TYPE DESCRIPTION \"MACRO ::= BEGIN END\" ::= { 1 }\nEND\n";
        let res = strip_macros(src);
        assert!(res.cleaned.contains("foo OBJECT-TYPE"));
        assert!(res.macro_body_symbols.is_empty());
    }
}
