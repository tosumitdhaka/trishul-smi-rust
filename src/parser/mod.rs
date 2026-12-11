//! Layer 2: Lexer, `MACRO..END` preprocessor, and structural sniffer.
//!
//! Phase 3 will add `parser` and `diagnostics` submodules here.

pub mod lexer;
pub mod preprocessor;
pub mod sniffer;

pub use lexer::{Keyword, Lexer, LineIndex, Token, TokenKind, decode_bytes_lossy};
pub use preprocessor::{MacroStripResult, strip_macros};
pub use sniffer::{detect_dialect, is_mib_file, is_mib_source};
