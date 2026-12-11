#![no_main]

use libfuzzer_sys::fuzz_target;
use trishul_smi::parser::lexer::decode_bytes_lossy;
use trishul_smi::{CompileMode, parse_mib};

fuzz_target!(|data: &[u8]| {
    let (decoded, _) = decode_bytes_lossy(data);
    let _ = parse_mib(&decoded, CompileMode::Strict);
    let _ = parse_mib(&decoded, CompileMode::Permissive);
});
