#![forbid(unsafe_code)]
//! `tsmi` CLI entrypoint for `trishul-smi`.

use std::process::ExitCode;

fn main() -> ExitCode {
    trishul_smi::cli::run_from_env()
}
