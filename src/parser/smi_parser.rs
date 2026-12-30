//! Hand-written recursive-descent `SMIv1`/`SMIv2` parser.
//!
//! Operates on [`Token`] streams produced by [`Lexer`] after [`strip_macros`]
//! and [`detect_dialect`], enforcing an explicit recursion depth guard
//! ([`MAX_DEPTH`]) and supporting both [`CompileMode::Strict`] and
//! [`CompileMode::Permissive`] modes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde_json::json;

use crate::error::TrishulError;
use crate::model::{
    CompileMode, Constraint, DuplicateEnumLabel, IndexItem, MibModule, MibObject, MibType,
    Revision, Span, ValidationResult,
};
use crate::parser::diagnostics::{
    ParseErrorBuilder, hint_missing_assign, hint_missing_end, hint_permissive_c_hex,
    hint_permissive_descriptor, hint_permissive_empty_radix, hint_permissive_enum,
    hint_permissive_trailing_comma, hint_recursion_depth, hint_trailing_hyphen,
};
use crate::parser::lexer::{Keyword, Lexer, LineIndex, Token, TokenKind, decode_bytes_lossy};
use crate::parser::preprocessor::strip_macros;
use crate::parser::sniffer::detect_dialect;

/// Maximum recursive-descent nesting depth before returning [`TrishulError::Parse`].
pub const MAX_DEPTH: usize = 128;

/// Parses an `SMIv1`/`SMIv2` MIB source string into a [`MibModule`].
///
/// # Errors
/// Returns [`TrishulError::Parse`] if lexing or parsing fails under the
/// requested [`CompileMode`], or if nesting exceeds [`MAX_DEPTH`].
pub fn parse_mib(source: &str, mode: CompileMode) -> Result<MibModule, TrishulError> {
    parse_mib_with_options(source, mode, false)
}

/// Internal parser entry point that optionally elides descriptive text clauses
/// (`DESCRIPTION`, `REFERENCE`, `ORGANIZATION`, `CONTACT-INFO`) at parse time
/// when `skip_texts` is `true`, avoiding heap allocations for `--no-texts`.
pub(crate) fn parse_mib_with_options(
    source: &str,
    mode: CompileMode,
    skip_texts: bool,
) -> Result<MibModule, TrishulError> {
    let stripped = strip_macros(source);
    let language = detect_dialect(&stripped.cleaned);
    let src_bytes = stripped.cleaned.as_bytes();
    let mut lexer = Lexer::new(src_bytes);
    let tokens = lexer.tokenize()?;
    let line_index = if matches!(stripped.cleaned, std::borrow::Cow::Borrowed(_)) {
        lexer.into_line_index()
    } else {
        LineIndex::new(source.as_bytes())
    };

    let mut parser = Parser {
        src: source.as_bytes(),
        line_index,
        tokens,
        pos: 0,
        depth: 0,
        pending_empty_defaults: Vec::new(),
        mode,
        skip_texts,
        module: MibModule {
            language,
            compile_mode: mode,
            macro_body_symbols: stripped.macro_body_symbols,
            ..Default::default()
        },
    };

    parser.parse_module()?;
    parser.validate_pending_defaults()?;
    Ok(parser.module)
}

/// Validates an `SMIv1`/`SMIv2` MIB source string without performing full
/// dependency resolution or JSON emission.
#[must_use]
pub fn validate_mib(source: &str, permissive: bool) -> ValidationResult {
    let mode = if permissive {
        CompileMode::Permissive
    } else {
        CompileMode::Strict
    };

    match parse_mib(source, mode) {
        Ok(module) => ValidationResult {
            valid: true,
            path: PathBuf::new(),
            module_name: Some(module.name),
            dialect: Some(module.language),
            warnings: module.parser_warnings,
            error: None,
            hint: None,
        },
        Err(err) => {
            let (module_name, hint) = match &err {
                TrishulError::Parse { module, hint, .. } => (module.clone(), hint.clone()),
                _ => (None, None),
            };
            ValidationResult {
                valid: false,
                path: PathBuf::new(),
                module_name,
                dialect: None,
                warnings: Vec::new(),
                error: Some(err.to_string()),
                hint,
            }
        }
    }
}

#[derive(Clone, Debug)]
struct ParsedOid {
    parent: Option<String>,
    subids: Vec<u32>,
    end_span: u32,
}

#[derive(Clone, Debug)]
struct ParsedTypeExpr {
    syntax_text: String,
    base_type: Option<String>,
    constraints: Vec<Constraint>,
    enums: BTreeMap<String, i64>,
}

// Every applied SIZE restriction must contain length 0. An unknown bound is not
// evidence: this narrow rule does not attempt general constraint/type checking.
fn sizes_admit_zero(constraints: &[Constraint]) -> bool {
    constraints.iter().all(|c| {
        c.kind == "size"
            && c.data.as_array().is_some_and(|union| {
                union.iter().any(|v| {
                    v.as_u64() == Some(0) || v.as_array().is_some_and(|bounds| {
            matches!(bounds.as_slice(), [lo, hi] if lo.as_u64() == Some(0) && hi.as_u64().is_some())
        })
                })
            })
    })
}

fn accepts_empty_octets(
    start: &str,
    module: &MibModule,
    memo: &mut BTreeMap<String, bool>,
) -> bool {
    let mut seen = BTreeSet::new();
    let mut name = start;
    let result = loop {
        if name == "OCTET STRING" {
            break true;
        }
        // A reserved primitive base cannot be redefined as a byte string by a
        // malformed local assignment with that spelling.
        if is_builtin_non_octet(name) {
            break false;
        }
        if let Some(result) = memo.get(name) {
            break *result;
        }
        if !seen.insert(name) {
            break false;
        }
        if let Some(def) = module.types.get(name) {
            if def.enums.is_empty()
                && sizes_admit_zero(&def.constraints)
                && let Some(base) = &def.base_type
            {
                name = base;
                continue;
            }
            break false;
        }
        // SNMPv2-TC is already a built-in base module; its DisplayString is
        // defined by RFC 2579 §2 as OCTET STRING (SIZE (0..255)).
        // Never infer a vendor type by its spelling or an ambiguous import.
        let mut providers = module
            .imports
            .iter()
            .filter(|(_, symbols)| symbols.iter().any(|s| s == name));
        break name == "DisplayString"
            && providers
                .next()
                .is_some_and(|(provider, _)| provider == "SNMPv2-TC")
            && providers.next().is_none();
    };
    for name in seen {
        memo.insert(name.to_owned(), result);
    }
    result
}

// Called after OCTET STRING is handled. Not all ASN.1 reserved type names
// (for example BOOLEAN) have a dedicated lexer Keyword variant.
fn is_builtin_non_octet(name: &str) -> bool {
    Keyword::from_bytes(name.as_bytes()).is_some()
        || is_reserved_descriptor(name)
        || name.contains(' ')
}

fn is_reserved_descriptor(name: &str) -> bool {
    matches!(
        name,
        "ABSENT"
            | "ACCESS"
            | "AGENT-CAPABILITIES"
            | "ANY"
            | "APPLICATION"
            | "AUGMENTS"
            | "BEGIN"
            | "BIT"
            | "BITS"
            | "BOOLEAN"
            | "BY"
            | "CHOICE"
            | "COMPONENT"
            | "COMPONENTS"
            | "CONTACT-INFO"
            | "Counter32"
            | "Counter64"
            | "CREATION-REQUIRES"
            | "DEFAULT"
            | "DEFINED"
            | "DEFINITIONS"
            | "DEFVAL"
            | "DESCRIPTION"
            | "DISPLAY-HINT"
            | "END"
            | "ENTERPRISE"
            | "ENUMERATED"
            | "EXPLICIT"
            | "EXPORTS"
            | "EXTERNAL"
            | "FALSE"
            | "FROM"
            | "Gauge32"
            | "GROUP"
            | "IDENTIFIER"
            | "IMPLICIT"
            | "IMPLIED"
            | "IMPORTS"
            | "INCLUDES"
            | "INDEX"
            | "INTEGER"
            | "Integer32"
            | "IpAddress"
            | "LAST-UPDATED"
            | "MACRO"
            | "MANDATORY-GROUPS"
            | "MAX"
            | "MAX-ACCESS"
            | "MIN"
            | "MIN-ACCESS"
            | "MINUS-INFINITY"
            | "MODULE"
            | "MODULE-COMPLIANCE"
            | "MODULE-IDENTITY"
            | "NOTIFICATION-GROUP"
            | "NOTIFICATION-TYPE"
            | "NOTIFICATIONS"
            | "NULL"
            | "OBJECT"
            | "OBJECT-GROUP"
            | "OBJECT-IDENTITY"
            | "OBJECT-TYPE"
            | "OBJECTS"
            | "OCTET"
            | "OF"
            | "Opaque"
            | "OPTIONAL"
            | "ORGANIZATION"
            | "PLUS-INFINITY"
            | "PRESENT"
            | "PRIVATE"
            | "PRODUCT-RELEASE"
            | "REAL"
            | "REFERENCE"
            | "REVISION"
            | "SEQUENCE"
            | "SET"
            | "SIZE"
            | "STATUS"
            | "STRING"
            | "SUPPORTS"
            | "SYNTAX"
            | "TAGS"
            | "TEXTUAL-CONVENTION"
            | "TimeTicks"
            | "TRAP-TYPE"
            | "TRUE"
            | "UNITS"
            | "UNIVERSAL"
            | "Unsigned32"
            | "VARIABLES"
            | "VARIATION"
            | "WITH"
            | "WRITE-SYNTAX"
    )
}

