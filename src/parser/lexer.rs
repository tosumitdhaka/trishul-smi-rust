//! High-speed `&[u8]` lexer for `SMIv1`/`SMIv2` MIB sources.
//!
//! Uses a 256-byte ASCII classification lookup table (`LUT`) and `memchr` /
//! `memchr2` SIMD scanning for `DESCRIPTION "..."` string literals and `--`
//! dual-terminator ASN.1 comments.

use std::borrow::Cow;
use std::fmt::{self, Write as _};

use memchr::{memchr, memchr_iter, memchr2};

use crate::error::TrishulError;
use crate::model::Span;

const CLS_OTHER: u8 = 0;
const CLS_WS: u8 = 1 << 0;
const CLS_ALPHA: u8 = 1 << 1;
const CLS_DIGIT: u8 = 1 << 2;
const CLS_IDENT_MID: u8 = 1 << 3;

/// 256-byte ASCII character classification lookup table.
const LUT: [u8; 256] = {
    let mut table = [CLS_OTHER; 256];
    let mut i = 0usize;
    while i < 256 {
        table[i] = match i {
            9 | 10 | 11 | 12 | 13 | 32 => CLS_WS,
            65..=90 | 97..=122 => CLS_ALPHA,
            48..=57 => CLS_DIGIT,
            45 | 95 => CLS_IDENT_MID,
            _ => CLS_OTHER,
        };
        i += 1;
    }
    table
};

#[inline]
const fn is_ws(b: u8) -> bool {
    LUT[b as usize] & CLS_WS != 0
}

#[inline]
const fn is_alpha(b: u8) -> bool {
    LUT[b as usize] & CLS_ALPHA != 0
}

#[inline]
const fn is_digit(b: u8) -> bool {
    LUT[b as usize] & CLS_DIGIT != 0
}

#[inline]
const fn is_ident_cont_non_hyphen(b: u8) -> bool {
    LUT[b as usize] & (CLS_ALPHA | CLS_DIGIT) != 0 || b == b'_'
}

#[inline]
fn to_u32_sat(val: usize) -> u32 {
    u32::try_from(val).unwrap_or(u32::MAX)
}

/// Decodes a byte slice as UTF-8, falling back losslessly to Latin-1 (`ISO-8859-1`).
#[must_use]
pub fn decode_bytes_lossy(bytes: &[u8]) -> Cow<'_, str> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        Cow::Borrowed(s)
    } else {
        let mut out = String::with_capacity(bytes.len());
        for &b in bytes {
            out.push(char::from(b));
        }
        Cow::Owned(out)
    }
}

/// Precomputed line-start byte offsets for O(log L) `(line, column)` lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineIndex {
    line_starts: Vec<u32>,
}

impl LineIndex {
    /// Builds a `LineIndex` from a raw MIB byte buffer using `memchr`.
    #[must_use]
    pub fn new(src: &[u8]) -> Self {
        let mut line_starts = vec![0];
        for pos in memchr_iter(b'\n', src) {
            line_starts.push(to_u32_sat(pos.saturating_add(1)));
        }
        Self { line_starts }
    }

    /// Resolves a byte offset to a 1-based `(line, column)` pair.
    #[must_use]
    pub fn line_col(&self, offset: u32) -> (usize, usize) {
        let idx = self.line_starts.partition_point(|&start| start <= offset);
        let line = idx.max(1);
        let line_start = self
            .line_starts
            .get(line.saturating_sub(1))
            .copied()
            .unwrap_or(0);
        let col = offset.saturating_sub(line_start).saturating_add(1) as usize;
        (line, col)
    }

    /// Returns the total number of lines indexed.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }

    /// Extracts a 3-line contextual source excerpt centered on 1-based `line`.
    #[must_use]
    pub fn excerpt(&self, src: &[u8], line: usize) -> String {
        if src.is_empty() || self.line_starts.is_empty() {
            return String::new();
        }
        let target_idx = line.saturating_sub(1).min(self.line_starts.len() - 1);
        let start_idx = target_idx.saturating_sub(1);
        let end_idx = (target_idx + 1).min(self.line_starts.len() - 1);

        let mut out = String::new();
        for idx in start_idx..=end_idx {
            let line_start = self.line_starts.get(idx).copied().unwrap_or(0) as usize;
            let line_end = self
                .line_starts
                .get(idx + 1)
                .map_or(src.len(), |&next| (next as usize).saturating_sub(1));
            let slice = src
                .get(line_start..line_end.min(src.len()))
                .unwrap_or_default();
            let trimmed = slice.strip_suffix(b"\r").unwrap_or(slice);
            if !out.is_empty() {
                out.push('\n');
            }
            let _ = write!(out, "{:>4} | {}", idx + 1, decode_bytes_lossy(trimmed));
        }
        out
    }
}

