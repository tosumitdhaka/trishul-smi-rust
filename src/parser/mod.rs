//! Layer 2 & 3: Lexer, `MACRO..END` preprocessor, structural sniffer,
//! rich diagnostics, and recursive-descent `SMIv1`/`SMIv2` parser.

pub mod diagnostics;
pub mod lexer;
pub mod preprocessor;
pub mod smi_parser;
pub mod sniffer;

pub use diagnostics::ParseErrorBuilder;
pub use lexer::{Keyword, Lexer, LineIndex, Token, TokenKind, decode_bytes_lossy};
pub use preprocessor::{MacroStripResult, strip_macros};
pub use smi_parser::{MAX_DEPTH, parse_mib, validate_mib};
pub use sniffer::{detect_dialect, is_mib_file, is_mib_source};
