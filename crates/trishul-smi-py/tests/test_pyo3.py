"""Comprehensive pytest suite for the trishul_smi_rust PyO3 extension module."""

from pathlib import Path
import json
import pytest

import trishul_smi_rust

FIXTURES_DIR = Path(__file__).resolve().parents[3] / "tests" / "fixtures" / "mibs"


def test_version():
    ver = trishul_smi_rust.version()
    assert isinstance(ver, str)
    assert ver.startswith("trishul-smi/")


def test_is_mib_file(tmp_path: Path):
    assert trishul_smi_rust.is_mib_file(str(FIXTURES_DIR / "IF-MIB.mib")) is True
    assert trishul_smi_rust.is_mib_file(str(FIXTURES_DIR / "SNMPv2-MIB.mib")) is True
    assert trishul_smi_rust.is_mib_file(str(FIXTURES_DIR / "IPV6-TC.mib")) is True
    assert trishul_smi_rust.is_mib_file(str(FIXTURES_DIR / "TEST-E2E-MIB.mib")) is True

    not_a_mib = tmp_path / "notes.txt"
    not_a_mib.write_text("just some plain text\n", encoding="utf-8")
    assert trishul_smi_rust.is_mib_file(str(not_a_mib)) is False

    with pytest.raises(RuntimeError):
        trishul_smi_rust.is_mib_file(str(tmp_path / "does-not-exist.mib"))


@pytest.mark.parametrize(
    ("filename", "expected_name"),
    [
        ("IF-MIB.mib", "IF-MIB"),
        ("SNMPv2-MIB.mib", "SNMPv2-MIB"),
        ("IPV6-TC.mib", "IPV6-TC"),
        ("TEST-E2E-MIB.mib", "TEST-E2E-MIB"),
    ],
)
def test_parse_mib_fixtures(filename: str, expected_name: str):
    source = (FIXTURES_DIR / filename).read_text(encoding="utf-8")
    parsed = trishul_smi_rust.parse_mib(source)

    assert parsed["name"] == expected_name
    assert parsed["language"] in ("SMIv1", "SMIv2")
    assert isinstance(parsed["imports_count"], int)
    assert isinstance(parsed["objects_count"], int)
    assert isinstance(parsed["types_count"], int)
    assert isinstance(parsed["notifications_count"], int)
    assert isinstance(parsed["warnings"], list)
    assert (
        parsed["objects_count"] + parsed["types_count"] + parsed["notifications_count"]
    ) > 0


def test_parse_mib_invalid_raises_value_error():
    with pytest.raises(ValueError):
        trishul_smi_rust.parse_mib("NOT A VALID MIB")


def test_validate_mib_valid_and_invalid():
    source = (FIXTURES_DIR / "TEST-E2E-MIB.mib").read_text(encoding="utf-8")
    ok = trishul_smi_rust.validate_mib(source)
    assert ok["valid"] is True
    assert ok["module_name"] == "TEST-E2E-MIB"
    assert ok["errors"] == []
    assert isinstance(ok["warnings"], list)

    bad = trishul_smi_rust.validate_mib("BROKEN-MIB DEFINITIONS ::= BEGIN INVALID !!!")
    assert bad["valid"] is False
    assert len(bad["errors"]) == 1


def test_resolve_modules():
    resolved = trishul_smi_rust.resolve_modules(
        ["IF-MIB", "SNMPv2-MIB", "IPV6-TC", "TEST-E2E-MIB"],
        [str(FIXTURES_DIR)],
        jobs=2,
    )
    assert resolved["modules_count"] >= 4
    names = set(resolved["resolved_names"])
    assert {"IF-MIB", "SNMPv2-MIB", "IPV6-TC", "TEST-E2E-MIB"}.issubset(names)
    assert resolved["total_objects"] > 0
    assert resolved["total_types"] > 0
    assert resolved["total_notifications"] >= 0


def test_resolve_modules_invalid_jobs_raises():
    with pytest.raises(ValueError):
        trishul_smi_rust.resolve_modules(["IF-MIB"], [str(FIXTURES_DIR)], jobs=0)