/// Recognized `SMIv1`/`SMIv2` keywords.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Keyword {
    /// `DEFINITIONS`
    Definitions,
    /// `BEGIN`
    Begin,
    /// `END`
    End,
    /// `EXPORTS`
    Exports,
    /// `IMPORTS`
    Imports,
    /// `FROM`
    From,
    /// `MACRO`
    Macro,
    /// `MODULE-IDENTITY`
    ModuleIdentity,
    /// `OBJECT-IDENTITY`
    ObjectIdentity,
    /// `OBJECT-TYPE`
    ObjectType,
    /// `NOTIFICATION-TYPE`
    NotificationType,
    /// `TRAP-TYPE`
    TrapType,
    /// `TEXTUAL-CONVENTION`
    TextualConvention,
    /// `OBJECT-GROUP`
    ObjectGroup,
    /// `NOTIFICATION-GROUP`
    NotificationGroup,
    /// `MODULE-COMPLIANCE`
    ModuleCompliance,
    /// `AGENT-CAPABILITIES`
    AgentCapabilities,
    /// `OBJECT`
    Object,
    /// `IDENTIFIER`
    Identifier,
    /// `SEQUENCE`
    Sequence,
    /// `CHOICE`
    Choice,
    /// `OF`
    Of,
    /// `SYNTAX`
    Syntax,
    /// `MAX-ACCESS`
    MaxAccess,
    /// `ACCESS`
    Access,
    /// `MIN-ACCESS`
    MinAccess,
    /// `STATUS`
    Status,
    /// `DESCRIPTION`
    Description,
    /// `REFERENCE`
    Reference,
    /// `UNITS`
    Units,
    /// `DISPLAY-HINT`
    DisplayHint,
    /// `INDEX`
    Index,
    /// `IMPLIED`
    Implied,
    /// `AUGMENTS`
    Augments,
    /// `DEFVAL`
    Defval,
    /// `OBJECTS`
    Objects,
    /// `NOTIFICATIONS`
    Notifications,
    /// `ENTERPRISE`
    Enterprise,
    /// `VARIABLES`
    Variables,
    /// `REVISION`
    Revision,
    /// `LAST-UPDATED`
    LastUpdated,
    /// `ORGANIZATION`
    Organization,
    /// `CONTACT-INFO`
    ContactInfo,
    /// `SIZE`
    Size,
    /// `MODULE`
    Module,
    /// `MANDATORY-GROUPS`
    MandatoryGroups,
    /// `GROUP`
    Group,
    /// `WRITE-SYNTAX`
    WriteSyntax,
    /// `CREATION-REQUIRES`
    CreationRequires,
    /// `SUPPORTS`
    Supports,
    /// `INCLUDES`
    Includes,
    /// `VARIATION`
    Variation,
    /// `PRODUCT-RELEASE`
    ProductRelease,
    /// `INTEGER`
    Integer,
    /// `Integer32`
    Integer32,
    /// `Unsigned32`
    Unsigned32,
    /// `Counter32`
    Counter32,
    /// `Counter64`
    Counter64,
    /// `Gauge32`
    Gauge32,
    /// `TimeTicks`
    TimeTicks,
    /// `IpAddress`
    IpAddress,
    /// `Opaque`
    Opaque,
    /// `BITS`
    Bits,
    /// `OCTET`
    Octet,
    /// `STRING`
    StringKw,
    /// `Counter`
    Counter,
    /// `Gauge`
    Gauge,
    /// `NetworkAddress`
    NetworkAddress,
}

