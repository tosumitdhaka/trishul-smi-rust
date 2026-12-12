//! Zero-parse structural sniffer and `SMIv1`/`SMIv2` dialect detector.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

use memchr::memchr2;

use crate::error::TrishulError;
use crate::model::MibLanguage;
use crate::parser::lexer::{Keyword, Lexer, TokenKind, decode_bytes_lossy};

const SNIFF_READ_LIMIT: usize = 64 * 1024;

#[inline]
const fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0B | 0x0C)
}

fn skip_comment(bytes: &[u8], mut pos: usize) -> usize {
    pos += 2;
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

fn scan_ident(bytes: &[u8], pos: usize) -> Option<(&[u8], usize)> {
    let &first = bytes.get(pos)?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    let mut end = pos + 1;
    while end < bytes.len() {
        let b = bytes[end];
        if b.is_ascii_alphanumeric()
            || b == b'_'
            || (b == b'-' && bytes.get(end + 1).copied() != Some(b'-'))
        {
            end += 1;
        } else {
            break;
        }
    }
    Some((&bytes[pos..end], end))
}

fn extract_declared_module_name_bytes(source: &str) -> Option<&[u8]> {
    let bytes = source.as_bytes();
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }

    let pos = skip_trivia(bytes, 0);
    let (mod_name, mut pos) = scan_ident(bytes, pos)?;

    pos = skip_trivia(bytes, pos);

    // Optional ASN.1 module OID `{ ... }` before `DEFINITIONS`.
    if bytes.get(pos).copied() == Some(b'{') {
        pos += 1;
        let mut depth = 1usize;
        while pos < bytes.len() && depth > 0 {
            match bytes[pos] {
                b'{' => {
                    depth += 1;
                    pos += 1;
                }
                b'}' => {
                    depth -= 1;
                    pos += 1;
                }
                b'-' if bytes.get(pos + 1).copied() == Some(b'-') => {
                    pos = skip_comment(bytes, pos);
                }
                _ => pos += 1,
            }
        }
        pos = skip_trivia(bytes, pos);
    }

    let (kw_def, next_pos) = scan_ident(bytes, pos)?;
    if kw_def != b"DEFINITIONS" {
        return None;
    }

    pos = skip_trivia(bytes, next_pos);
    if bytes.get(pos..pos + 3) != Some(b"::=") {
        return None;
    }

    pos = skip_trivia(bytes, pos + 3);
    let (kw_begin, _) = scan_ident(bytes, pos)?;
    if kw_begin == b"BEGIN" {
        Some(mod_name)
    } else {
        None
    }
}

/// Extracts the declared ASN.1/SMI module name if `source` begins with
/// `<ModuleName> DEFINITIONS ::= BEGIN`.
#[must_use]
pub fn extract_declared_module_name(source: &str) -> Option<String> {
    extract_declared_module_name_bytes(source)
        .map(|mod_name| String::from_utf8_lossy(mod_name).into_owned())
}

/// Fast, zero-allocation structural check determining whether `source` begins with
/// an ASN.1/SMI module header (`<ModuleName> DEFINITIONS ::= BEGIN`).
#[must_use]
pub fn is_mib_source(source: &str) -> bool {
    extract_declared_module_name_bytes(source).is_some()
}

/// Inspects the leading bytes of `path` to determine whether it is an SMI MIB file.
///
/// # Errors
/// Returns [`TrishulError::Writer`] if `path` cannot be opened or read.
pub fn is_mib_file(path: &Path) -> Result<bool, TrishulError> {
    let mut file = File::open(path).map_err(|err| TrishulError::Writer {
        module: path.display().to_string(),
        path: path.to_path_buf(),
        source: Arc::new(err),
    })?;

    let mut buf = Vec::with_capacity(4096);
    file.by_ref()
        .take(SNIFF_READ_LIMIT as u64)
        .read_to_end(&mut buf)
        .map_err(|err| TrishulError::Writer {
            module: path.display().to_string(),
            path: path.to_path_buf(),
            source: Arc::new(err),
        })?;

    if buf.is_empty() || buf.contains(&0) {
        return Ok(false);
    }

    let text = decode_bytes_lossy(&buf);
    Ok(is_mib_source(&text))
}