def test_compile_modules_full_and_sidecars(tmp_path: Path):
    out_dir = tmp_path / "out"
    cache_dir = tmp_path / "cache"

    results = trishul_smi_rust.compile_modules(
        ["IF-MIB", "SNMPv2-MIB", "IPV6-TC", "TEST-E2E-MIB"],
        [str(FIXTURES_DIR)],
        output_dir=str(out_dir),
        reproducible=True,
        emit_manifest=True,
        emit_oid_index=True,
        cache_dir=str(cache_dir),
        jobs=2,
    )

    by_name = {item["name"]: item for item in results}
    for root in ("IF-MIB", "SNMPv2-MIB", "IPV6-TC", "TEST-E2E-MIB"):
        assert root in by_name
        entry = by_name[root]
        assert entry["status"] == "compiled"
        assert entry["is_dependency"] is False
        assert entry["error"] is None
        assert isinstance(entry["warnings"], list)
        assert entry["output_path"] is not None
        out_file = Path(entry["output_path"])
        assert out_file.is_file()
        payload = json.loads(out_file.read_text(encoding="utf-8"))
        assert payload["module"] == root

    assert (out_dir / "manifest.json").is_file()
    assert (out_dir / "oid_index.json").is_file()

    # Second run with the same cache_dir should serve modules from cache
    cached_results = trishul_smi_rust.compile_modules(
        ["TEST-E2E-MIB"],
        [str(FIXTURES_DIR)],
        output_dir=str(out_dir),
        reproducible=True,
        cache_dir=str(cache_dir),
    )
    cached_by_name = {item["name"]: item for item in cached_results}
    assert cached_by_name["TEST-E2E-MIB"]["status"] == "cached"


def test_compile_modules_dry_run_and_no_texts(tmp_path: Path):
    out_dir = tmp_path / "dry_out"
    results = trishul_smi_rust.compile_modules(
        ["IPV6-TC"],
        [str(FIXTURES_DIR)],
        output_dir=str(out_dir),
        no_texts=True,
        dry_run=True,
    )
    assert any(r["name"] == "IPV6-TC" and r["status"] == "compiled" for r in results)
    assert not out_dir.exists()


def test_lint_modules_core_and_strict():
    core = trishul_smi_rust.lint_modules(
        ["IF-MIB", "SNMPv2-MIB", "IPV6-TC", "TEST-E2E-MIB"],
        [str(FIXTURES_DIR)],
        profile="core",
    )
    assert isinstance(core["diagnostics"], list)
    assert isinstance(core["error_count"], int)
    assert isinstance(core["warning_count"], int)
    assert core["error_count"] + core["warning_count"] == len(core["diagnostics"])

    strict = trishul_smi_rust.lint_modules(
        ["IF-MIB", "TEST-E2E-MIB"],
        [str(FIXTURES_DIR)],
        profile="strict",
    )
    assert isinstance(strict["diagnostics"], list)
    for diag in strict["diagnostics"]:
        assert set(diag.keys()) == {
            "module",
            "check",
            "severity",
            "symbol",
            "message",
            "file",
            "line",
            "column",
        }
        assert diag["severity"] in ("error", "warning")


def test_lint_modules_invalid_profile_raises():
    with pytest.raises(ValueError):
        trishul_smi_rust.lint_modules(
            ["IF-MIB"],
            [str(FIXTURES_DIR)],
            profile="nonexistent",
        )

@pytest.mark.parametrize("cache_dir", [None, ""])
def test_disabled_cache_does_not_write_to_cwd(tmp_path, monkeypatch, cache_dir):
    monkeypatch.chdir(tmp_path)
    out_dir = tmp_path / "out"
    source = tmp_path / "source"
    source.mkdir()
    (source / "LOCAL-MIB.mib").write_text("LOCAL-MIB DEFINITIONS ::= BEGIN\nroot OBJECT IDENTIFIER ::= { iso 3 }\nEND\n")
    for _ in range(2):
        result = trishul_smi_rust.compile_modules(["LOCAL-MIB"], [str(source)], output_dir=str(out_dir), cache_dir=cache_dir)
        assert result[0]["status"] == "compiled"
    assert {p.name for p in tmp_path.iterdir()} == {"out","source"}