impl Keyword {
    /// Matches a byte slice against known `SMIv1`/`SMIv2` keywords.
    #[must_use]
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        match bytes {
            b"DEFINITIONS" => Some(Self::Definitions),
            b"BEGIN" => Some(Self::Begin),
            b"END" => Some(Self::End),
            b"EXPORTS" => Some(Self::Exports),
            b"IMPORTS" => Some(Self::Imports),
            b"FROM" => Some(Self::From),
            b"MACRO" => Some(Self::Macro),
            b"MODULE-IDENTITY" => Some(Self::ModuleIdentity),
            b"OBJECT-IDENTITY" => Some(Self::ObjectIdentity),
            b"OBJECT-TYPE" => Some(Self::ObjectType),
            b"NOTIFICATION-TYPE" => Some(Self::NotificationType),
            b"TRAP-TYPE" => Some(Self::TrapType),
            b"TEXTUAL-CONVENTION" => Some(Self::TextualConvention),
            b"OBJECT-GROUP" => Some(Self::ObjectGroup),
            b"NOTIFICATION-GROUP" => Some(Self::NotificationGroup),
            b"MODULE-COMPLIANCE" => Some(Self::ModuleCompliance),
            b"AGENT-CAPABILITIES" => Some(Self::AgentCapabilities),
            b"OBJECT" => Some(Self::Object),
            b"IDENTIFIER" => Some(Self::Identifier),
            b"SEQUENCE" => Some(Self::Sequence),
            b"CHOICE" => Some(Self::Choice),
            b"OF" => Some(Self::Of),
            b"SYNTAX" => Some(Self::Syntax),
            b"MAX-ACCESS" => Some(Self::MaxAccess),
            b"ACCESS" => Some(Self::Access),
            b"MIN-ACCESS" => Some(Self::MinAccess),
            b"STATUS" => Some(Self::Status),
            b"DESCRIPTION" => Some(Self::Description),
            b"REFERENCE" => Some(Self::Reference),
            b"UNITS" => Some(Self::Units),
            b"DISPLAY-HINT" => Some(Self::DisplayHint),
            b"INDEX" => Some(Self::Index),
            b"IMPLIED" => Some(Self::Implied),
            b"AUGMENTS" => Some(Self::Augments),
            b"DEFVAL" => Some(Self::Defval),
            b"OBJECTS" => Some(Self::Objects),
            b"NOTIFICATIONS" => Some(Self::Notifications),
            b"ENTERPRISE" => Some(Self::Enterprise),
            b"VARIABLES" => Some(Self::Variables),
            b"REVISION" => Some(Self::Revision),
            b"LAST-UPDATED" => Some(Self::LastUpdated),
            b"ORGANIZATION" => Some(Self::Organization),
            b"CONTACT-INFO" => Some(Self::ContactInfo),
            b"SIZE" => Some(Self::Size),
            b"MODULE" => Some(Self::Module),
            b"MANDATORY-GROUPS" => Some(Self::MandatoryGroups),
            b"GROUP" => Some(Self::Group),
            b"WRITE-SYNTAX" => Some(Self::WriteSyntax),
            b"CREATION-REQUIRES" => Some(Self::CreationRequires),
            b"SUPPORTS" => Some(Self::Supports),
            b"INCLUDES" => Some(Self::Includes),
            b"VARIATION" => Some(Self::Variation),
            b"PRODUCT-RELEASE" => Some(Self::ProductRelease),
            b"INTEGER" => Some(Self::Integer),
            b"Integer32" => Some(Self::Integer32),
            b"Unsigned32" => Some(Self::Unsigned32),
            b"Counter32" => Some(Self::Counter32),
            b"Counter64" => Some(Self::Counter64),
            b"Gauge32" => Some(Self::Gauge32),
            b"TimeTicks" => Some(Self::TimeTicks),
            b"IpAddress" => Some(Self::IpAddress),
            b"Opaque" => Some(Self::Opaque),
            b"BITS" => Some(Self::Bits),
            b"OCTET" => Some(Self::Octet),
            b"STRING" => Some(Self::StringKw),
            b"Counter" => Some(Self::Counter),
            b"Gauge" => Some(Self::Gauge),
            b"NetworkAddress" => Some(Self::NetworkAddress),
            _ => None,
        }
    }

    /// Returns the canonical ASCII spelling of the keyword.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Definitions => "DEFINITIONS",
            Self::Begin => "BEGIN",
            Self::End => "END",
            Self::Exports => "EXPORTS",
            Self::Imports => "IMPORTS",
            Self::From => "FROM",
            Self::Macro => "MACRO",
            Self::ModuleIdentity => "MODULE-IDENTITY",
            Self::ObjectIdentity => "OBJECT-IDENTITY",
            Self::ObjectType => "OBJECT-TYPE",
            Self::NotificationType => "NOTIFICATION-TYPE",
            Self::TrapType => "TRAP-TYPE",
            Self::TextualConvention => "TEXTUAL-CONVENTION",
            Self::ObjectGroup => "OBJECT-GROUP",
            Self::NotificationGroup => "NOTIFICATION-GROUP",
            Self::ModuleCompliance => "MODULE-COMPLIANCE",
            Self::AgentCapabilities => "AGENT-CAPABILITIES",
            Self::Object => "OBJECT",
            Self::Identifier => "IDENTIFIER",
            Self::Sequence => "SEQUENCE",
            Self::Choice => "CHOICE",
            Self::Of => "OF",
            Self::Syntax => "SYNTAX",
            Self::MaxAccess => "MAX-ACCESS",
            Self::Access => "ACCESS",
            Self::MinAccess => "MIN-ACCESS",
            Self::Status => "STATUS",
            Self::Description => "DESCRIPTION",
            Self::Reference => "REFERENCE",
            Self::Units => "UNITS",
            Self::DisplayHint => "DISPLAY-HINT",
            Self::Index => "INDEX",
            Self::Implied => "IMPLIED",
            Self::Augments => "AUGMENTS",
            Self::Defval => "DEFVAL",
            Self::Objects => "OBJECTS",
            Self::Notifications => "NOTIFICATIONS",
            Self::Enterprise => "ENTERPRISE",
            Self::Variables => "VARIABLES",
            Self::Revision => "REVISION",
            Self::LastUpdated => "LAST-UPDATED",
            Self::Organization => "ORGANIZATION",
            Self::ContactInfo => "CONTACT-INFO",
            Self::Size => "SIZE",
            Self::Module => "MODULE",
            Self::MandatoryGroups => "MANDATORY-GROUPS",
            Self::Group => "GROUP",
            Self::WriteSyntax => "WRITE-SYNTAX",
            Self::CreationRequires => "CREATION-REQUIRES",
            Self::Supports => "SUPPORTS",
            Self::Includes => "INCLUDES",
            Self::Variation => "VARIATION",
            Self::ProductRelease => "PRODUCT-RELEASE",
            Self::Integer => "INTEGER",
            Self::Integer32 => "Integer32",
            Self::Unsigned32 => "Unsigned32",
            Self::Counter32 => "Counter32",
            Self::Counter64 => "Counter64",
            Self::Gauge32 => "Gauge32",
            Self::TimeTicks => "TimeTicks",
            Self::IpAddress => "IpAddress",
            Self::Opaque => "Opaque",
            Self::Bits => "BITS",
            Self::Octet => "OCTET",
            Self::StringKw => "STRING",
            Self::Counter => "Counter",
            Self::Gauge => "Gauge",
            Self::NetworkAddress => "NetworkAddress",
        }
    }
}

