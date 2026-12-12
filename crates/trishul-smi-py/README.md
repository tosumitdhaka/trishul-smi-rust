# trishul-smi-rust (Python Bindings)

High-performance PyO3 + Maturin Python extension module for [`trishul-smi`](../../), the pure-Rust SMIv1/SMIv2 MIB compiler, validator, and semantic linter emitting JSON IR Schema 1.1.

All compilation, parsing, resolution, and linting routines release the Python GIL so multi-threaded Python workloads run concurrently alongside Rust's Rayon worker pool.

## Build & Install

```bash
# Build a release wheel
cd crates/trishul-smi-py
maturin build --release

# Or install directly into the active virtualenv
maturin develop --release
```

## Quick Usage

```python
import trishul_smi_rust

print(trishul_smi_rust.version())

# 1. Fast header sniffing
assert trishul_smi_rust.is_mib_file("tests/fixtures/mibs/IF-MIB.mib")

# 2. Parse or validate an in-memory MIB source string
with open("tests/fixtures/mibs/IF-MIB.mib", "r", encoding="utf-8") as f:
    src = f.read()

parsed = trishul_smi_rust.parse_mib(src)
print(parsed["name"], parsed["language"], parsed["objects_count"])

validation = trishul_smi_rust.validate_mib(src)
assert validation["valid"] is True

# 3. Resolve full transitive IMPORTS closure & OIDs
resolved = trishul_smi_rust.resolve_modules(
    ["IF-MIB"],
    mib_dirs=["tests/fixtures/mibs"],
)
print(resolved["modules_count"], resolved["resolved_names"])

# 4. Compile modules to JSON IR Schema 1.1 (+ manifest & OID index)
results = trishul_smi_rust.compile_modules(
    ["IF-MIB", "SNMPv2-MIB"],
    mib_dirs=["tests/fixtures/mibs"],
    output_dir="./mibs-output",
    reproducible=True,
    emit_manifest=True,
    emit_oid_index=True,
)
for item in results:
    print(item["name"], item["status"], item["output_path"])

# 5. Semantic linting ("core" or "strict" profile)
report = trishul_smi_rust.lint_modules(
    ["IF-MIB"],
    mib_dirs=["tests/fixtures/mibs"],
    profile="strict",
)
print(f"errors={report['error_count']} warnings={report['warning_count']}")
```

## Running Tests

```bash
pytest crates/trishul-smi-py/tests/test_pyo3.py
```
