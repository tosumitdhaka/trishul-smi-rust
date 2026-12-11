#![no_main]

use libfuzzer_sys::fuzz_target;
use trishul_smi::is_mib_source;
use trishul_smi::parser::lexer::{Lexer, decode_bytes_lossy};
use trishul_smi::parser::preprocessor::strip_macros;

fuzz_target!(|data: &[u8]| {
    let decoded = decode_bytes_lossy(data);
    let _ = is_mib_source(&decoded);
    let _ = strip_macros(&decoded);
    let _ = Lexer::new(decoded.as_bytes()).tokenize();
});