impl fmt::Display for Keyword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Token classification produced by [`Lexer`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// Non-keyword identifier (e.g., `ifEntry`, `mib-2`, `IF-MIB`).
    Ident,
    /// Recognized `SMIv1`/`SMIv2` keyword.
    Keyword(Keyword),
    /// Signed or unsigned integer literal (e.g., `0`, `42`, `-1`).
    Number,
    /// C-style hexadecimal literal (e.g., `0xffffffff`, non-RFC; accepted only in permissive mode).
    CHexLiteral,
    /// Double-quoted string literal (`"..."`).
    StringLiteral,
    /// Hexadecimal string literal (`'0A1B'H` or `'0A1B'h`).
    HexString,
    /// Binary string literal (`'0101'B` or `'0101'b`).
    BinString,
    /// `::=`
    Assign,
    /// `..`
    DotDot,
    /// `.`
    Dot,
    /// `:`
    Colon,
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    /// `(`
    LParen,
    /// `)`
    RParen,
    /// `[`
    LBracket,
    /// `]`
    RBracket,
    /// `;`
    Semicolon,
    /// `,`
    Comma,
    /// `|`
    Pipe,
}

/// Zero-copy token referencing the underlying `&[u8]` source buffer.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Token<'a> {
    /// Token kind.
    pub kind: TokenKind,
    /// Raw byte slice of the token in the source buffer.
    pub raw: &'a [u8],
    /// Byte offset span (`[start, end)`).
    pub span: Span,
    /// 1-based starting line number.
    pub line: u32,
    /// 1-based starting column number.
    pub column: u32,
}