/// Auto-detects whether a MIB source uses `SMIv1` or `SMIv2`.
#[must_use]
pub fn detect_dialect(source: &str) -> MibLanguage {
    let mut lexer = Lexer::from_source(source);
    let mut saw_smiv1 = false;

    loop {
        let tok = match lexer.next_token() {
            Ok(Some(tok)) => tok,
            Ok(None) => break,
            Err(_) => continue,
        };
        match tok.kind {
            TokenKind::Keyword(
                Keyword::ModuleIdentity
                | Keyword::ObjectIdentity
                | Keyword::NotificationType
                | Keyword::TextualConvention
                | Keyword::ObjectGroup
                | Keyword::NotificationGroup
                | Keyword::ModuleCompliance
                | Keyword::AgentCapabilities
                | Keyword::MaxAccess
                | Keyword::Counter32
                | Keyword::Counter64
                | Keyword::Gauge32
                | Keyword::Unsigned32
                | Keyword::Integer32
                | Keyword::Bits,
            ) => return MibLanguage::SmiV2,
            TokenKind::Ident
                if matches!(tok.raw, b"SNMPv2-SMI" | b"SNMPv2-TC" | b"SNMPv2-CONF") =>
            {
                return MibLanguage::SmiV2;
            }
            TokenKind::Keyword(
                Keyword::TrapType
                | Keyword::Access
                | Keyword::NetworkAddress
                | Keyword::Counter
                | Keyword::Gauge,
            ) => {
                saw_smiv1 = true;
            }
            TokenKind::Ident
                if matches!(
                    tok.raw,
                    b"RFC1155-SMI" | b"RFC1213-MIB" | b"RFC-1213" | b"RFC-1212" | b"RFC-1215"
                ) =>
            {
                saw_smiv1 = true;
            }
            _ => {}
        }
    }

    if saw_smiv1 {
        MibLanguage::SmiV1
    } else {
        MibLanguage::SmiV2
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn sniffer_accepts_valid_mib_and_rejects_non_mib() {
        assert!(is_mib_source(
            "-- leading comment\nIF-MIB DEFINITIONS ::= BEGIN\nEND\n"
        ));
        assert!(!is_mib_source("{\"module\": \"IF-MIB\"}"));
        assert!(!is_mib_source(
            "<html><body>DEFINITIONS ::= BEGIN</body></html>"
        ));
        assert!(!is_mib_source("def foo():\n    pass\n"));
        assert!(!is_mib_source(""));
    }

    #[test]
    fn dialect_detection_distinguishes_smiv1_and_smiv2() {
        let v1 = "MY-V1-MIB DEFINITIONS ::= BEGIN\nIMPORTS enterprises FROM RFC1155-SMI;\nmyTrap TRAP-TYPE ENTERPRISE enterprises ::= 1\nEND\n";
        assert_eq!(detect_dialect(v1), MibLanguage::SmiV1);

        let v2 = "MY-V2-MIB DEFINITIONS ::= BEGIN\nIMPORTS MODULE-IDENTITY FROM SNMPv2-SMI;\nmyMod MODULE-IDENTITY ::= { 1 }\nEND\n";
        assert_eq!(detect_dialect(v2), MibLanguage::SmiV2);
    }

    #[test]
    fn detect_dialect_recovers_past_lexer_errors() {
        // Contains an SMIv1 indicator (ACCESS) followed by lexer errors (lone `-`, `@`, invalid hex),
        // then an SMIv2 indicator (MODULE-IDENTITY). Must still classify as SMIv2 without hanging.
        let malformed_v2 = "\
MALFORMED-V2 DEFINITIONS ::= BEGIN
-- stray tokens before SMIv2 marker
ACCESS - @ 'XYZ'H
myMod MODULE-IDENTITY ::= { 1 }
END
";
        assert_eq!(detect_dialect(malformed_v2), MibLanguage::SmiV2);
    }
}
