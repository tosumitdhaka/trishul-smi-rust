# trishul-smi-rust

Pure-Rust, zero-`unsafe` port of Python [`trishul-smi`](https://github.com/tosumitdhaka/trishul-smi) (`v0.6.1`) — an SMIv1/SMIv2 MIB compiler, validator, 12-rule linter, and PySNMP converter.

## Pairing with `trishul-snmp-rust`

`trishul-smi-rust` emits deterministic **JSON IR Schema 1.1** module files (`"generated_by": "trishul-smi"`) plus `manifest.json` and `oid_index.json` sidecars designed to be loaded directly by [`trishul-snmp-rust`](https://github.com/tosumitdhaka/trishul-snmp-rust) (`v0.2.3+`) and Python `trishul-snmp`.

## Key Features

- **Zero-`unsafe` (`#![forbid(unsafe_code)]`)** hand-written `&[u8]` lexer and recursive-descent SMIv1/SMIv2 parser
- **Strict-by-default** RFC 2578/2579/2580 validation with opt-in `--permissive` vendor rescue and provenance warnings
- **Hardened readers** (`FileReader`, `ZipReader`, `HttpReader`) with symlink containment, TOCTOU-safe size limits, zip-bomb budgets, and SSRF DNS pinning
- **12-rule linter** (`core` + `strict` profiles) with local-only `--fix`/`--diff` and SARIF 2.1.0 output
- **`tsmi` CLI** (`version`, `compile`, `lint`, `check`, `convert`)

## License

MIT — see [LICENSE](LICENSE).