impl<'a> Token<'a> {
    /// Returns the raw byte slice of this token.
    #[must_use]
    pub const fn as_bytes(&self) -> &'a [u8] {
        self.raw
    }

    /// Decodes the token's raw bytes as UTF-8 with lossless Latin-1 fallback.
    #[must_use]
    pub fn as_str_lossy(&self) -> Cow<'a, str> {
        decode_bytes_lossy(self.raw)
    }

    /// For [`TokenKind::StringLiteral`], returns the inner byte slice without surrounding quotes.
    #[must_use]
    pub fn string_contents(&self) -> Option<&'a [u8]> {
        if self.kind == TokenKind::StringLiteral && self.raw.len() >= 2 {
            self.raw.get(1..self.raw.len() - 1)
        } else {
            None
        }
    }

    /// For [`TokenKind::HexString`] or [`TokenKind::BinString`], returns the inner digits without
    /// surrounding single quotes and trailing `H`/`B` suffix.
    #[must_use]
    pub fn radix_digits(&self) -> Option<&'a [u8]> {
        match self.kind {
            TokenKind::HexString | TokenKind::BinString if self.raw.len() >= 3 => {
                self.raw.get(1..self.raw.len() - 2)
            }
            _ => None,
        }
    }

    /// For [`TokenKind::Number`], parses the integer value as `i64`.
    #[must_use]
    pub fn parse_i64(&self) -> Option<i64> {
        if self.kind != TokenKind::Number {
            return None;
        }
        std::str::from_utf8(self.raw).ok()?.parse::<i64>().ok()
    }

    /// For [`TokenKind::Number`], parses the integer value as `u64`.
    #[must_use]
    pub fn parse_u64(&self) -> Option<u64> {
        if self.kind != TokenKind::Number {
            return None;
        }
        std::str::from_utf8(self.raw).ok()?.parse::<u64>().ok()
    }

    /// For [`TokenKind::CHexLiteral`], parses the hexadecimal integer value as `u64`.
    #[must_use]
    pub fn parse_c_hex_u64(&self) -> Option<u64> {
        if self.kind != TokenKind::CHexLiteral || self.raw.len() < 3 {
            return None;
        }
        let digits = std::str::from_utf8(self.raw.get(2..)?).ok()?;
        u64::from_str_radix(digits, 16).ok()
    }
}

/// Fast `&[u8]` lexer for `SMIv1`/`SMIv2` MIB sources.
#[derive(Clone, Debug)]
pub struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    line_index: LineIndex,
}

impl<'a> Lexer<'a> {
    /// Creates a new lexer over a raw byte slice.
    #[must_use]
    pub fn new(src: &'a [u8]) -> Self {
        Self {
            src,
            pos: 0,
            line_index: LineIndex::new(src),
        }
    }

    /// Creates a new lexer over a UTF-8 string slice.
    #[must_use]
    pub fn from_source(src: &'a str) -> Self {
        Self::new(src.as_bytes())
    }

    /// Returns the precomputed [`LineIndex`] for this source buffer.
    #[must_use]
    pub const fn line_index(&self) -> &LineIndex {
        &self.line_index
    }

    /// Consumes the lexer and returns its precomputed [`LineIndex`].
    #[must_use]
    pub fn into_line_index(self) -> LineIndex {
        self.line_index
    }

