//! End-to-end CLI integration tests for the `tsmi` binary.

#![cfg(feature = "cli")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn tsmi_bin() -> &'static str {
    env!("CARGO_BIN_EXE_tsmi")
}

fn fixtures_mibs_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("mibs")
}

fn make_temp_dir(tag: &str) -> PathBuf {
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "trishul_smi_p8_cli_{tag}_{}_{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_tsmi(args: &[&str]) -> Output {
    Command::new(tsmi_bin())
        .args(args)
        .output()
        .expect("failed to execute tsmi binary")
}

fn stdout_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn cli_version_subcommand_and_flags() {
    let expected = trishul_smi::get_producer_version();

    for flag in ["version", "-V", "--version"] {
        let out = run_tsmi(&[flag]);
        assert_eq!(out.status.code(), Some(0), "failed for {flag}");
        assert_eq!(stdout_str(&out).trim(), expected);
    }
}

#[test]
fn cli_compile_list_formats() {
    let out = run_tsmi(&["compile", "--list-formats"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(stdout_str(&out).contains("json"));
}

#[test]
fn cli_compile_with_manifest_oid_index_reproducible_and_no_texts() {
    let out_dir = make_temp_dir("compile_full");
    let mib_dir = fixtures_mibs_dir();

    let out = run_tsmi(&[
        "compile",
        "TEST-E2E-MIB",
        "-d",
        mib_dir.to_str().unwrap(),
        "-o",
        out_dir.to_str().unwrap(),
        "--emit-manifest",
        "--emit-oid-index",
        "--reproducible",
        "--no-texts",
        "--cache-dir",
        "",
        "-v",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        stdout_str(&out),
        stderr_str(&out)
    );

    let mod_json_path = out_dir.join("TEST-E2E-MIB.json");
    let manifest_path = out_dir.join("manifest.json");
    let oid_index_path = out_dir.join("oid_index.json");

    assert!(mod_json_path.is_file(), "expected TEST-E2E-MIB.json");
    assert!(manifest_path.is_file(), "expected manifest.json");
    assert!(oid_index_path.is_file(), "expected oid_index.json");

    let mod_json: Value =
        serde_json::from_str(&fs::read_to_string(&mod_json_path).unwrap()).unwrap();
    assert_eq!(
        mod_json["generated_at"].as_str(),
        Some(trishul_smi::REPRODUCIBLE_GENERATED_AT)
    );
    assert_eq!(mod_json["generated_by"].as_str(), Some("trishul-smi"));

    // Verify --no-texts stripped object descriptions
    if let Some(objs) = mod_json["objects"].as_object() {
        for obj in objs.values() {
            assert!(
                obj.get("description").is_none() || obj["description"].is_null(),
                "expected description omitted with --no-texts"
            );
        }
    }

    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert!(manifest["modules"].is_array());

    let oid_index: Value =
        serde_json::from_str(&fs::read_to_string(&oid_index_path).unwrap()).unwrap();
    assert!(oid_index["oids"].is_object());

    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn cli_compile_usage_and_missing_mib_exit_codes() {
    // Missing targets and --mib-dir -> exit 2
    let out = run_tsmi(&["compile"]);
    assert_eq!(out.status.code(), Some(2));

    // Unsupported format -> exit 2
    let out = run_tsmi(&["compile", "TEST-E2E-MIB", "-f", "yaml"]);
    assert_eq!(out.status.code(), Some(2));

    // Missing MIB module -> exit 1
    let out_dir = make_temp_dir("compile_missing");
    let out = run_tsmi(&[
        "compile",
        "NONEXISTENT-MIB-999",
        "-o",
        out_dir.to_str().unwrap(),
        "--cache-dir",
        "",
    ]);
    assert_eq!(out.status.code(), Some(1));
    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn cli_lint_text_json_sarif_profiles_and_fail_level() {
    let work_dir = make_temp_dir("lint_formats");
    let mib_path = work_dir.join("LINT-CLI-MIB.mib");
    let mib_src = r#"LINT-CLI-MIB DEFINITIONS ::= BEGIN
IMPORTS
    MODULE-IDENTITY, OBJECT-TYPE, Integer32, Counter32, enterprises
        FROM SNMPv2-SMI;

lintCliMib MODULE-IDENTITY
    LAST-UPDATED "202601010000Z"
    ORGANIZATION "Trishul Test"
    CONTACT-INFO "test@example.com"
    DESCRIPTION "Test MIB for CLI linting."
    ::= { enterprises 99999 }

lintScalarWithAnExceedinglyLongIdentifierNameOverSixtyFourCharactersLong OBJECT-TYPE
    SYNTAX INTEGER { firstVal(1), dupVal(1) }
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Scalar with strict-profile issues and unused Counter32 import."
    ::= { lintCliMib 1 }
END
"#;
    fs::write(&mib_path, mib_src).unwrap();

    // Core profile with default fail-level=error: only unused-import (warning) -> exit 0
    let out_text = run_tsmi(&[
        "lint",
        "LINT-CLI-MIB",
        "-d",
        work_dir.to_str().unwrap(),
        "-d",
        fixtures_mibs_dir().to_str().unwrap(),
        "--cache-dir",
        "",
        "-f",
        "text",
        "--profile",
        "core",
        "--fail-level",
        "error",
    ]);
    assert_eq!(
        out_text.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        stdout_str(&out_text),
        stderr_str(&out_text)
    );
    assert!(stdout_str(&out_text).contains("unused-import"));

    // Same with --fail-level all -> exit 1
    let out_all = run_tsmi(&[
        "lint",
        "LINT-CLI-MIB",
        "-d",
        work_dir.to_str().unwrap(),
        "-d",
        fixtures_mibs_dir().to_str().unwrap(),
        "--cache-dir",
        "",
        "-f",
        "json",
        "--profile",
        "strict",
        "--fail-level",
        "all",
    ]);
    assert_eq!(out_all.status.code(), Some(1));
    let report: Value = serde_json::from_str(&stdout_str(&out_all)).unwrap();
    let diags = report["diagnostics"].as_array().unwrap();
    assert!(
        diags
            .iter()
            .any(|d| d["check"].as_str() == Some("identifier-length")),
        "expected strict rule identifier-length in {diags:?}"
    );
    assert!(
        diags
            .iter()
            .any(|d| d["check"].as_str() == Some("duplicate-enum-value")),
        "expected strict rule duplicate-enum-value in {diags:?}"
    );

    // SARIF 2.1.0 output
    let out_sarif = run_tsmi(&[
        "lint",
        "LINT-CLI-MIB",
        "-d",
        work_dir.to_str().unwrap(),
        "-d",
        fixtures_mibs_dir().to_str().unwrap(),
        "--cache-dir",
        "",
        "-f",
        "sarif",
        "--profile",
        "strict",
        "--fail-level",
        "error",
    ]);
    assert_eq!(out_sarif.status.code(), Some(0));
    let sarif: Value = serde_json::from_str(&stdout_str(&out_sarif)).unwrap();
    assert_eq!(sarif["version"].as_str(), Some("2.1.0"));
    assert!(sarif["runs"].as_array().is_some_and(|r| !r.is_empty()));

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn cli_lint_diff_and_fix() {
    let work_dir = make_temp_dir("lint_fix");
    let mib_path = work_dir.join("FIX-CLI-MIB.mib");
    let original = r#"FIX-CLI-MIB DEFINITIONS ::= BEGIN
IMPORTS
    MODULE-IDENTITY, OBJECT-TYPE, Integer32, Counter32, enterprises
        FROM SNMPv2-SMI;

fixCliMib MODULE-IDENTITY
    LAST-UPDATED "202601010000Z"
    ORGANIZATION "Trishul Test"
    CONTACT-INFO "test@example.com"
    DESCRIPTION "Test MIB for --diff and --fix."
    ::= { enterprises 99998 }

fixScalar OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Uses Integer32 only."
    ::= { fixCliMib 1 }
END
"#;
    fs::write(&mib_path, original).unwrap();

    // Dry-run --diff must not mutate the file on disk
    let out_diff = run_tsmi(&[
        "lint",
        "FIX-CLI-MIB",
        "-d",
        work_dir.to_str().unwrap(),
        "-d",
        fixtures_mibs_dir().to_str().unwrap(),
        "--cache-dir",
        "",
        "--diff",
    ]);
    assert_eq!(out_diff.status.code(), Some(0));
    assert!(stdout_str(&out_diff).contains("--- "));
    assert!(stdout_str(&out_diff).contains("+++ "));
    assert_eq!(fs::read_to_string(&mib_path).unwrap(), original);

    // --fix mutates the file and removes unused Counter32 import
    let out_fix = run_tsmi(&[
        "lint",
        "FIX-CLI-MIB",
        "-d",
        work_dir.to_str().unwrap(),
        "-d",
        fixtures_mibs_dir().to_str().unwrap(),
        "--cache-dir",
        "",
        "--fix",
        "--fail-level",
        "all",
    ]);
    assert_eq!(
        out_fix.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        stdout_str(&out_fix),
        stderr_str(&out_fix)
    );
    let updated = fs::read_to_string(&mib_path).unwrap();
    assert!(!updated.contains("Counter32"));
    assert!(updated.contains("Integer32"));

    let _ = fs::remove_dir_all(&work_dir);
}

#[test]
fn cli_check_fast_full_and_json() {
    let work_dir = make_temp_dir("check_cmd");
    let valid_mib = fixtures_mibs_dir().join("TEST-E2E-MIB.mib");
    let invalid_file = work_dir.join("not_a_mib.txt");
    fs::write(&invalid_file, "hello world, definitely not ASN.1").unwrap();

    // Fast sniff on valid MIB -> exit 0
    let out_fast_ok = run_tsmi(&["check", "--fast", valid_mib.to_str().unwrap()]);
    assert_eq!(out_fast_ok.status.code(), Some(0));
    assert!(stdout_str(&out_fast_ok).contains("OK:"));

    // Full parse JSON on valid MIB -> exit 0
    let out_json_ok = run_tsmi(&["check", "-f", "json", valid_mib.to_str().unwrap()]);
    assert_eq!(out_json_ok.status.code(), Some(0));
    let arr: Value = serde_json::from_str(&stdout_str(&out_json_ok)).unwrap();
    assert_eq!(arr.as_array().unwrap().len(), 1);
    assert_eq!(arr[0]["valid"].as_bool(), Some(true));
    assert_eq!(arr[0]["module_name"].as_str(), Some("TEST-E2E-MIB"));

    // Fast sniff on invalid file -> exit 1
    let out_fast_fail = run_tsmi(&["check", "--fast", invalid_file.to_str().unwrap()]);
    assert_eq!(out_fast_fail.status.code(), Some(1));

    // Full parse on mixed valid + invalid -> exit 1 with 2 JSON entries
    let out_mixed = run_tsmi(&[
        "check",
        "-f",
        "json",
        valid_mib.to_str().unwrap(),
        invalid_file.to_str().unwrap(),
    ]);
    assert_eq!(out_mixed.status.code(), Some(1));
    let mixed_arr: Value = serde_json::from_str(&stdout_str(&out_mixed)).unwrap();
    assert_eq!(mixed_arr.as_array().unwrap().len(), 2);
    assert_eq!(mixed_arr[0]["valid"].as_bool(), Some(true));
    assert_eq!(mixed_arr[1]["valid"].as_bool(), Some(false));

    // Invalid format -> exit 2
    let out_bad_fmt = run_tsmi(&["check", "-f", "xml", valid_mib.to_str().unwrap()]);
    assert_eq!(out_bad_fmt.status.code(), Some(2));

    let _ = fs::remove_dir_all(&work_dir);
}

#[cfg(not(feature = "http"))]
#[test]
fn cli_disabled_http_feature_exits_with_code_2() {
    let out = run_tsmi(&["compile", "IF-MIB", "--online"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("http"));
}

#[cfg(not(feature = "zip"))]
#[test]
fn cli_disabled_zip_feature_exits_with_code_2() {
    let dummy_zip = PathBuf::from("dummy.zip");
    let out = run_tsmi(&[
        "compile",
        "IF-MIB",
        "--mib-zip",
        dummy_zip.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("zip"));
}

#[cfg(not(feature = "watch"))]
#[test]
fn cli_disabled_watch_feature_exits_with_code_2() {
    let out = run_tsmi(&["compile", "IF-MIB", "--watch"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr_str(&out).contains("watch"));
}

#[test]
fn cli_check_fast_extracts_module_name_for_mibs_over_64kib() {
    let if_mib = fixtures_mibs_dir().join("IF-MIB.mib");
    let size = fs::metadata(&if_mib).unwrap().len();
    assert!(
        size > 64 * 1024,
        "expected IF-MIB.mib fixture to exceed 64 KiB (got {size} bytes)"
    );

    let out_text = run_tsmi(&["check", "--fast", if_mib.to_str().unwrap()]);
    assert_eq!(out_text.status.code(), Some(0));
    let text = stdout_str(&out_text);
    assert!(text.contains("(IF-MIB)"), "expected (IF-MIB) in: {text}");
    assert!(
        !text.contains("(unknown)"),
        "unexpected (unknown) in: {text}"
    );

    let out_json = run_tsmi(&["check", "--fast", "-f", "json", if_mib.to_str().unwrap()]);
    assert_eq!(out_json.status.code(), Some(0));
    let arr: Value = serde_json::from_str(&stdout_str(&out_json)).unwrap();
    assert_eq!(arr[0]["valid"].as_bool(), Some(true));
    assert_eq!(arr[0]["module_name"].as_str(), Some("IF-MIB"));
}