struct Parser<'a> {
    src: &'a [u8],
    line_index: LineIndex,
    tokens: Vec<Token<'a>>,
    pos: usize,
    depth: usize,
    mode: CompileMode,
    skip_texts: bool,
    pending_empty_defaults: Vec<(String, Token<'a>, Option<usize>)>,
    module: MibModule,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Token<'a>> {
        self.tokens.get(self.pos)
    }

    fn peek_n(&self, offset: usize) -> Option<&Token<'a>> {
        self.tokens.get(self.pos.saturating_add(offset))
    }

    fn advance(&mut self) -> Option<Token<'a>> {
        let tok = self.tokens.get(self.pos).copied();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn at_eof(&self) -> bool {
        self.pos >= self.tokens.len()
    }

    fn check_kind(&self, kind: TokenKind) -> bool {
        self.peek().is_some_and(|t| t.kind == kind)
    }

    fn check_keyword(&self, kw: Keyword) -> bool {
        self.check_kind(TokenKind::Keyword(kw))
    }

    fn eat_kind(&mut self, kind: TokenKind) -> bool {
        if self.check_kind(kind) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn eat_keyword(&mut self, kw: Keyword) -> bool {
        self.eat_kind(TokenKind::Keyword(kw))
    }

    fn with_depth<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, TrishulError>,
    ) -> Result<T, TrishulError> {
        if self.depth >= MAX_DEPTH {
            return Err(self.error_here(
                &["valid nested construct"],
                Some(hint_recursion_depth(MAX_DEPTH)),
            ));
        }
        self.depth += 1;
        let res = f(self);
        self.depth = self.depth.saturating_sub(1);
        res
    }

    fn module_name_opt(&self) -> Option<&str> {
        if self.module.name.is_empty() {
            None
        } else {
            Some(self.module.name.as_str())
        }
    }

    fn error_here(&self, expected: &[&str], hint: Option<String>) -> TrishulError {
        let mut builder = if let Some(tok) = self.peek() {
            ParseErrorBuilder::from_token(tok, &self.line_index, self.src)
        } else {
            ParseErrorBuilder::at_eof(&self.line_index, self.src)
        };
        builder = builder
            .module(self.module_name_opt())
            .expected(expected.iter().copied());
        if let Some(h) = hint {
            builder = builder.hint(h);
        }
        builder.build()
    }

    fn error_at_token(
        &self,
        tok: &Token<'_>,
        expected: &[&str],
        hint: Option<String>,
    ) -> TrishulError {
        let mut builder = ParseErrorBuilder::from_token(tok, &self.line_index, self.src)
            .module(self.module_name_opt())
            .expected(expected.iter().copied());
        if let Some(h) = hint {
            builder = builder.hint(h);
        }
        builder.build()
    }

    fn record_warning(&mut self, tok: &Token<'_>, msg: impl Into<String>) {
        let text = msg.into();
        self.module
            .parser_warnings
            .push(format!("line {}:{}: {text}", tok.line, tok.column));
    }

    fn validate_ident_token(&mut self, tok: &Token<'_>, name: &str) -> Result<(), TrishulError> {
        if name.ends_with('-') {
            match self.mode {
                CompileMode::Strict => {
                    return Err(self.error_at_token(
                        tok,
                        &["valid identifier without trailing '-'"],
                        Some(hint_trailing_hyphen(name)),
                    ));
                }
                CompileMode::Permissive => {
                    self.record_warning(
                        tok,
                        format!("identifier '{name}' ends with a trailing '-'"),
                    );
                }
            }
        }
        Ok(())
    }

    fn check_lowercase_descriptor(
        &mut self,
        tok: &Token<'_>,
        name: &str,
    ) -> Result<(), TrishulError> {
        if name.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
            match self.mode {
                CompileMode::Strict => {
                    return Err(self.error_at_token(
                        tok,
                        &["lowercase-initial descriptor"],
                        Some(hint_permissive_descriptor(name)),
                    ));
                }
                CompileMode::Permissive => {
                    self.record_warning(
                        tok,
                        format!("descriptor '{name}' starts with an uppercase letter"),
                    );
                }
            }
        }
        Ok(())
    }

    fn check_lowercase_enum(&mut self, tok: &Token<'_>, label: &str) -> Result<(), TrishulError> {
        if label.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
            match self.mode {
                CompileMode::Strict => {
                    return Err(self.error_at_token(
                        tok,
                        &["lowercase-initial enum/BITS label"],
                        Some(hint_permissive_enum(label)),
                    ));
                }
                CompileMode::Permissive => {
                    self.record_warning(
                        tok,
                        format!("enum/BITS label '{label}' starts with an uppercase letter"),
                    );
                }
            }
        }
        Ok(())
    }

    // RFC 2578 §3.7 reserved words cannot become identifiers in the
    // permissive notification extension. Match case exactly, not prefixes.
    fn check_notification_descriptor(
        &mut self,
        tok: &Token<'_>,
        name: &str,
    ) -> Result<(), TrishulError> {
        if is_reserved_descriptor(name) {
            return Err(self.error_at_token(tok, &["non-reserved notification descriptor"], None));
        }
        self.check_lowercase_descriptor(tok, name)
    }

    fn validate_pending_defaults(&mut self) -> Result<(), TrishulError> {
        let mut memo = BTreeMap::new();
        let mut remove_resolved = false;
        for (syntax, tok, warning_slot) in std::mem::take(&mut self.pending_empty_defaults) {
            if accepts_empty_octets(&syntax, &self.module, &mut memo) {
                if let Some(slot) = warning_slot {
                    self.module.parser_warnings[slot].clear();
                    remove_resolved = true;
                }
            } else if warning_slot.is_none() {
                self.check_radix_literal(&tok)?;
            }
        }
        if remove_resolved {
            self.module
                .parser_warnings
                .retain(|warning| !warning.is_empty());
        }
        Ok(())
    }

    // Count only clauses consumed by the grammar. On repeated SYNTAX/DEFVAL,
    // retain legacy warnings at their original positions; strict mode reports
    // the first formerly provisional token. Normal nonempty clauses are unchanged.
    fn revoke_empty_defaults(&mut self, first: usize) -> Result<(), TrishulError> {
        if let Some((_, tok, _)) = self.pending_empty_defaults.get(first) {
            let tok = *tok;
            self.pending_empty_defaults.truncate(first);
            if self.mode == CompileMode::Strict {
                self.check_radix_literal(&tok)?;
            }
        }
        Ok(())
    }

    fn parse_object_default(
        &mut self,
        obj: &MibObject,
        ambiguous_default: bool,
    ) -> Result<String, TrishulError> {
        // Only a single *zero-digit* radix literal directly inside the OBJECT-TYPE
        // DEFVAL braces is an empty-octet spelling. Nested, numeric, whitespace
        // and VARIATION/generic/constraint paths keep their original rules.
        if !ambiguous_default
            && self.check_kind(TokenKind::LBrace)
            && let Some(tok) = self.peek_n(1).copied()
            && matches!(tok.kind, TokenKind::HexString | TokenKind::BinString)
            && tok.radix_digits().is_some_and(<[u8]>::is_empty)
            && self.peek_n(2).is_some_and(|t| t.kind == TokenKind::RBrace)
            && obj.enums.is_empty()
            && sizes_admit_zero(&obj.constraints)
            && let Some(syntax) = &obj.syntax
        {
            self.pos += 3;
            // A known non-octet primitive can never become an octet default:
            // retain the immediate original-token strict error.
            if syntax != "OCTET STRING" && is_builtin_non_octet(syntax) {
                return self.check_radix_literal(&tok);
            }
            // Reserve the ordinary warning at its original position. It is
            // withdrawn only after the final type and macro clauses are known.
            let slot = if self.mode == CompileMode::Permissive {
                let index = self.module.parser_warnings.len();
                self.check_radix_literal(&tok)?;
                Some(index)
            } else {
                None
            };
            self.pending_empty_defaults
                .push((syntax.clone(), tok, slot));
            return Ok(tok.as_str_lossy().into_owned());
        }
        self.parse_defval()
    }

    fn check_radix_literal(&mut self, tok: &Token<'_>) -> Result<String, TrishulError> {
        let text = tok.as_str_lossy().into_owned();
        let is_empty = tok
            .radix_digits()
            .is_some_and(|digits| digits.iter().all(u8::is_ascii_whitespace));
        if is_empty {
            match self.mode {
                CompileMode::Strict => {
                    return Err(self.error_at_token(
                        tok,
                        &["non-empty hex or binary literal"],
                        Some(hint_permissive_empty_radix(&text)),
                    ));
                }
                CompileMode::Permissive => {
                    self.record_warning(tok, format!("empty hex/binary literal {text}"));
                }
            }
        }
        Ok(text)
    }

    fn expect_kind(&mut self, kind: TokenKind, label: &str) -> Result<Token<'a>, TrishulError> {
        if let Some(tok) = self.peek().copied()
            && tok.kind == kind
        {
            self.pos += 1;
            return Ok(tok);
        }
        let hint = if kind == TokenKind::Assign {
            Some(hint_missing_assign())
        } else if kind == TokenKind::Keyword(Keyword::End) {
            Some(hint_missing_end())
        } else {
            None
        };
        Err(self.error_here(&[label], hint))
    }

    fn expect_keyword(&mut self, kw: Keyword) -> Result<Token<'a>, TrishulError> {
        self.expect_kind(TokenKind::Keyword(kw), kw.as_str())
    }

    fn expect_ident(&mut self) -> Result<(Token<'a>, String), TrishulError> {
        let Some(tok) = self.peek().copied() else {
            return Err(self.error_here(&["identifier"], None));
        };
        if tok.kind == TokenKind::Ident {
            self.pos += 1;
            let name = tok.as_str_lossy().into_owned();
            self.validate_ident_token(&tok, &name)?;
            Ok((tok, name))
        } else {
            Err(self.error_at_token(&tok, &["identifier"], None))
        }
    }

    fn expect_symbol_name(&mut self) -> Result<(Token<'a>, String), TrishulError> {
        let Some(tok) = self.peek().copied() else {
            return Err(self.error_here(&["symbol name"], None));
        };
        match tok.kind {
            TokenKind::Ident | TokenKind::Keyword(_) => {
                self.pos += 1;
                let name = tok.as_str_lossy().into_owned();
                if tok.kind == TokenKind::Ident {
                    self.validate_ident_token(&tok, &name)?;
                }
                Ok((tok, name))
            }
            _ => Err(self.error_at_token(&tok, &["symbol name"], None)),
        }
    }

    fn expect_string(&mut self) -> Result<String, TrishulError> {
        let tok = self.expect_kind(TokenKind::StringLiteral, "quoted string")?;
        let inner = tok.string_contents().unwrap_or_default();
        Ok(decode_bytes_lossy(inner).into_owned())
    }

    fn skip_string(&mut self) -> Result<(), TrishulError> {
        let _ = self.expect_kind(TokenKind::StringLiteral, "quoted string")?;
        Ok(())
    }

    fn expect_text_string(&mut self) -> Result<Option<String>, TrishulError> {
        if self.skip_texts {
            self.skip_string()?;
            Ok(None)
        } else {
            self.expect_string().map(Some)
        }
    }

    fn expect_i64(&mut self) -> Result<(Token<'a>, i64), TrishulError> {
        let tok = self.expect_kind(TokenKind::Number, "integer")?;
        let Some(val) = tok.parse_i64() else {
            return Err(self.error_at_token(&tok, &["64-bit signed integer"], None));
        };
        Ok((tok, val))
    }

    fn expect_u32(&mut self) -> Result<(Token<'a>, u32), TrishulError> {
        let (tok, val) = self.expect_i64()?;
        let Ok(unsigned) = u32::try_from(val) else {
            return Err(self.error_at_token(&tok, &["non-negative 32-bit integer"], None));
        };
        Ok((tok, unsigned))
    }

    /// Consumes a trailing comma before `}` according to `Strict` vs `Permissive`.
    fn handle_comma_or_rbrace(&mut self, context: &str) -> Result<bool, TrishulError> {
        if let Some(comma_tok) = self.peek().copied()
            && comma_tok.kind == TokenKind::Comma
        {
            self.pos += 1;
            if self.check_kind(TokenKind::RBrace) {
                match self.mode {
                    CompileMode::Strict => {
                        return Err(self.error_at_token(
                            &comma_tok,
                            &["item before '}'"],
                            Some(hint_permissive_trailing_comma()),
                        ));
                    }
                    CompileMode::Permissive => {
                        self.record_warning(
                            &comma_tok,
                            format!("trailing comma before '}}' in {context}"),
                        );
                        return Ok(false);
                    }
                }
            }
            return Ok(true);
        }
        Ok(false)
    }

    // -------------------------------------------------------------------------
    // Top-level Module Grammar
    // -------------------------------------------------------------------------

    fn parse_module(&mut self) -> Result<(), TrishulError> {
        let (_, mod_name) = self.expect_ident()?;
        self.module.name = mod_name;

        // Optional ASN.1 module OID `{ ... }` before `DEFINITIONS`.
        if self.check_kind(TokenKind::LBrace) {
            let _ = self.parse_oid_value()?;
        }

        self.expect_keyword(Keyword::Definitions)?;
        self.expect_kind(TokenKind::Assign, "::=")?;
        self.expect_keyword(Keyword::Begin)?;

        if self.eat_keyword(Keyword::Exports) {
            self.parse_exports()?;
        }

        if self.eat_keyword(Keyword::Imports) {
            self.parse_imports()?;
        }

        while !self.at_eof() && !self.check_keyword(Keyword::End) {
            self.parse_definition()?;
        }

        if self.at_eof() {
            return Err(self.error_here(&["END"], Some(hint_missing_end())));
        }
        self.expect_keyword(Keyword::End)?;
        Ok(())
    }

    fn parse_exports(&mut self) -> Result<(), TrishulError> {
        while !self.at_eof() && !self.check_kind(TokenKind::Semicolon) {
            self.advance();
        }
        self.expect_kind(TokenKind::Semicolon, ";")?;
        Ok(())
    }

    fn parse_imports(&mut self) -> Result<(), TrishulError> {
        while !self.at_eof() && !self.check_kind(TokenKind::Semicolon) {
            let mut symbols = Vec::new();
            loop {
                if self.check_keyword(Keyword::From)
                    || self.check_kind(TokenKind::Semicolon)
                    || self.at_eof()
                {
                    break;
                }
                let (_, sym) = self.expect_symbol_name()?;
                symbols.push(sym);
                if !self.eat_kind(TokenKind::Comma) {
                    break;
                }
            }
            self.expect_keyword(Keyword::From)?;
            let (_, from_module) = self.expect_ident()?;
            // Optional OID after module name in ASN.1 IMPORTS.
            if self.check_kind(TokenKind::LBrace) {
                let _ = self.parse_oid_value()?;
            }
            self.module
                .imports
                .entry(from_module)
                .or_default()
                .extend(symbols);
        }
        self.expect_kind(TokenKind::Semicolon, ";")?;
        Ok(())
    }

    fn parse_definition(&mut self) -> Result<(), TrishulError> {
        let (name_tok, name) = self.expect_symbol_name()?;
        let start_span = name_tok.span.start;

        let Some(next) = self.peek().copied() else {
            return Err(self.error_here(
                &["::=", "OBJECT-TYPE", "MODULE-IDENTITY", "OBJECT IDENTIFIER"],
                None,
            ));
        };

        match next.kind {
            TokenKind::Keyword(Keyword::ModuleIdentity) => {
                self.check_lowercase_descriptor(&name_tok, &name)?;
                self.pos += 1;
                self.parse_module_identity(name, start_span)
            }
            TokenKind::Keyword(Keyword::ObjectIdentity) => {
                self.check_lowercase_descriptor(&name_tok, &name)?;
                self.pos += 1;
                self.parse_object_identity(name, start_span)
            }
            TokenKind::Keyword(Keyword::ObjectType) => {
                self.check_lowercase_descriptor(&name_tok, &name)?;
                self.pos += 1;
                self.parse_object_type(name, start_span)
            }
            TokenKind::Keyword(Keyword::NotificationType) => {
                self.check_notification_descriptor(&name_tok, &name)?;
                self.pos += 1;
                self.parse_notification_type(name, start_span)
            }
            TokenKind::Keyword(Keyword::TrapType) => {
                self.check_lowercase_descriptor(&name_tok, &name)?;
                self.pos += 1;
                self.parse_trap_type(name, start_span)
            }
            TokenKind::Keyword(Keyword::ObjectGroup) => {
                self.check_lowercase_descriptor(&name_tok, &name)?;
                self.pos += 1;
                self.parse_group(name, start_span, "OBJECT-GROUP", Keyword::Objects)
            }
            TokenKind::Keyword(Keyword::NotificationGroup) => {
                self.check_lowercase_descriptor(&name_tok, &name)?;
                self.pos += 1;
                self.parse_group(
                    name,
                    start_span,
                    "NOTIFICATION-GROUP",
                    Keyword::Notifications,
                )
            }
            TokenKind::Keyword(Keyword::ModuleCompliance) => {
                self.check_lowercase_descriptor(&name_tok, &name)?;
                self.pos += 1;
                self.parse_module_compliance(name, start_span)
            }
            TokenKind::Keyword(Keyword::AgentCapabilities) => {
                self.check_lowercase_descriptor(&name_tok, &name)?;
                self.pos += 1;
                self.parse_agent_capabilities(name, start_span)
            }
            TokenKind::Keyword(Keyword::Object) => {
                self.check_lowercase_descriptor(&name_tok, &name)?;
                self.pos += 1;
                self.parse_object_identifier_def(name, start_span)
            }
            TokenKind::Assign => {
                self.pos += 1;
                self.parse_type_or_value_assignment(name, start_span)
            }
            _ => {
                // Handle SMIv1/ASN.1 value assignments like `foo INTEGER ::= 1`
                if Self::is_type_start(&next) {
                    let _ = self.parse_type_expr(&name)?;
                    self.expect_kind(TokenKind::Assign, "::=")?;
                    self.skip_value()?;
                    Ok(())
                } else {
                    Err(self.error_at_token(
                        &next,
                        &[
                            "::=",
                            "OBJECT-TYPE",
                            "MODULE-IDENTITY",
                            "OBJECT-IDENTITY",
                            "NOTIFICATION-TYPE",
                            "TRAP-TYPE",
                            "OBJECT IDENTIFIER",
                        ],
                        Some(hint_missing_assign()),
                    ))
                }
            }
        }
    }

    fn parse_object_identifier_def(
        &mut self,
        name: String,
        start_span: u32,
    ) -> Result<(), TrishulError> {
        self.expect_keyword(Keyword::Identifier)?;
        self.expect_kind(TokenKind::Assign, "::=")?;
        let oid = self.parse_oid_value()?;
        self.module.objects.insert(
            name.clone(),
            MibObject {
                name,
                object_type: "OBJECT IDENTIFIER".to_owned(),
                oid_parent: oid.parent,
                oid_subids: oid.subids,
                span: Span {
                    start: start_span,
                    end: oid.end_span,
                },
                ..Default::default()
            },
        );
        Ok(())
    }

    const fn is_type_start(tok: &Token<'_>) -> bool {
        matches!(
            tok.kind,
            TokenKind::LBracket
                | TokenKind::Keyword(
                    Keyword::Integer
                        | Keyword::Integer32
                        | Keyword::Unsigned32
                        | Keyword::Counter32
                        | Keyword::Counter64
                        | Keyword::Gauge32
                        | Keyword::TimeTicks
                        | Keyword::IpAddress
                        | Keyword::Opaque
                        | Keyword::Counter
                        | Keyword::Gauge
                        | Keyword::NetworkAddress
                        | Keyword::Bits
                        | Keyword::Octet
                        | Keyword::Sequence
                        | Keyword::Choice
                )
        )
    }

    // -------------------------------------------------------------------------
    // SMI Macro Definitions
    // -------------------------------------------------------------------------

    fn parse_module_identity(&mut self, name: String, start_span: u32) -> Result<(), TrishulError> {
        let mut last_updated = None;
        let mut organization = None;
        let mut contact_info = None;
        let mut description = None;
        let mut revisions = Vec::new();

        while !self.at_eof() && !self.check_kind(TokenKind::Assign) {
            if self.eat_keyword(Keyword::LastUpdated) {
                last_updated = Some(self.expect_string()?);
            } else if self.eat_keyword(Keyword::Organization) {
                organization = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::ContactInfo) {
                contact_info = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Description) {
                description = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Revision) {
                let date = self.expect_string()?;
                let rev_desc = if self.eat_keyword(Keyword::Description) {
                    self.expect_text_string()?
                } else {
                    None
                };
                revisions.push(Revision {
                    date,
                    description: rev_desc,
                });
            } else {
                return Err(self.error_here(
                    &[
                        "LAST-UPDATED",
                        "ORGANIZATION",
                        "CONTACT-INFO",
                        "DESCRIPTION",
                        "REVISION",
                        "::=",
                    ],
                    None,
                ));
            }
        }

        self.expect_kind(TokenKind::Assign, "::=")?;
        let oid = self.parse_oid_value()?;
        let (oid_parent, oid_subids, end_span) = (oid.parent, oid.subids, oid.end_span);

        self.module.lastupdated = last_updated;
        self.module.organization = organization;
        self.module.contactinfo = contact_info;
        self.module.description.clone_from(&description);
        self.module.revisions = revisions;
        self.module.objects.insert(
            name.clone(),
            MibObject {
                name,
                object_type: "MODULE-IDENTITY".to_owned(),
                description,
                oid_parent,
                oid_subids,
                span: Span {
                    start: start_span,
                    end: end_span,
                },
                ..Default::default()
            },
        );
        Ok(())
    }

    fn parse_object_identity(&mut self, name: String, start_span: u32) -> Result<(), TrishulError> {
        let mut status = None;
        let mut description = None;
        let mut reference = None;

        while !self.at_eof() && !self.check_kind(TokenKind::Assign) {
            if self.eat_keyword(Keyword::Status) {
                let (_, s) = self.expect_ident()?;
                status = Some(s);
            } else if self.eat_keyword(Keyword::Description) {
                description = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Reference) {
                reference = self.expect_text_string()?;
            } else {
                return Err(self.error_here(&["STATUS", "DESCRIPTION", "REFERENCE", "::="], None));
            }
        }

        self.expect_kind(TokenKind::Assign, "::=")?;
        let oid = self.parse_oid_value()?;
        let (oid_parent, oid_subids, end_span) = (oid.parent, oid.subids, oid.end_span);

        self.module.objects.insert(
            name.clone(),
            MibObject {
                name,
                object_type: "OBJECT-IDENTITY".to_owned(),
                status,
                description,
                reference,
                oid_parent,
                oid_subids,
                span: Span {
                    start: start_span,
                    end: end_span,
                },
                ..Default::default()
            },
        );
        Ok(())
    }

    fn parse_object_type(&mut self, name: String, start_span: u32) -> Result<(), TrishulError> {
        let mut obj = MibObject {
            name: name.clone(),
            object_type: "OBJECT-TYPE".to_owned(),
            ..Default::default()
        };

        let first_pending = self.pending_empty_defaults.len();
        let mut ambiguous_default = false;
        while !self.at_eof() && !self.check_kind(TokenKind::Assign) {
            if self.eat_keyword(Keyword::Syntax) {
                if obj.syntax.is_some() {
                    ambiguous_default = true;
                    self.revoke_empty_defaults(first_pending)?;
                }
                let parsed = self.parse_type_expr(&name)?;
                obj.syntax = Some(parsed.syntax_text);
                obj.constraints = parsed.constraints;
                obj.enums = parsed.enums;
            } else if self.eat_keyword(Keyword::Units) {
                obj.units = Some(self.expect_string()?);
            } else if self.eat_keyword(Keyword::MaxAccess) || self.eat_keyword(Keyword::Access) {
                let (_, acc) = self.expect_ident()?;
                obj.max_access = Some(acc);
            } else if self.eat_keyword(Keyword::Status) {
                let (_, st) = self.expect_ident()?;
                obj.status = Some(st);
            } else if self.eat_keyword(Keyword::Description) {
                obj.description = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Reference) {
                obj.reference = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Index) {
                obj.index = self.parse_index_clause(&name)?;
            } else if self.eat_keyword(Keyword::Augments) {
                self.expect_kind(TokenKind::LBrace, "{")?;
                let (_, target) = self.expect_ident()?;
                self.module.referenced_symbols.insert(target.clone());
                obj.augments = Some(target);
                self.expect_kind(TokenKind::RBrace, "}")?;
            } else if self.eat_keyword(Keyword::Defval) {
                if obj.defval.is_some() {
                    ambiguous_default = true;
                    self.revoke_empty_defaults(first_pending)?;
                }
                obj.defval = Some(self.parse_object_default(&obj, ambiguous_default)?);
            } else {
                return Err(self.error_here(
                    &[
                        "SYNTAX",
                        "UNITS",
                        "MAX-ACCESS",
                        "ACCESS",
                        "STATUS",
                        "DESCRIPTION",
                        "REFERENCE",
                        "INDEX",
                        "AUGMENTS",
                        "DEFVAL",
                        "::=",
                    ],
                    None,
                ));
            }
        }

        self.expect_kind(TokenKind::Assign, "::=")?;
        let oid = self.parse_oid_value()?;
        let (oid_parent, oid_subids, end_span) = (oid.parent, oid.subids, oid.end_span);
        obj.oid_parent = oid_parent;
        obj.oid_subids = oid_subids;
        obj.span = Span {
            start: start_span,
            end: end_span,
        };

        self.module.objects.insert(name, obj);
        Ok(())
    }

    fn parse_notification_type(
        &mut self,
        name: String,
        start_span: u32,
    ) -> Result<(), TrishulError> {
        let mut obj = MibObject {
            name: name.clone(),
            object_type: "NOTIFICATION-TYPE".to_owned(),
            nodetype: Some("notification".to_owned()),
            ..Default::default()
        };

        while !self.at_eof() && !self.check_kind(TokenKind::Assign) {
            if self.eat_keyword(Keyword::Objects) {
                obj.members = self.parse_brace_list("OBJECTS", true)?;
            } else if self.eat_keyword(Keyword::Status) {
                let (_, st) = self.expect_ident()?;
                obj.status = Some(st);
            } else if self.eat_keyword(Keyword::Description) {
                obj.description = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Reference) {
                obj.reference = self.expect_text_string()?;
            } else {
                return Err(self.error_here(
                    &["OBJECTS", "STATUS", "DESCRIPTION", "REFERENCE", "::="],
                    None,
                ));
            }
        }

        self.expect_kind(TokenKind::Assign, "::=")?;
        let oid = self.parse_oid_value()?;
        let (oid_parent, oid_subids, end_span) = (oid.parent, oid.subids, oid.end_span);
        obj.oid_parent = oid_parent;
        obj.oid_subids = oid_subids;
        obj.span = Span {
            start: start_span,
            end: end_span,
        };

        self.module.notifications.insert(name, obj);
        Ok(())
    }

    fn parse_trap_type(&mut self, name: String, start_span: u32) -> Result<(), TrishulError> {
        let mut obj = MibObject {
            name: name.clone(),
            object_type: "TRAP-TYPE".to_owned(),
            nodetype: Some("notification".to_owned()),
            ..Default::default()
        };

        while !self.at_eof() && !self.check_kind(TokenKind::Assign) {
            if self.eat_keyword(Keyword::Enterprise) {
                let (_, ent) = self.expect_ident()?;
                self.module.referenced_symbols.insert(ent.clone());
                obj.enterprise = Some(ent);
            } else if self.eat_keyword(Keyword::Variables) {
                obj.members = self.parse_ident_brace_list("VARIABLES")?;
            } else if self.eat_keyword(Keyword::Description) {
                obj.description = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Reference) {
                obj.reference = self.expect_text_string()?;
            } else {
                return Err(self.error_here(
                    &["ENTERPRISE", "VARIABLES", "DESCRIPTION", "REFERENCE", "::="],
                    None,
                ));
            }
        }

        self.expect_kind(TokenKind::Assign, "::=")?;
        let (num_tok, trap_num) = self.expect_u32()?;
        obj.trap_number = Some(trap_num);
        obj.span = Span {
            start: start_span,
            end: num_tok.span.end,
        };

        self.module.notifications.insert(name, obj);
        Ok(())
    }

    fn parse_group(
        &mut self,
        name: String,
        start_span: u32,
        object_type: &str,
        list_kw: Keyword,
    ) -> Result<(), TrishulError> {
        let mut obj = MibObject {
            name: name.clone(),
            object_type: object_type.to_owned(),
            ..Default::default()
        };

        while !self.at_eof() && !self.check_kind(TokenKind::Assign) {
            if self.eat_keyword(list_kw) {
                obj.members =
                    self.parse_brace_list(list_kw.as_str(), list_kw == Keyword::Notifications)?;
            } else if self.eat_keyword(Keyword::Status) {
                let (_, st) = self.expect_ident()?;
                obj.status = Some(st);
            } else if self.eat_keyword(Keyword::Description) {
                obj.description = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Reference) {
                obj.reference = self.expect_text_string()?;
            } else {
                return Err(self.error_here(
                    &[
                        list_kw.as_str(),
                        "STATUS",
                        "DESCRIPTION",
                        "REFERENCE",
                        "::=",
                    ],
                    None,
                ));
            }
        }

        self.expect_kind(TokenKind::Assign, "::=")?;
        let oid = self.parse_oid_value()?;
        let (oid_parent, oid_subids, end_span) = (oid.parent, oid.subids, oid.end_span);
        obj.oid_parent = oid_parent;
        obj.oid_subids = oid_subids;
        obj.span = Span {
            start: start_span,
            end: end_span,
        };

        self.module.objects.insert(name, obj);
        Ok(())
    }

    fn parse_module_compliance(
        &mut self,
        name: String,
        start_span: u32,
    ) -> Result<(), TrishulError> {
        let mut obj = MibObject {
            name: name.clone(),
            object_type: "MODULE-COMPLIANCE".to_owned(),
            ..Default::default()
        };

        while !self.at_eof() && !self.check_kind(TokenKind::Assign) {
            if self.eat_keyword(Keyword::Status) {
                let (_, st) = self.expect_ident()?;
                obj.status = Some(st);
            } else if self.eat_keyword(Keyword::Description) {
                obj.description = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Reference) {
                obj.reference = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Module) {
                // Optional module name (when omitted, refers to the current module).
                if let Some(tok) = self.peek()
                    && tok.kind == TokenKind::Ident
                {
                    let (_, mod_ref) = self.expect_ident()?;
                    self.module.referenced_symbols.insert(mod_ref);
                    if self.check_kind(TokenKind::LBrace) {
                        let _ = self.parse_oid_value()?;
                    }
                }
                self.parse_compliance_module_body()?;
            } else {
                return Err(self.error_here(
                    &["STATUS", "DESCRIPTION", "REFERENCE", "MODULE", "::="],
                    None,
                ));
            }
        }

        self.expect_kind(TokenKind::Assign, "::=")?;
        let oid = self.parse_oid_value()?;
        let (oid_parent, oid_subids, end_span) = (oid.parent, oid.subids, oid.end_span);
        obj.oid_parent = oid_parent;
        obj.oid_subids = oid_subids;
        obj.span = Span {
            start: start_span,
            end: end_span,
        };

        self.module.objects.insert(name, obj);
        Ok(())
    }

    fn parse_compliance_module_body(&mut self) -> Result<(), TrishulError> {
        while !self.at_eof()
            && !self.check_kind(TokenKind::Assign)
            && !self.check_keyword(Keyword::Module)
        {
            if self.eat_keyword(Keyword::MandatoryGroups) {
                let _ = self.parse_ident_brace_list("MANDATORY-GROUPS")?;
            } else if self.eat_keyword(Keyword::Group) {
                let (_, grp) = self.expect_ident()?;
                self.module.referenced_symbols.insert(grp);
                self.expect_keyword(Keyword::Description)?;
                self.skip_string()?;
            } else if self.eat_keyword(Keyword::Object) {
                let (_, target) = self.expect_ident()?;
                self.module.referenced_symbols.insert(target.clone());
                while !self.at_eof()
                    && !self.check_kind(TokenKind::Assign)
                    && !self.check_keyword(Keyword::Module)
                    && !self.check_keyword(Keyword::Group)
                    && !self.check_keyword(Keyword::Object)
                {
                    if self.eat_keyword(Keyword::Syntax) || self.eat_keyword(Keyword::WriteSyntax) {
                        let _ = self.parse_type_expr(&target)?;
                    } else if self.eat_keyword(Keyword::MinAccess) {
                        let (_, _) = self.expect_ident()?;
                    } else if self.eat_keyword(Keyword::Description) {
                        self.skip_string()?;
                        break;
                    } else {
                        return Err(self.error_here(
                            &["SYNTAX", "WRITE-SYNTAX", "MIN-ACCESS", "DESCRIPTION"],
                            None,
                        ));
                    }
                }
            } else {
                return Err(self.error_here(
                    &["MANDATORY-GROUPS", "GROUP", "OBJECT", "MODULE", "::="],
                    None,
                ));
            }
        }
        Ok(())
    }

    fn parse_agent_capabilities(
        &mut self,
        name: String,
        start_span: u32,
    ) -> Result<(), TrishulError> {
        let mut obj = MibObject {
            name: name.clone(),
            object_type: "AGENT-CAPABILITIES".to_owned(),
            ..Default::default()
        };

        while !self.at_eof() && !self.check_kind(TokenKind::Assign) {
            if self.eat_keyword(Keyword::ProductRelease) {
                self.skip_string()?;
            } else if self.eat_keyword(Keyword::Status) {
                let (_, st) = self.expect_ident()?;
                obj.status = Some(st);
            } else if self.eat_keyword(Keyword::Description) {
                obj.description = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Reference) {
                obj.reference = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Supports) {
                let (_, mod_ref) = self.expect_ident()?;
                self.module.referenced_symbols.insert(mod_ref);
                self.expect_keyword(Keyword::Includes)?;
                let _ = self.parse_ident_brace_list("INCLUDES")?;
                while self.eat_keyword(Keyword::Variation) {
                    self.parse_agent_variation()?;
                }
            } else {
                return Err(self.error_here(
                    &[
                        "PRODUCT-RELEASE",
                        "STATUS",
                        "DESCRIPTION",
                        "REFERENCE",
                        "SUPPORTS",
                        "::=",
                    ],
                    None,
                ));
            }
        }

        self.expect_kind(TokenKind::Assign, "::=")?;
        let oid = self.parse_oid_value()?;
        let (oid_parent, oid_subids, end_span) = (oid.parent, oid.subids, oid.end_span);
        obj.oid_parent = oid_parent;
        obj.oid_subids = oid_subids;
        obj.span = Span {
            start: start_span,
            end: end_span,
        };

        self.module.objects.insert(name, obj);
        Ok(())
    }

    fn parse_agent_variation(&mut self) -> Result<(), TrishulError> {
        let (_, target) = self.expect_ident()?;
        self.module.referenced_symbols.insert(target.clone());
        while !self.at_eof()
            && !self.check_kind(TokenKind::Assign)
            && !self.check_keyword(Keyword::Supports)
            && !self.check_keyword(Keyword::Variation)
        {
            if self.eat_keyword(Keyword::Syntax) || self.eat_keyword(Keyword::WriteSyntax) {
                let _ = self.parse_type_expr(&target)?;
            } else if self.eat_keyword(Keyword::Access) {
                let (_, _) = self.expect_ident()?;
            } else if self.eat_keyword(Keyword::CreationRequires) {
                let _ = self.parse_ident_brace_list("CREATION-REQUIRES")?;
            } else if self.eat_keyword(Keyword::Defval) {
                let _ = self.parse_defval()?;
            } else if self.eat_keyword(Keyword::Description) {
                self.skip_string()?;
                break;
            } else {
                return Err(self.error_here(
                    &[
                        "SYNTAX",
                        "WRITE-SYNTAX",
                        "ACCESS",
                        "CREATION-REQUIRES",
                        "DEFVAL",
                        "DESCRIPTION",
                    ],
                    None,
                ));
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Type Assignments & TEXTUAL-CONVENTION
    // -------------------------------------------------------------------------

    fn parse_type_or_value_assignment(
        &mut self,
        name: String,
        start_span: u32,
    ) -> Result<(), TrishulError> {
        if self.eat_keyword(Keyword::TextualConvention) {
            return self.parse_textual_convention(name, start_span);
        }
        if self.check_keyword(Keyword::Sequence)
            && self.peek_n(1).is_some_and(|t| t.kind == TokenKind::LBrace)
        {
            return self.parse_sequence_or_choice(name, start_span, "SEQUENCE");
        }
        if self.check_keyword(Keyword::Choice)
            && self.peek_n(1).is_some_and(|t| t.kind == TokenKind::LBrace)
        {
            return self.parse_sequence_or_choice(name, start_span, "CHOICE");
        }

        let parsed = self.parse_type_expr(&name)?;
        let end_span = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map_or(start_span, |t| t.span.end);
        self.module.types.insert(
            name.clone(),
            MibType {
                name,
                base_type: parsed.base_type,
                constraints: parsed.constraints,
                enums: parsed.enums,
                is_textual_convention: false,
                span: Span {
                    start: start_span,
                    end: end_span,
                },
                ..Default::default()
            },
        );
        Ok(())
    }

    fn parse_textual_convention(
        &mut self,
        name: String,
        start_span: u32,
    ) -> Result<(), TrishulError> {
        let mut tc = MibType {
            name: name.clone(),
            is_textual_convention: true,
            ..Default::default()
        };
        let mut saw_syntax = false;

        while !self.at_eof() {
            if self.eat_keyword(Keyword::DisplayHint) {
                tc.display_hint = Some(self.expect_string()?);
            } else if self.eat_keyword(Keyword::Status) {
                let (_, st) = self.expect_ident()?;
                tc.status = Some(st);
            } else if self.eat_keyword(Keyword::Description) {
                tc.description = self.expect_text_string()?;
            } else if self.eat_keyword(Keyword::Reference) {
                self.skip_string()?;
            } else if self.eat_keyword(Keyword::Syntax) {
                let parsed = self.parse_type_expr(&name)?;
                tc.base_type = parsed.base_type;
                tc.constraints = parsed.constraints;
                tc.enums = parsed.enums;
                saw_syntax = true;
                break;
            } else {
                return Err(self.error_here(
                    &[
                        "DISPLAY-HINT",
                        "STATUS",
                        "DESCRIPTION",
                        "REFERENCE",
                        "SYNTAX",
                    ],
                    None,
                ));
            }
        }

        if !saw_syntax {
            return Err(self.error_here(
                &["SYNTAX"],
                Some("TEXTUAL-CONVENTION requires a SYNTAX clause".to_owned()),
            ));
        }

        let end_span = self
            .tokens
            .get(self.pos.saturating_sub(1))
            .map_or(start_span, |t| t.span.end);
        tc.span = Span {
            start: start_span,
            end: end_span,
        };
        self.module.types.insert(name, tc);
        Ok(())
    }

    fn parse_sequence_or_choice(
        &mut self,
        name: String,
        start_span: u32,
        kind_name: &str,
    ) -> Result<(), TrishulError> {
        self.with_depth(|p| {
            p.advance(); // SEQUENCE or CHOICE
            p.expect_kind(TokenKind::LBrace, "{")?;
            while !p.at_eof() && !p.check_kind(TokenKind::RBrace) {
                let (_, _field_name) = p.expect_symbol_name()?;
                let _ = p.parse_type_expr(&name)?;
                if !p.handle_comma_or_rbrace(kind_name)? {
                    break;
                }
            }
            let rbrace = p.expect_kind(TokenKind::RBrace, "}")?;
            p.module.types.insert(
                name.clone(),
                MibType {
                    name,
                    base_type: Some(kind_name.to_owned()),
                    is_textual_convention: false,
                    span: Span {
                        start: start_span,
                        end: rbrace.span.end,
                    },
                    ..Default::default()
                },
            );
            Ok(())
        })
    }

    // -------------------------------------------------------------------------
    // Type Expressions, Constraints & Enums
    // -------------------------------------------------------------------------

    fn parse_type_expr(&mut self, owner: &str) -> Result<ParsedTypeExpr, TrishulError> {
        self.with_depth(|p| {
            // Optional ASN.1 tag `[APPLICATION 0] IMPLICIT|EXPLICIT`
            if p.eat_kind(TokenKind::LBracket) {
                while !p.at_eof() && !p.check_kind(TokenKind::RBracket) {
                    p.advance();
                }
                p.expect_kind(TokenKind::RBracket, "]")?;
                if let Some(tok) = p.peek()
                    && matches!(tok.as_bytes(), b"IMPLICIT" | b"EXPLICIT")
                {
                    p.advance();
                }
            }

            let Some(tok) = p.peek().copied() else {
                return Err(p.error_here(&["SYNTAX type"], None));
            };

            let mut enums = BTreeMap::new();
            let mut constraints = Vec::new();
            let base_type_str = match tok.kind {
                TokenKind::Keyword(Keyword::Octet) => {
                    p.advance();
                    p.expect_keyword(Keyword::StringKw)?;
                    "OCTET STRING".to_owned()
                }
                TokenKind::Keyword(Keyword::Object) => {
                    p.advance();
                    p.expect_keyword(Keyword::Identifier)?;
                    "OBJECT IDENTIFIER".to_owned()
                }
                TokenKind::Keyword(Keyword::Sequence) => {
                    p.advance();
                    if p.eat_keyword(Keyword::Of) {
                        let (_, item_type) = p.expect_ident()?;
                        p.module.referenced_symbols.insert(item_type.clone());
                        format!("SEQUENCE OF {item_type}")
                    } else if p.check_kind(TokenKind::LBrace) {
                        // Inline anonymous SEQUENCE { ... }
                        p.expect_kind(TokenKind::LBrace, "{")?;
                        while !p.at_eof() && !p.check_kind(TokenKind::RBrace) {
                            let (_, _) = p.expect_symbol_name()?;
                            let _ = p.parse_type_expr(owner)?;
                            if !p.handle_comma_or_rbrace("SEQUENCE")? {
                                break;
                            }
                        }
                        p.expect_kind(TokenKind::RBrace, "}")?;
                        "SEQUENCE".to_owned()
                    } else {
                        "SEQUENCE".to_owned()
                    }
                }
                TokenKind::Keyword(kw) => {
                    p.advance();
                    let s = kw.as_str().to_owned();
                    if matches!(
                        kw,
                        Keyword::Integer32
                            | Keyword::Unsigned32
                            | Keyword::Counter32
                            | Keyword::Counter64
                            | Keyword::Gauge32
                            | Keyword::TimeTicks
                            | Keyword::IpAddress
                            | Keyword::Opaque
                            | Keyword::Counter
                            | Keyword::Gauge
                            | Keyword::NetworkAddress
                    ) {
                        p.module.referenced_symbols.insert(s.clone());
                    }
                    s
                }
                TokenKind::Ident => {
                    let (_, ident) = p.expect_ident()?;
                    p.module.referenced_symbols.insert(ident.clone());
                    ident
                }
                _ => {
                    return Err(p.error_at_token(&tok, &["type name"], None));
                }
            };

            // Optional `{ enum(1), ... }`
            if p.check_kind(TokenKind::LBrace) {
                enums = p.parse_enum_list(owner)?;
            }

            // Optional constraints `( ... )` or `SIZE ( ... )`
            while p.check_kind(TokenKind::LParen) || p.check_keyword(Keyword::Size) {
                let c = p.parse_constraint()?;
                constraints.push(c);
            }

            Ok(ParsedTypeExpr {
                syntax_text: base_type_str.clone(),
                base_type: Some(base_type_str),
                constraints,
                enums,
            })
        })
    }

    fn parse_enum_list(&mut self, owner: &str) -> Result<BTreeMap<String, i64>, TrishulError> {
        self.expect_kind(TokenKind::LBrace, "{")?;
        let mut enums = BTreeMap::new();
        while !self.at_eof() && !self.check_kind(TokenKind::RBrace) {
            let (label_tok, label) = self.expect_symbol_name()?;
            self.check_lowercase_enum(&label_tok, &label)?;
            self.expect_kind(TokenKind::LParen, "(")?;
            let (_, val) = self.expect_i64()?;
            self.expect_kind(TokenKind::RParen, ")")?;
            if let Some(first_value) = enums.insert(label.clone(), val) {
                self.module.duplicate_enum_labels.push(DuplicateEnumLabel {
                    owner: owner.to_owned(),
                    label,
                    first_value,
                    duplicate_value: val,
                    span: Some(label_tok.span),
                });
            }
            if !self.handle_comma_or_rbrace("enum/BITS list")? {
                break;
            }
        }
        self.expect_kind(TokenKind::RBrace, "}")?;
        Ok(enums)
    }

    fn parse_constraint(&mut self) -> Result<Constraint, TrishulError> {
        self.with_depth(|p| {
            if p.eat_keyword(Keyword::Size) {
                p.expect_kind(TokenKind::LParen, "(")?;
                let ranges = p.parse_range_union()?;
                p.expect_kind(TokenKind::RParen, ")")?;
                return Ok(Constraint {
                    kind: "size".to_owned(),
                    data: json!(ranges),
                });
            }

            p.expect_kind(TokenKind::LParen, "(")?;
            if p.eat_keyword(Keyword::Size) {
                p.expect_kind(TokenKind::LParen, "(")?;
                let ranges = p.parse_range_union()?;
                p.expect_kind(TokenKind::RParen, ")")?;
                p.expect_kind(TokenKind::RParen, ")")?;
                return Ok(Constraint {
                    kind: "size".to_owned(),
                    data: json!(ranges),
                });
            }

            if p.check_kind(TokenKind::LParen) {
                let inner = p.parse_constraint()?;
                p.expect_kind(TokenKind::RParen, ")")?;
                return Ok(inner);
            }

            let ranges = p.parse_range_union()?;
            p.expect_kind(TokenKind::RParen, ")")?;
            Ok(Constraint {
                kind: "range".to_owned(),
                data: json!(ranges),
            })
        })
    }

    fn parse_range_union(&mut self) -> Result<Vec<serde_json::Value>, TrishulError> {
        let mut items = Vec::new();
        loop {
            let start = self.parse_range_bound()?;
            if self.eat_kind(TokenKind::DotDot) {
                let end = self.parse_range_bound()?;
                items.push(json!([start, end]));
            } else {
                items.push(start);
            }
            if !self.eat_kind(TokenKind::Pipe) {
                break;
            }
        }
        Ok(items)
    }

    fn parse_range_bound(&mut self) -> Result<serde_json::Value, TrishulError> {
        if let Some(tok) = self.peek().copied() {
            match tok.kind {
                TokenKind::Number => {
                    self.advance();
                    if let Some(v) = tok.parse_i64() {
                        return Ok(json!(v));
                    }
                    if let Some(v) = tok.parse_u64() {
                        return Ok(serde_json::Value::from(v));
                    }
                    return Err(self.error_at_token(&tok, &["64-bit integer"], None));
                }
                TokenKind::CHexLiteral => {
                    let raw_text = tok.as_str_lossy().into_owned();
                    match self.mode {
                        CompileMode::Strict => {
                            return Err(self.error_at_token(
                                &tok,
                                &["integer", "MIN", "MAX"],
                                Some(hint_permissive_c_hex(&raw_text)),
                            ));
                        }
                        CompileMode::Permissive => {
                            self.advance();
                            let Some(val_u64) = tok.parse_c_hex_u64() else {
                                return Err(self.error_at_token(
                                    &tok,
                                    &["64-bit hexadecimal integer"],
                                    None,
                                ));
                            };
                            self.record_warning(
                                &tok,
                                format!(
                                    "C-style hexadecimal literal '{raw_text}' used as range bound"
                                ),
                            );
                            if let Ok(val_i64) = i64::try_from(val_u64) {
                                return Ok(json!(val_i64));
                            }
                            return Ok(serde_json::Value::from(val_u64));
                        }
                    }
                }
                TokenKind::HexString | TokenKind::BinString => {
                    self.advance();
                    let s = self.check_radix_literal(&tok)?;
                    return Ok(json!(s));
                }
                TokenKind::Ident => {
                    let (_, ident) = self.expect_ident()?;
                    return Ok(json!(ident));
                }
                _ => {}
            }
        }
        Err(self.error_here(&["integer", "MIN", "MAX"], None))
    }

    // -------------------------------------------------------------------------
    // INDEX, DEFVAL, OID Values, Helpers
    // -------------------------------------------------------------------------

    fn parse_index_clause(&mut self, owner: &str) -> Result<Vec<IndexItem>, TrishulError> {
        self.expect_kind(TokenKind::LBrace, "{")?;
        let mut items = Vec::new();
        while !self.at_eof() && !self.check_kind(TokenKind::RBrace) {
            let implied = self.eat_keyword(Keyword::Implied);
            let is_builtin_type = self.peek().is_some_and(|tok| {
                Self::is_type_start(tok)
                    || (tok.kind == TokenKind::Keyword(Keyword::Object)
                        && self.peek_n(1).is_some_and(|next| {
                            next.kind == TokenKind::Keyword(Keyword::Identifier)
                        }))
            });
            let object = if is_builtin_type {
                let parsed = self.parse_type_expr(owner)?;
                parsed.syntax_text
            } else {
                let (_, object) = self.expect_symbol_name()?;
                self.module.referenced_symbols.insert(object.clone());
                object
            };
            items.push(IndexItem { object, implied });
            if !self.handle_comma_or_rbrace("INDEX")? {
                break;
            }
        }
        self.expect_kind(TokenKind::RBrace, "}")?;
        Ok(items)
    }

    fn parse_ident_brace_list(&mut self, context: &str) -> Result<Vec<String>, TrishulError> {
        self.parse_brace_list(context, false)
    }

    fn parse_brace_list(
        &mut self,
        context: &str,
        notification_refs: bool,
    ) -> Result<Vec<String>, TrishulError> {
        self.expect_kind(TokenKind::LBrace, "{")?;
        // RFC 2578 / RFC 2580: an optional OBJECTS clause may be absent,
        // but a present notification-reference list cannot be empty.
        if notification_refs && self.check_kind(TokenKind::RBrace) {
            return Err(self.error_here(&["notification member descriptor"], None));
        }
        let mut items = Vec::new();
        while !self.at_eof() && !self.check_kind(TokenKind::RBrace) {
            let (tok, sym) = self.expect_symbol_name()?;
            if notification_refs {
                self.check_notification_descriptor(&tok, &sym)?;
            }
            self.module.referenced_symbols.insert(sym.clone());
            items.push(sym);
            if !self.handle_comma_or_rbrace(context)? {
                break;
            }
        }
        self.expect_kind(TokenKind::RBrace, "}")?;
        Ok(items)
    }

    fn parse_defval(&mut self) -> Result<String, TrishulError> {
        self.expect_kind(TokenKind::LBrace, "{")?;
        let raw = self.parse_defval_inner()?;
        self.expect_kind(TokenKind::RBrace, "}")?;
        Ok(raw)
    }

    fn parse_defval_inner(&mut self) -> Result<String, TrishulError> {
        self.with_depth(|p| {
            let mut parts = Vec::new();
            while !p.at_eof() && !p.check_kind(TokenKind::RBrace) {
                let Some(tok) = p.peek().copied() else {
                    break;
                };
                match tok.kind {
                    TokenKind::LBrace => {
                        p.advance();
                        let inner = p.parse_defval_inner()?;
                        p.expect_kind(TokenKind::RBrace, "}")?;
                        parts.push(format!("{{ {inner} }}"));
                    }
                    TokenKind::HexString | TokenKind::BinString => {
                        p.advance();
                        let s = p.check_radix_literal(&tok)?;
                        parts.push(s);
                    }
                    TokenKind::Ident => {
                        let (_, ident) = p.expect_ident()?;
                        p.module.referenced_symbols.insert(ident.clone());
                        parts.push(ident);
                    }
                    _ => {
                        p.advance();
                        parts.push(tok.as_str_lossy().into_owned());
                    }
                }
            }
            Ok(parts.join(" "))
        })
    }

    fn parse_oid_value(&mut self) -> Result<ParsedOid, TrishulError> {
        self.with_depth(|p| {
            p.expect_kind(TokenKind::LBrace, "{")?;
            let mut oid_parent: Option<String> = None;
            let mut oid_subids: Vec<u32> = Vec::new();
            let mut first = true;

            while !p.at_eof() && !p.check_kind(TokenKind::RBrace) {
                let Some(tok) = p.peek().copied() else {
                    break;
                };
                match tok.kind {
                    TokenKind::Number => {
                        let (_, subid) = p.expect_u32()?;
                        oid_subids.push(subid);
                    }
                    TokenKind::Ident | TokenKind::Keyword(_) => {
                        let (_, ident) = p.expect_symbol_name()?;
                        if p.eat_kind(TokenKind::LParen) {
                            let (_, subid) = p.expect_u32()?;
                            p.expect_kind(TokenKind::RParen, ")")?;
                            if first && oid_parent.is_none() && oid_subids.is_empty() {
                                p.module.referenced_symbols.insert(ident);
                            }
                            oid_subids.push(subid);
                        } else if first && oid_parent.is_none() && oid_subids.is_empty() {
                            oid_parent = Some(ident.clone());
                            p.module.referenced_symbols.insert(ident);
                        } else {
                            return Err(p.error_at_token(&tok, &["integer sub-identifier"], None));
                        }
                    }
                    _ => {
                        return Err(p.error_at_token(
                            &tok,
                            &["OID component (identifier or integer)", "}"],
                            None,
                        ));
                    }
                }
                first = false;
            }

            let rbrace = p.expect_kind(TokenKind::RBrace, "}")?;
            Ok(ParsedOid {
                parent: oid_parent,
                subids: oid_subids,
                end_span: rbrace.span.end,
            })
        })
    }

    fn skip_value(&mut self) -> Result<(), TrishulError> {
        if self.check_kind(TokenKind::LBrace) {
            let _ = self.parse_oid_value()?;
        } else if let Some(tok) = self.peek().copied() {
            if matches!(tok.kind, TokenKind::HexString | TokenKind::BinString) {
                self.advance();
                let _ = self.check_radix_literal(&tok)?;
            } else {
                self.advance();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::model::MibLanguage;

    #[test]
    fn parses_minimal_smiv2_module() {
        let src = r#"
MINIMAL-MIB DEFINITIONS ::= BEGIN
IMPORTS
    MODULE-IDENTITY, OBJECT-TYPE, Integer32, enterprises
        FROM SNMPv2-SMI;

minimalMIB MODULE-IDENTITY
    LAST-UPDATED "202601010000Z"
    ORGANIZATION "Trishul"
    CONTACT-INFO "dev@trishul-dev.com"
    DESCRIPTION "Minimal test MIB"
    ::= { enterprises 99999 }

minimalScalar OBJECT-TYPE
    SYNTAX Integer32 (0..100)
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "A minimal scalar"
    ::= { minimalMIB 1 }
END
"#;
        let module = parse_mib(src, CompileMode::Strict).expect("should parse");
        assert_eq!(module.name, "MINIMAL-MIB");
        assert_eq!(module.language, MibLanguage::SmiV2);
        assert_eq!(module.compile_mode, CompileMode::Strict);
        assert_eq!(module.organization.as_deref(), Some("Trishul"));
        assert!(module.objects.contains_key("minimalMIB"));
        assert!(module.objects.contains_key("minimalScalar"));
        assert_eq!(module.parser_warnings, Vec::<String>::new());
    }

    #[test]
    fn parses_counter64_u64_range_bound_in_strict_mode() {
        let src = "
TEST-C64-MIB DEFINITIONS ::= BEGIN
Counter64 ::=
    [APPLICATION 6]
        IMPLICIT INTEGER (0..18446744073709551615)
END
";
        let module = parse_mib(src, CompileMode::Strict).expect("u64 range bound should parse");
        let c64 = module.types.get("Counter64").expect("Counter64 type");
        assert_eq!(c64.constraints.len(), 1);
        assert_eq!(c64.constraints[0].kind, "range");
        assert_eq!(
            c64.constraints[0].data,
            serde_json::json!([[0, 18_446_744_073_709_551_615_u64]])
        );
        assert_eq!(module.parser_warnings, Vec::<String>::new());
    }

    #[test]
    fn c_style_hex_literal_rejected_in_strict_and_accepted_in_permissive() {
        let src = r#"
TEST-HEX-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, Unsigned32, enterprises
        FROM SNMPv2-SMI;

testObj OBJECT-TYPE
    SYNTAX Unsigned32 (0 .. 0xffffffff)
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "C-style hex upper bound"
    ::= { enterprises 1 }

testU64Hex OBJECT-TYPE
    SYNTAX Counter64 (0 .. 0xffffffffffffffff)
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "C-style 64-bit hex upper bound"
    ::= { enterprises 2 }
END
"#;
        assert!(
            parse_mib(src, CompileMode::Strict).is_err(),
            "strict mode must reject C-style 0x hex literals"
        );

        let module =
            parse_mib(src, CompileMode::Permissive).expect("permissive mode should accept 0x hex");
        let obj = module.objects.get("testObj").expect("testObj");
        assert_eq!(obj.constraints.len(), 1);
        assert_eq!(obj.constraints[0].kind, "range");
        assert_eq!(
            obj.constraints[0].data,
            serde_json::json!([[0, 4_294_967_295_u64]])
        );

        let obj64 = module.objects.get("testU64Hex").expect("testU64Hex");
        assert_eq!(obj64.constraints.len(), 1);
        assert_eq!(
            obj64.constraints[0].data,
            serde_json::json!([[0, 18_446_744_073_709_551_615_u64]])
        );

        assert_eq!(module.parser_warnings.len(), 2);
        assert!(
            module.parser_warnings[0].contains("0xffffffff"),
            "warning should mention 0xffffffff: {:?}",
            module.parser_warnings
        );
    }

    #[test]
    fn skip_texts_elides_descriptions_and_matches_no_texts_json_byte_for_byte() {
        use crate::output::JsonFormatter;

        let src = include_str!("../../tests/fixtures/mibs/IF-MIB.mib");
        let full_mod = parse_mib(src, CompileMode::Strict).expect("IF-MIB should parse");
        let elided_mod = parse_mib_with_options(src, CompileMode::Strict, true)
            .expect("IF-MIB should parse with skip_texts=true");

        assert!(full_mod.description.is_some());
        assert!(full_mod.organization.is_some());
        assert!(full_mod.contactinfo.is_some());

        assert!(elided_mod.description.is_none());
        assert!(elided_mod.organization.is_none());
        assert!(elided_mod.contactinfo.is_none());
        assert_eq!(elided_mod.lastupdated, full_mod.lastupdated);
        assert_eq!(elided_mod.revisions.len(), full_mod.revisions.len());
        assert!(elided_mod.revisions.iter().all(|r| r.description.is_none()));
        assert!(
            elided_mod
                .objects
                .values()
                .all(|o| o.description.is_none() && o.reference.is_none())
        );
        assert!(
            elided_mod
                .notifications
                .values()
                .all(|n| n.description.is_none() && n.reference.is_none())
        );
        assert!(elided_mod.types.values().all(|t| t.description.is_none()));

        let formatter = JsonFormatter::new(false, true);
        let json_from_full = formatter.format(&full_mod).expect("format full");
        let json_from_elided = formatter.format(&elided_mod).expect("format elided");
        assert_eq!(
            json_from_full, json_from_elided,
            "skip_texts=true must produce byte-for-byte identical --no-texts JSON output"
        );
    }

    #[test]
    fn parses_named_number_oid_root_and_resolves() {
        use crate::model::ClosureContext;
        use crate::resolver::resolve_oids;

        let src = r"
ROOT-ARC-MIB DEFINITIONS ::= BEGIN
myDod OBJECT IDENTIFIER ::= { iso(1) org(3) dod(6) 1 }
myItuT OBJECT IDENTIFIER ::= { itu-t(0) 0 1 }
END
";
        let module = parse_mib(src, CompileMode::Strict).expect("ROOT-ARC-MIB should parse");
        let my_dod = module.objects.get("myDod").expect("myDod object missing");
        assert_eq!(my_dod.oid_parent, None);
        assert_eq!(my_dod.oid_subids, vec![1, 3, 6, 1]);

        let my_itut = module.objects.get("myItuT").expect("myItuT object missing");
        assert_eq!(my_itut.oid_parent, None);
        assert_eq!(my_itut.oid_subids, vec![0, 0, 1]);

        let mut ctx = ClosureContext::default();
        ctx.modules.insert(module.name.clone(), module);
        resolve_oids(&mut ctx);

        let resolved = ctx.modules.get("ROOT-ARC-MIB").expect("module missing");
        assert_eq!(
            resolved.objects.get("myDod").expect("myDod").oid_path,
            vec![1, 3, 6, 1]
        );
        assert_eq!(
            resolved.objects.get("myItuT").expect("myItuT").oid_path,
            vec![0, 0, 1]
        );
    }

    #[test]
    fn reused_line_index_reports_accurate_parse_error_line() {
        let src = "BAD-LINE-MIB DEFINITIONS ::= BEGIN\n\nfoo OBJECT IDENTIFIER ::= { iso 1\nEND\n";
        let err = parse_mib(src, CompileMode::Strict).expect_err("unclosed OID braces should fail");
        let msg = err.to_string();
        assert!(
            msg.contains("line 4") || msg.contains(":4:"),
            "unexpected error: {msg}"
        );
    }

    #[test]
    fn owned_strip_macros_reports_accurate_parse_error_line() {
        let src = "\
MACRO-LINE-MIB DEFINITIONS ::= BEGIN
MY-MACRO MACRO ::=
BEGIN
    TYPE NOTATION ::= empty
    VALUE NOTATION ::= value(VALUE INTEGER)
END

foo OBJECT IDENTIFIER ::= { iso 1
END
";
        let stripped = strip_macros(src);
        assert!(
            matches!(stripped.cleaned, std::borrow::Cow::Owned(_)),
            "expected strip_macros to return Cow::Owned when MACRO is present"
        );
        let err = parse_mib(src, CompileMode::Strict).expect_err("unclosed OID braces should fail");
        let msg = err.to_string();
        assert!(
            msg.contains("line 9") || msg.contains(":9:"),
            "unexpected error: {msg}"
        );
    }
}