    /// Tokenizes the entire remaining input into a `Vec<Token<'a>>`.
    ///
    /// # Errors
    /// Returns [`TrishulError::Parse`] on unterminated string/radix literals or
    /// unexpected characters.
    pub fn tokenize(&mut self) -> Result<Vec<Token<'a>>, TrishulError> {
        let mut tokens = Vec::with_capacity(self.src.len() / 6);
        while let Some(tok) = self.next_token()? {
            tokens.push(tok);
        }
        Ok(tokens)
    }

    /// Reads and returns the next token, or `Ok(None)` at EOF.
    ///
    /// # Errors
    /// Returns [`TrishulError::Parse`] on unterminated string/radix literals or
    /// unexpected characters.
    pub fn next_token(&mut self) -> Result<Option<Token<'a>>, TrishulError> {
        self.skip_trivia();
        if self.pos >= self.src.len() {
            return Ok(None);
        }

        let start = self.pos;
        let b = self.src[start];
        let (line_usize, col_usize) = self.line_index.line_col(to_u32_sat(start));

        let kind = match b {
            b'"' => self.scan_string(start, line_usize, col_usize)?,
            b'\'' => self.scan_radix_string(start, line_usize, col_usize)?,
            b':' => self.scan_colon(start),
            b'.' => self.scan_dot(start),
            b'{' | b'}' | b'(' | b')' | b'[' | b']' | b';' | b',' | b'|' => {
                self.pos += 1;
                Self::single_punct(b)
            }
            b'-' => self.scan_negative_or_error(start, line_usize, col_usize)?,
            _ if is_digit(b) => self.scan_digits(start),
            _ if is_alpha(b) => self.scan_ident_or_keyword(start),
            _ => {
                let bad = decode_bytes_lossy(&self.src[start..=start]).into_owned();
                self.pos += 1;
                return Err(self.parse_error(
                    line_usize,
                    col_usize,
                    bad,
                    vec!["valid SMI token".to_owned()],
                    None,
                ));
            }
        };

        let end = self.pos;
        Ok(Some(Token {
            kind,
            raw: &self.src[start..end],
            span: Span {
                start: to_u32_sat(start),
                end: to_u32_sat(end),
            },
            line: to_u32_sat(line_usize),
            column: to_u32_sat(col_usize),
        }))
    }

    const fn single_punct(b: u8) -> TokenKind {
        match b {
            b'{' => TokenKind::LBrace,
            b'}' => TokenKind::RBrace,
            b'(' => TokenKind::LParen,
            b')' => TokenKind::RParen,
            b'[' => TokenKind::LBracket,
            b']' => TokenKind::RBracket,
            b';' => TokenKind::Semicolon,
            b',' => TokenKind::Comma,
            _ => TokenKind::Pipe,
        }
    }

    fn scan_colon(&mut self, start: usize) -> TokenKind {
        if self.src.get(start..start + 3) == Some(b"::=") {
            self.pos += 3;
            TokenKind::Assign
        } else {
            self.pos += 1;
            TokenKind::Colon
        }
    }

    fn scan_dot(&mut self, start: usize) -> TokenKind {
        if self.src.get(start + 1).copied() == Some(b'.') {
            self.pos += 2;
            TokenKind::DotDot
        } else {
            self.pos += 1;
            TokenKind::Dot
        }
    }

    fn scan_digits(&mut self, start: usize) -> TokenKind {
        if self.src[start] == b'0'
            && matches!(self.src.get(start + 1).copied(), Some(b'x' | b'X'))
            && self
                .src
                .get(start + 2)
                .copied()
                .is_some_and(|b| b.is_ascii_hexdigit())
        {
            self.pos += 2;
            while self.pos < self.src.len() && self.src[self.pos].is_ascii_hexdigit() {
                self.pos += 1;
            }
            return TokenKind::CHexLiteral;
        }
        self.pos += 1;
        while self.pos < self.src.len() && is_digit(self.src[self.pos]) {
            self.pos += 1;
        }
        TokenKind::Number
    }

    fn scan_negative_or_error(
        &mut self,
        start: usize,
        line: usize,
        column: usize,
    ) -> Result<TokenKind, TrishulError> {
        if self.src.get(start + 1).copied().is_some_and(is_digit) {
            self.pos += 2;
            while self.pos < self.src.len() && is_digit(self.src[self.pos]) {
                self.pos += 1;
            }
            Ok(TokenKind::Number)
        } else {
            self.pos += 1;
            Err(self.parse_error(
                line,
                column,
                "-".to_owned(),
                vec!["integer".to_owned(), "'--' comment".to_owned()],
                None,
            ))
        }
    }

    fn scan_ident_or_keyword(&mut self, start: usize) -> TokenKind {
        self.pos += 1;
        while self.pos < self.src.len() {
            let cur = self.src[self.pos];
            if is_ident_cont_non_hyphen(cur)
                || (cur == b'-' && self.src.get(self.pos + 1).copied() != Some(b'-'))
            {
                self.pos += 1;
            } else {
                break;
            }
        }
        let slice = &self.src[start..self.pos];
        Keyword::from_bytes(slice).map_or(TokenKind::Ident, TokenKind::Keyword)
    }

    fn skip_trivia(&mut self) {
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if is_ws(b) {
                self.pos += 1;
            } else if b == b'-' && self.src.get(self.pos + 1).copied() == Some(b'-') {
                self.skip_comment();
            } else {
                break;
            }
        }
    }

    fn skip_comment(&mut self) {
        // Skip opening `--`.
        self.pos += 2;
        while self.pos < self.src.len() {
            let Some(rel) = memchr2(b'-', b'\n', &self.src[self.pos..]) else {
                self.pos = self.src.len();
                return;
            };
            let hit = self.pos + rel;
            if self.src[hit] == b'\n' {
                self.pos = hit + 1;
                return;
            }
            // Hit `b'-'`: check if it is `--`.
            if self.src.get(hit + 1).copied() == Some(b'-') {
                self.pos = hit + 2;
                return;
            }
            self.pos = hit + 1;
        }
    }

    fn scan_string(
        &mut self,
        start: usize,
        line: usize,
        column: usize,
    ) -> Result<TokenKind, TrishulError> {
        let mut cursor = start + 1;
        while cursor < self.src.len() {
            let Some(rel) = memchr(b'"', &self.src[cursor..]) else {
                self.pos = start + 1;
                return Err(self.parse_error(
                    line,
                    column,
                    "\"...".to_owned(),
                    vec!["closing '\"'".to_owned()],
                    Some("unterminated string literal".to_owned()),
                ));
            };
            let quote_pos = cursor + rel;
            // Count consecutive preceding backslashes within the string body.
            let mut backslashes = 0usize;
            let mut check = quote_pos;
            while check > start + 1 && self.src[check - 1] == b'\\' {
                backslashes += 1;
                check -= 1;
            }
            if backslashes % 2 == 1 {
                cursor = quote_pos + 1;
                continue;
            }
            self.pos = quote_pos + 1;
            return Ok(TokenKind::StringLiteral);
        }

        self.pos = start + 1;
        Err(self.parse_error(
            line,
            column,
            "\"...".to_owned(),
            vec!["closing '\"'".to_owned()],
            Some("unterminated string literal".to_owned()),
        ))
    }

    fn scan_radix_string(
        &mut self,
        start: usize,
        line: usize,
        column: usize,
    ) -> Result<TokenKind, TrishulError> {
        let Some(rel) = memchr(b'\'', &self.src[start + 1..]) else {
            self.pos = start + 1;
            return Err(self.parse_error(
                line,
                column,
                "'...".to_owned(),
                vec!["closing '\\'' followed by 'H' or 'B'".to_owned()],
                Some("unterminated hex or binary string literal".to_owned()),
            ));
        };
        let close = start + 1 + rel;
        let Some(&suffix) = self.src.get(close + 1) else {
            self.pos = close + 1;
            return Err(self.parse_error(
                line,
                column,
                decode_bytes_lossy(&self.src[start..=close]).into_owned(),
                vec!["'H' or 'B' suffix".to_owned()],
                Some("hex/binary string literal missing H/B suffix".to_owned()),
            ));
        };
        let inner = &self.src[start + 1..close];
        match suffix {
            b'H' | b'h' => {
                self.pos = close + 2;
                if !inner
                    .iter()
                    .all(|b| b.is_ascii_hexdigit() || b.is_ascii_whitespace())
                {
                    return Err(self.parse_error(
                        line,
                        column,
                        decode_bytes_lossy(&self.src[start..=close + 1]).into_owned(),
                        vec!["hexadecimal digits (0-9, A-F)".to_owned()],
                        Some("invalid digit in hexadecimal string literal".to_owned()),
                    ));
                }
                Ok(TokenKind::HexString)
            }
            b'B' | b'b' => {
                self.pos = close + 2;
                if !inner
                    .iter()
                    .all(|b| matches!(b, b'0' | b'1') || b.is_ascii_whitespace())
                {
                    return Err(self.parse_error(
                        line,
                        column,
                        decode_bytes_lossy(&self.src[start..=close + 1]).into_owned(),
                        vec!["binary digits (0 or 1)".to_owned()],
                        Some("invalid digit in binary string literal".to_owned()),
                    ));
                }
                Ok(TokenKind::BinString)
            }
            _ => {
                self.pos = close + 1;
                Err(self.parse_error(
                    line,
                    column,
                    decode_bytes_lossy(&self.src[start..=close + 1]).into_owned(),
                    vec!["'H' or 'B' suffix".to_owned()],
                    Some("expected 'H' (hex) or 'B' (binary) after closing quote".to_owned()),
                ))
            }
        }
    }

    fn parse_error(
        &self,
        line: usize,
        column: usize,
        token: String,
        expected: Vec<String>,
        hint: Option<String>,
    ) -> TrishulError {
        TrishulError::Parse {
            module: None,
            line,
            column,
            token,
            expected,
            hint,
            excerpt: self.line_index.excerpt(self.src, line),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn lut_classifies_ascii_accurately() {
        assert!(is_ws(b' '));
        assert!(is_ws(b'\n'));
        assert!(is_ws(b'\r'));
        assert!(is_ws(b'\t'));
        assert!(!is_ws(b'a'));

        assert!(is_alpha(b'a'));
        assert!(is_alpha(b'Z'));
        assert!(!is_alpha(b'0'));

        assert!(is_digit(b'0'));
        assert!(is_digit(b'9'));
        assert!(!is_digit(b'a'));
    }

    #[test]
    fn line_index_tracks_offsets_and_excerpts() {
        let src = b"line one\nline two\r\nline three";
        let idx = LineIndex::new(src);
        assert_eq!(idx.line_count(), 3);
        assert_eq!(idx.line_col(0), (1, 1));
        assert_eq!(idx.line_col(9), (2, 1));
        assert_eq!(idx.line_col(19), (3, 1));
        let excerpt = idx.excerpt(src, 2);
        assert!(excerpt.contains("line one"));
        assert!(excerpt.contains("line two"));
        assert!(excerpt.contains("line three"));
    }

    #[test]
    fn lexes_dual_terminator_and_eof_comments() {
        let src = b"-- first -- IDENT1\n-- second to eol\n---- IDENT2\n--- still comment\nIDENT3 -- trailing";
        let mut lexer = Lexer::new(src);
        let tokens = lexer.tokenize().unwrap();
        let names: Vec<_> = tokens
            .iter()
            .map(|t| (t.kind, t.as_str_lossy().into_owned()))
            .collect();
        assert_eq!(
            names,
            vec![
                (TokenKind::Ident, "IDENT1".to_owned()),
                (TokenKind::Ident, "IDENT2".to_owned()),
                (TokenKind::Ident, "IDENT3".to_owned()),
            ]
        );
    }

    #[test]
    fn lexes_ident_immediately_before_comment() {
        let src = b"ifIndex--inline comment\nifDescr";
        let mut lexer = Lexer::new(src);
        let tokens = lexer.tokenize().unwrap();
        assert_eq!(tokens.len(), 2);
        assert_eq!(tokens[0].raw, b"ifIndex");
        assert_eq!(tokens[1].raw, b"ifDescr");
    }

    #[test]
    fn lexes_escaped_and_multiline_strings() {
        let src = b"DESCRIPTION \"line1\n-- not a comment\n\\\"escaped\\\"\"";
        let mut lexer = Lexer::new(src);
        let tokens = lexer.tokenize().unwrap();
        assert_eq!(tokens.len(), 2);
        assert_eq!(tokens[0].kind, TokenKind::Keyword(Keyword::Description));
        assert_eq!(tokens[1].kind, TokenKind::StringLiteral);
        assert_eq!(tokens[1].line, 1);
    }

    #[test]
    fn rejects_unterminated_string() {
        let src = b"DESCRIPTION \"unterminated";
        let mut lexer = Lexer::new(src);
        let err = lexer.tokenize().unwrap_err();
        assert!(matches!(err, TrishulError::Parse { line: 1, .. }));
    }

    #[test]
    fn validates_radix_string_digits() {
        let valid = b"'0A1f 2B'H '0101 1010'b ''H ''B";
        let mut lexer = Lexer::new(valid);
        let tokens = lexer.tokenize().unwrap();
        assert_eq!(tokens.len(), 4);
        assert_eq!(tokens[0].kind, TokenKind::HexString);
        assert_eq!(tokens[1].kind, TokenKind::BinString);
        assert_eq!(tokens[2].kind, TokenKind::HexString);
        assert_eq!(tokens[3].kind, TokenKind::BinString);

        for invalid in [b"'XYZ'H".as_slice(), b"'0G'h", b"'123'B", b"'012'b"] {
            let mut lex = Lexer::new(invalid);
            let err = lex.tokenize().unwrap_err();
            assert!(
                matches!(err, TrishulError::Parse { .. }),
                "expected Parse error for {:?}",
                String::from_utf8_lossy(invalid)
            );
        }
    }

    #[test]
    fn lone_minus_advances_without_infinite_loop() {
        let mut lexer = Lexer::from_source("- foo");
        let first = lexer.next_token();
        assert!(matches!(first, Err(TrishulError::Parse { .. })));
        let second = lexer.next_token().unwrap().unwrap();
        assert_eq!(second.kind, TokenKind::Ident);
        assert_eq!(second.raw, b"foo");
        assert!(lexer.next_token().unwrap().is_none());
    }
}
