//! Rich `ParseError` diagnostics builder and actionable error-hint helpers.

use crate::error::TrishulError;
use crate::parser::lexer::{LineIndex, Token, decode_bytes_lossy};

/// Fluent builder for [`TrishulError::Parse`] with line/column, expected tokens,
/// 3-line contextual source excerpt, and actionable remediation hints.
#[derive(Clone, Debug)]
pub struct ParseErrorBuilder {
    module: Option<String>,
    line: usize,
    column: usize,
    token: String,
    expected: Vec<String>,
    hint: Option<String>,
    excerpt: String,
}

impl ParseErrorBuilder {
    /// Creates a new builder at a 1-based `(line, column)` with the offending token text.
    #[must_use]
    pub fn new(line: usize, column: usize, token: impl Into<String>) -> Self {
        Self {
            module: None,
            line: line.max(1),
            column: column.max(1),
            token: token.into(),
            expected: Vec::new(),
            hint: None,
            excerpt: String::new(),
        }
    }

    /// Creates a builder from an offending [`Token`] and source buffer.
    #[must_use]
    pub fn from_token(token: &Token<'_>, line_index: &LineIndex, src: &[u8]) -> Self {
        let line = (token.line as usize).max(1);
        let column = (token.column as usize).max(1);
        let text = decode_bytes_lossy(token.raw).into_owned();
        let excerpt = line_index.excerpt(src, line);
        Self {
            module: None,
            line,
            column,
            token: text,
            expected: Vec::new(),
            hint: None,
            excerpt,
        }
    }

    /// Creates a builder positioned at EOF using the final line of `src`.
    #[must_use]
    pub fn at_eof(line_index: &LineIndex, src: &[u8]) -> Self {
        let (line, column) = if src.is_empty() {
            (1, 1)
        } else {
            let last_offset = u32::try_from(src.len()).unwrap_or(u32::MAX);
            line_index.line_col(last_offset)
        };
        let excerpt = line_index.excerpt(src, line);
        Self {
            module: None,
            line,
            column,
            token: "<EOF>".to_owned(),
            expected: Vec::new(),
            hint: None,
            excerpt,
        }
    }

    /// Attaches the declared module name, if already parsed.
    #[must_use]
    pub fn module(mut self, module: Option<&str>) -> Self {
        self.module = module.map(ToOwned::to_owned);
        self
    }

    /// Sets the list of expected tokens or grammar constructs.
    #[must_use]
    pub fn expected<I, S>(mut self, items: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.expected = items.into_iter().map(Into::into).collect();
        self
    }

    /// Sets an actionable remediation hint.
    #[must_use]
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Overrides the 3-line source excerpt.
    #[must_use]
    pub fn excerpt(mut self, excerpt: impl Into<String>) -> Self {
        self.excerpt = excerpt.into();
        self
    }

    /// Finalizes the diagnostic into a [`TrishulError::Parse`].
    #[must_use]
    pub fn build(self) -> TrishulError {
        TrishulError::Parse {
            module: self.module,
            line: self.line,
            column: self.column,
            token: self.token,
            expected: self.expected,
            hint: self.hint,
            excerpt: self.excerpt,
        }
    }
}

/// Hint for a missing `::=` assignment operator.
#[must_use]
pub fn hint_missing_assign() -> String {
    "Expected '::=' assignment operator (for example, 'MY-MIB DEFINITIONS ::= BEGIN' or '::= { parent 1 }').".to_owned()
}

/// Hint for a missing `END` keyword at the end of a module.
#[must_use]
pub fn hint_missing_end() -> String {
    "Expected 'END' to close the MIB module body.".to_owned()
}

/// Hint for an uppercase-initial enum or `BITS` label rejected in strict mode.
#[must_use]
pub fn hint_permissive_enum(label: &str) -> String {
    format!(
        "In strict mode, enum/BITS labels must start with a lowercase letter (RFC 2578/2579). Use --permissive to allow '{label}'."
    )
}

/// Hint for an uppercase-initial object or notification descriptor rejected in strict mode.
#[must_use]
pub fn hint_permissive_descriptor(name: &str) -> String {
    format!(
        "In strict mode, object/notification descriptors must start with a lowercase letter (RFC 2578). Use --permissive to allow '{name}'."
    )
}

/// Hint for a trailing comma in `SEQUENCE` or brace-delimited lists rejected in strict mode.
#[must_use]
pub fn hint_permissive_trailing_comma() -> String {
    "Trailing commas before '}' are invalid in strict mode. Use --permissive to allow them."
        .to_owned()
}

/// Hint for an empty hex/binary literal (`''H` / `''B`) rejected in strict mode.
#[must_use]
pub fn hint_permissive_empty_radix(literal: &str) -> String {
    format!(
        "Empty hex/binary literal ({literal}) is invalid in strict mode. Use --permissive to allow it."
    )
}

/// Hint for a C-style hexadecimal literal (`0x...`) rejected in strict mode.
#[must_use]
pub fn hint_permissive_c_hex(literal: &str) -> String {
    format!(
        "C-style hexadecimal literal ({literal}) is invalid in strict mode (use decimal or ASN.1 '...'H syntax). Use --permissive to allow it."
    )
}

/// Hint for an identifier ending with a trailing `-` rejected in strict mode.
#[must_use]
pub fn hint_trailing_hyphen(ident: &str) -> String {
    format!(
        "Identifiers cannot end with a trailing '-' in strict mode ('{ident}'). Use --permissive to allow it."
    )
}

/// Hint for exceeding [`crate::parser::smi_parser::MAX_DEPTH`].
#[must_use]
pub fn hint_recursion_depth(max_depth: usize) -> String {
    format!(
        "Maximum parser recursion depth ({max_depth}) exceeded; check for deeply nested parentheses or braces."
    )
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::parser::lexer::Lexer;

    #[test]
    fn builder_constructs_rich_parse_error() {
        let src = "TEST-MIB DEFINITIONS\nBEGIN\nEND\n";
        let mut lexer = Lexer::from_source(src);
        let tokens = lexer.tokenize().expect("lex");
        let err = ParseErrorBuilder::from_token(&tokens[2], lexer.line_index(), src.as_bytes())
            .module(Some("TEST-MIB"))
            .expected(["::="])
            .hint(hint_missing_assign())
            .build();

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
                assert_eq!(module.as_deref(), Some("TEST-MIB"));
                assert_eq!(line, 2);
                assert_eq!(column, 1);
                assert_eq!(token, "BEGIN");
                assert_eq!(expected, vec!["::=".to_owned()]);
                assert!(hint.as_deref().is_some_and(|h| h.contains("::=")));
                assert!(excerpt.contains("   1 | TEST-MIB DEFINITIONS"));
                assert!(excerpt.contains("   2 | BEGIN"));
                assert!(excerpt.contains("   3 | END"));
            }
            other => unreachable!("unexpected error variant: {other:?}"),
        }
    }

    #[test]
    fn builder_at_eof_formats_last_line_excerpt() {
        let src = "TEST-MIB DEFINITIONS ::= BEGIN\n  foo OBJECT IDENTIFIER ::= { iso 1 }";
        let line_index = LineIndex::new(src.as_bytes());
        let err = ParseErrorBuilder::at_eof(&line_index, src.as_bytes())
            .module(Some("TEST-MIB"))
            .expected(["END"])
            .hint(hint_missing_end())
            .build();

        match err {
            TrishulError::Parse {
                line,
                token,
                hint,
                excerpt,
                ..
            } => {
                assert_eq!(line, 2);
                assert_eq!(token, "<EOF>");
                assert!(hint.as_deref().is_some_and(|h| h.contains("END")));
                assert!(excerpt.contains("   2 |   foo OBJECT IDENTIFIER"));
            }
            other => unreachable!("unexpected error variant: {other:?}"),
        }
    }
}
