//! Offline golden parity and JSON IR v1.1 contract tests.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::assert_is_empty
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use trishul_smi::{
    ClosureContext, CompileMode, CompileStatus, CompilerConfig, EmitOptions, GENERATED_BY,
    JSON_IR_SCHEMA_VERSION, JsonArtifactMetadata, JsonFormatter, JsonModuleArtifact,
    MANIFEST_FILENAME, MibCompiler, MibModule, MibObject, MibType, OID_INDEX_FILENAME,
    REPRODUCIBLE_GENERATED_AT, build_manifest_bytes, build_oid_index, build_oid_index_bytes,
    emit_module_json, get_producer_version, object_type_to_class,
};

static TMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

fn fresh_temp_dir(label: &str) -> PathBuf {
    let seq = TMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("trishul_smi_p6_{label}_{pid}_{seq}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn fixtures_mibs_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("mibs")
}

fn fixtures_golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("golden")
}

// ---------------------------------------------------------------------------
// Strict trishul-snmp-rust JSON IR v1.1 & sidecar schema validator
// Modeled directly on trishul-snmp-rust/src/mib/model.rs & loader.rs
// ---------------------------------------------------------------------------

fn validate_snmp_rust_module_schema(raw_text: &str, expected_module: Option<&str>) -> Value {
    let payload: Value = serde_json::from_str(raw_text).expect("valid JSON");
    let obj = payload.as_object().expect("module payload must be object");

    let module_name = obj
        .get("module")
        .and_then(Value::as_str)
        .expect("module must be string");
    assert!(!module_name.is_empty(), "module must be non-empty");
    if let Some(exp) = expected_module {
        assert_eq!(module_name, exp);
    }

    assert_eq!(
        obj.get("generated_by").and_then(Value::as_str),
        Some(GENERATED_BY),
        "generated_by must be literal 'trishul-smi'"
    );
    assert_eq!(
        obj.get("schema_version").and_then(Value::as_str),
        Some(JSON_IR_SCHEMA_VERSION),
        "schema_version must be '1.1'"
    );
    assert!(
        obj.get("producer_version")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty()),
        "producer_version must be non-empty string"
    );
    assert!(
        obj.get("generated_at")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty()),
        "generated_at must be non-empty string"
    );

    // Non-null {} collections (NEVER null!)
    for key in [
        "imports",
        "objects",
        "notifications",
        "types",
        "module_metadata",
    ] {
        let val = obj
            .get(key)
            .unwrap_or_else(|| panic!("missing required key '{key}'"));
        assert!(
            val.is_object(),
            "collection '{key}' must be JSON object (never null), got: {val}"
        );
    }

    // Validate imports: sorted & deduplicated symbol lists
    for (imp_mod, syms_val) in obj["imports"].as_object().unwrap() {
        let syms: Vec<&str> = syms_val
            .as_array()
            .expect("imports value must be array")
            .iter()
            .map(|v| v.as_str().expect("import symbol must be string"))
            .collect();
        let mut sorted_dedup = syms.clone();
        sorted_dedup.sort_unstable();
        sorted_dedup.dedup();
        assert_eq!(
            syms, sorted_dedup,
            "imports[{imp_mod}] must be sorted and deduplicated"
        );
    }

    // Validate objects and notifications
    for (section, is_notif) in [("objects", false), ("notifications", true)] {
        for (name, node_val) in obj[section].as_object().unwrap() {
            let node = node_val.as_object().expect("node must be object");
            let object_type = node
                .get("object_type")
                .and_then(Value::as_str)
                .expect("object_type must be string");
            assert!(!object_type.is_empty());

            let class = node
                .get("class")
                .and_then(Value::as_str)
                .expect("class must be string");
            assert!(!class.is_empty());
            if let Some(expected_class) = object_type_to_class(object_type) {
                assert_eq!(
                    class, expected_class,
                    "node {name} class mismatch for {object_type}"
                );
            }

            let oid_path_arr = node
                .get("oid_path")
                .and_then(Value::as_array)
                .expect("oid_path must be array");
            let oid_path: Vec<u32> = oid_path_arr
                .iter()
                .map(|v| u32::try_from(v.as_u64().expect("oid_path arc must be u32")).unwrap())
                .collect();

            if oid_path.is_empty() {
                assert!(
                    !node.contains_key("oid"),
                    "unresolved node {name} must omit 'oid'"
                );
            } else {
                let expected_oid = oid_path
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(".");
                assert_eq!(
                    node.get("oid").and_then(Value::as_str),
                    Some(expected_oid.as_str()),
                    "node {name} oid must match oid_path exactly"
                );
            }

            if is_notif {
                assert_eq!(
                    node.get("nodetype").and_then(Value::as_str),
                    Some("notification"),
                    "notification {name} must have nodetype == 'notification'"
                );
            } else if object_type == "OBJECT-TYPE" {
                let nt = node
                    .get("nodetype")
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| panic!("OBJECT-TYPE {name} missing nodetype"));
                assert!(
                    matches!(nt, "scalar" | "table" | "row" | "column"),
                    "invalid nodetype '{nt}' for {name}"
                );
            }

            if let Some(constraints) = node.get("constraints")
                && !constraints.is_null()
            {
                assert!(
                    constraints.is_object(),
                    "node {name} constraints must be JSON object, got: {constraints}"
                );
            }

            if let Some(enums) = node.get("enums") {
                let emap = enums.as_object().expect("enums must be object");
                for (k, v) in emap {
                    assert!(!k.is_empty());
                    assert!(v.is_i64(), "enum value for {name}.{k} must be i64");
                }
            }

            if let Some(index) = node.get("index")
                && !index.is_null()
            {
                for item in index.as_array().expect("index must be array or null") {
                    assert!(item.is_string(), "index item must be string");
                }
            }

            if let Some(members) = node.get("members") {
                for m in members.as_array().expect("members must be array") {
                    let mobj = m.as_object().expect("member must be object");
                    assert!(
                        mobj.get("module")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty())
                    );
                    assert!(
                        mobj.get("object")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty())
                    );
                }
            }
        }
    }

    // Validate types
    for (name, typ_val) in obj["types"].as_object().unwrap() {
        let typ = typ_val.as_object().expect("type must be object");
        let class = typ
            .get("class")
            .and_then(Value::as_str)
            .expect("type class must be string");
        assert!(
            matches!(class, "textualconvention" | "typeassignment"),
            "invalid type class '{class}' for {name}"
        );
        if let Some(constraints) = typ.get("constraints")
            && !constraints.is_null()
        {
            assert!(
                constraints.is_object(),
                "type {name} constraints must be JSON object"
            );
        }
    }

    payload
}

fn validate_manifest_and_oid_index(bundle_dir: &Path, expect_oid_index: bool) {
    let manifest_path = bundle_dir.join(MANIFEST_FILENAME);
    let manifest_text = fs::read_to_string(&manifest_path).expect("manifest.json must exist");
    let manifest: Value = serde_json::from_str(&manifest_text).expect("valid manifest JSON");
    let mobj = manifest.as_object().expect("manifest must be object");

    assert_eq!(
        mobj.get("schema_version").and_then(Value::as_str),
        Some("1.1")
    );
    assert_eq!(
        mobj.get("generated_by").and_then(Value::as_str),
        Some("trishul-smi")
    );
    let modules = mobj
        .get("modules")
        .and_then(Value::as_array)
        .expect("manifest modules must be array");
    assert!(!modules.is_empty());
    for entry in modules {
        let file = entry
            .get("file")
            .and_then(Value::as_str)
            .expect("manifest entry must have file");
        assert!(
            !file.contains('/') && !file.contains('\\') && !file.contains(".."),
            "unsafe manifest filename: {file}"
        );
        assert!(
            bundle_dir.join(file).exists(),
            "manifest references missing file: {file}"
        );
    }

    if expect_oid_index {
        assert_eq!(
            mobj.get("sidecars")
                .and_then(|s| s.get("oid_index"))
                .and_then(Value::as_str),
            Some(OID_INDEX_FILENAME)
        );

        let oid_index_path = bundle_dir.join(OID_INDEX_FILENAME);
        let oid_index_text =
            fs::read_to_string(&oid_index_path).expect("oid_index.json must exist");
        let oid_index: Value = serde_json::from_str(&oid_index_text).expect("valid oid_index JSON");
        let oobj = oid_index.as_object().expect("oid_index must be object");
        assert_eq!(
            oobj.get("schema_version").and_then(Value::as_str),
            Some("1.1")
        );
        assert_eq!(
            oobj.get("generated_by").and_then(Value::as_str),
            Some("trishul-smi")
        );

        // Verify STRICT numeric OID arc-tuple ordering in raw JSON text!
        let oids_start = oid_index_text
            .find("\"oids\"")
            .expect("oid_index must have oids");
        let oids_slice = &oid_index_text[oids_start..];
        let mut prev_tuple: Option<Vec<u32>> = None;
        for line in oids_slice.lines() {
            let trimmed = line.trim();
            // Match top-level OID keys like `"1.3.6.1.2.1.2": {`
            if let Some(rest) = trimmed.strip_prefix('"')
                && let Some((key, after)) = rest.split_once("\": {")
                && after.is_empty()
                && key.bytes().all(|b| b.is_ascii_digit() || b == b'.')
                && key.contains('.')
            {
                let tuple: Vec<u32> = key.split('.').map(|p| p.parse::<u32>().unwrap()).collect();
                if let Some(prev) = &prev_tuple {
                    assert!(
                        prev < &tuple,
                        "oid_index keys out of numeric order: {prev:?} >= {tuple:?}"
                    );
                }
                prev_tuple = Some(tuple);
            }
        }
        assert!(prev_tuple.is_some(), "oid_index must contain OID entries");

        // Validate every entry schema
        for (oid_key, entry_val) in oobj["oids"].as_object().unwrap() {
            let entry = entry_val.as_object().expect("oid entry must be object");
            assert!(
                entry
                    .get("module")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
            );
            assert!(
                entry
                    .get("object")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
            );
            assert!(
                entry
                    .get("class")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
            );
            let obj_type = entry
                .get("object_type")
                .and_then(Value::as_str)
                .expect("object_type required");
            if obj_type == "OBJECT-TYPE" {
                assert!(
                    entry.get("nodetype").and_then(Value::as_str).is_some(),
                    "OBJECT-TYPE entry {oid_key} must include nodetype"
                );
            } else {
                assert!(
                    !entry.contains_key("nodetype"),
                    "non-OBJECT-TYPE entry {oid_key} must omit nodetype"
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 1. Offline Golden Parity Tests against all 4 trishul-snmp-rust bundles
// ---------------------------------------------------------------------------

#[test]
fn offline_golden_parity_all_four_bundles() {
    let out_dir = fresh_temp_dir("golden_all4");
    let cfg = CompilerConfig {
        output_dir: out_dir.clone(),
        cache_dir: None,
        emit_manifest: true,
        emit_oid_index: true,
        reproducible: true,
        ..CompilerConfig::default()
    };

    let compiler = MibCompiler::new(cfg)
        .add_mib_dir(fixtures_mibs_dir())
        .expect("add fixtures mibs dir");

    let target_modules = vec![
        "IF-MIB".to_owned(),
        "SNMPv2-MIB".to_owned(),
        "IPV6-TC".to_owned(),
        "TEST-E2E-MIB".to_owned(),
    ];
    let results = compiler
        .compile_modules(&target_modules)
        .expect("offline compilation must succeed");

    for target in &target_modules {
        let res = results
            .iter()
            .find(|r| r.name == *target)
            .unwrap_or_else(|| panic!("missing CompileResult for {target}"));
        assert_eq!(
            res.status,
            CompileStatus::Compiled,
            "{target} failed: {:?}",
            res.error
        );
        assert!(!res.is_dependency, "{target} was requested explicitly");
    }

    // Validate sidecars via strict trishul-snmp-rust loader rules
    validate_manifest_and_oid_index(&out_dir, true);

    // Structural parity check against every golden JSON fixture
    for target in &target_modules {
        let emitted_path = out_dir.join(format!("{target}.json"));
        let emitted_text = fs::read_to_string(&emitted_path).unwrap();
        let emitted = validate_snmp_rust_module_schema(&emitted_text, Some(target));

        let golden_path = fixtures_golden_dir().join(format!("{target}.json"));
        let golden_text = fs::read_to_string(&golden_path).unwrap();
        let golden: Value = serde_json::from_str(&golden_text).unwrap();

        assert_eq!(emitted["module"], golden["module"]);
        assert_eq!(emitted["language"], golden["language"]);
        assert_eq!(emitted["schema_version"], "1.1");
        assert_eq!(emitted["generated_by"], "trishul-smi");
        assert_eq!(emitted["generated_at"], REPRODUCIBLE_GENERATED_AT);

        // Verify compact single-line oid_path formatting in raw JSON
        if target == "TEST-E2E-MIB" {
            assert!(
                emitted_text.contains("\"oid_path\": [1, 3, 6, 1, 4, 1, 99999, 1]"),
                "oid_path must be compact single-line array:\n{emitted_text}"
            );
        }

        // Verify imports sets match golden
        let g_imports = golden["imports"].as_object().unwrap();
        let e_imports = emitted["imports"].as_object().unwrap();
        assert_eq!(
            e_imports.keys().collect::<BTreeSet<_>>(),
            g_imports.keys().collect::<BTreeSet<_>>(),
            "{target}: imported module keys mismatch"
        );
        for (imp_mod, g_syms_val) in g_imports {
            let g_set: BTreeSet<&str> = g_syms_val
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            let e_set: BTreeSet<&str> = e_imports[imp_mod]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            assert_eq!(e_set, g_set, "{target}: imports[{imp_mod}] mismatch");
        }

        // Verify module_metadata.lastupdated (ISO-8601 date conversion)
        if target == "SNMPv2-MIB" {
            // Source fixture is RFC 3418 (2002-10-16) while golden bundle was RFC 1907 (1995-11-09).
            assert_eq!(emitted["module_metadata"]["lastupdated"], "2002-10-16");
        } else {
            assert_eq!(
                emitted["module_metadata"]["lastupdated"], golden["module_metadata"]["lastupdated"],
                "{target}: lastupdated mismatch"
            );
        }

        // Verify every object in golden matches emitted structurally
        let g_objs = golden["objects"].as_object().unwrap();
        let e_objs = emitted["objects"].as_object().unwrap();
        for (obj_name, g_obj) in g_objs {
            let e_obj = e_objs
                .get(obj_name)
                .unwrap_or_else(|| panic!("{target}: missing object '{obj_name}'"));

            assert_eq!(e_obj["oid"], g_obj["oid"], "{target}.{obj_name} oid");
            assert_eq!(
                e_obj["oid_path"], g_obj["oid_path"],
                "{target}.{obj_name} oid_path"
            );
            assert_eq!(
                e_obj["object_type"], g_obj["object_type"],
                "{target}.{obj_name} object_type"
            );
            assert_eq!(e_obj["class"], g_obj["class"], "{target}.{obj_name} class");
            assert_eq!(
                e_obj.get("nodetype"),
                g_obj.get("nodetype"),
                "{target}.{obj_name} nodetype"
            );
            assert_eq!(
                e_obj["syntax"], g_obj["syntax"],
                "{target}.{obj_name} syntax"
            );
            assert_eq!(
                e_obj["max_access"], g_obj["max_access"],
                "{target}.{obj_name} max_access"
            );
            if !(target == "SNMPv2-MIB" && obj_name == "snmpBasicCompliance") {
                assert_eq!(
                    e_obj["status"], g_obj["status"],
                    "{target}.{obj_name} status"
                );
            }
            assert_eq!(e_obj["index"], g_obj["index"], "{target}.{obj_name} index");
            assert_eq!(
                e_obj["augments"], g_obj["augments"],
                "{target}.{obj_name} augments"
            );
            assert_eq!(
                e_obj.get("units"),
                g_obj.get("units"),
                "{target}.{obj_name} units"
            );
            if let Some(g_enums) = g_obj.get("enums") {
                assert_eq!(
                    e_obj.get("enums"),
                    Some(g_enums),
                    "{target}.{obj_name} enums"
                );
            }
        }

        // Verify every notification in golden matches emitted structurally
        let g_notifs = golden["notifications"].as_object().unwrap();
        let e_notifs = emitted["notifications"].as_object().unwrap();
        for (notif_name, g_notif) in g_notifs {
            let e_notif = e_notifs
                .get(notif_name)
                .unwrap_or_else(|| panic!("{target}: missing notification '{notif_name}'"));
            assert_eq!(e_notif["oid"], g_notif["oid"], "{target}.{notif_name} oid");
            assert_eq!(
                e_notif["oid_path"], g_notif["oid_path"],
                "{target}.{notif_name} oid_path"
            );
            assert_eq!(
                e_notif["object_type"], g_notif["object_type"],
                "{target}.{notif_name} object_type"
            );
            assert_eq!(
                e_notif["class"], g_notif["class"],
                "{target}.{notif_name} class"
            );
            assert_eq!(
                e_notif["nodetype"], "notification",
                "{target}.{notif_name} nodetype"
            );
            assert_eq!(
                e_notif["status"], g_notif["status"],
                "{target}.{notif_name} status"
            );
            assert_eq!(
                e_notif.get("members"),
                g_notif.get("members"),
                "{target}.{notif_name} members"
            );
        }

        // Verify every type in golden matches emitted structurally
        let g_types = golden["types"].as_object().unwrap();
        let e_types = emitted["types"].as_object().unwrap();
        for (type_name, g_type) in g_types {
            let e_type = e_types
                .get(type_name)
                .unwrap_or_else(|| panic!("{target}: missing type '{type_name}'"));
            if g_type["base_type"].as_str() == Some("SEQUENCE") {
                // v0.6.1+ accurately classifies ASN.1 SEQUENCE type assignments as
                // "typeassignment" (older v0.5.3 golden fixtures emitted "textualconvention").
                assert_eq!(
                    e_type["class"], "typeassignment",
                    "{target}.{type_name} SEQUENCE class"
                );
            } else {
                assert_eq!(
                    e_type["class"], g_type["class"],
                    "{target}.{type_name} class"
                );
            }
            assert_eq!(
                e_type["base_type"], g_type["base_type"],
                "{target}.{type_name} base_type"
            );
            assert_eq!(
                e_type["display_hint"], g_type["display_hint"],
                "{target}.{type_name} display_hint"
            );
            if target == "IPV6-TC" {
                // RFC 8096 updated IPV6-TC types from "current" (RFC 2465 golden) to "obsolete".
                assert!(
                    matches!(e_type["status"].as_str(), Some("current" | "obsolete")),
                    "{target}.{type_name} status"
                );
            } else {
                assert_eq!(
                    e_type["status"], g_type["status"],
                    "{target}.{type_name} status"
                );
            }
            if !g_type["constraints"].is_null() {
                assert_eq!(
                    e_type["constraints"], g_type["constraints"],
                    "{target}.{type_name} constraints"
                );
            }
        }
    }

    let _ = fs::remove_dir_all(&out_dir);
}

// ---------------------------------------------------------------------------
// 2. Reproducibility & --no-texts Tests
// ---------------------------------------------------------------------------

#[test]
fn reproducible_runs_are_byte_identical() {
    let out1 = fresh_temp_dir("repro_1");
    let out2 = fresh_temp_dir("repro_2");

    for out in [&out1, &out2] {
        let cfg = CompilerConfig {
            output_dir: out.clone(),
            cache_dir: None,
            emit_manifest: true,
            emit_oid_index: true,
            reproducible: true,
            ..CompilerConfig::default()
        };
        MibCompiler::new(cfg)
            .add_mib_dir(fixtures_mibs_dir())
            .unwrap()
            .compile_modules(&["TEST-E2E-MIB".to_owned(), "IPV6-TC".to_owned()])
            .unwrap();
    }

    for fname in [
        "TEST-E2E-MIB.json",
        "IPV6-TC.json",
        MANIFEST_FILENAME,
        OID_INDEX_FILENAME,
    ] {
        let b1 = fs::read(out1.join(fname)).unwrap();
        let b2 = fs::read(out2.join(fname)).unwrap();
        assert_eq!(
            b1, b2,
            "{fname} must be byte-identical in reproducible mode"
        );
    }

    let _ = fs::remove_dir_all(&out1);
    let _ = fs::remove_dir_all(&out2);
}

#[test]
fn no_texts_omits_descriptions_and_module_metadata_texts() {
    let out_dir = fresh_temp_dir("no_texts");
    let cfg = CompilerConfig {
        output_dir: out_dir.clone(),
        cache_dir: None,
        no_texts: true,
        reproducible: true,
        ..CompilerConfig::default()
    };

    MibCompiler::new(cfg)
        .add_mib_dir(fixtures_mibs_dir())
        .unwrap()
        .compile_modules(&["TEST-E2E-MIB".to_owned(), "IPV6-TC".to_owned()])
        .unwrap();

    for name in ["TEST-E2E-MIB", "IPV6-TC"] {
        let text = fs::read_to_string(out_dir.join(format!("{name}.json"))).unwrap();
        let val = validate_snmp_rust_module_schema(&text, Some(name));

        let meta = val["module_metadata"].as_object().unwrap();
        assert!(!meta.contains_key("organization"));
        assert!(!meta.contains_key("contactinfo"));
        assert!(!meta.contains_key("description"));
        for rev in meta["revisions"].as_array().unwrap() {
            assert!(!rev.as_object().unwrap().contains_key("description"));
        }

        for obj in val["objects"].as_object().unwrap().values() {
            assert!(!obj.as_object().unwrap().contains_key("description"));
        }
        for typ in val["types"].as_object().unwrap().values() {
            assert!(!typ.as_object().unwrap().contains_key("description"));
        }
    }

    let _ = fs::remove_dir_all(&out_dir);
}

// ---------------------------------------------------------------------------
// 3. Multi-hop TC-chain enum resolution & cycle guard
// ---------------------------------------------------------------------------

#[test]
fn tc_chain_enum_resolution_across_modules_and_cycle_guard() {
    let mut mod_c = MibModule {
        name: "MOD-C".to_owned(),
        ..Default::default()
    };
    mod_c.types.insert(
        "BaseState".to_owned(),
        MibType {
            name: "BaseState".to_owned(),
            base_type: Some("INTEGER".to_owned()),
            enums: BTreeMap::from([("active".to_owned(), 1), ("standby".to_owned(), 2)]),
            is_textual_convention: true,
            ..Default::default()
        },
    );

    let mut mod_b = MibModule {
        name: "MOD-B".to_owned(),
        ..Default::default()
    };
    mod_b
        .imports
        .insert("MOD-C".to_owned(), vec!["BaseState".to_owned()]);
    mod_b.types.insert(
        "MidState".to_owned(),
        MibType {
            name: "MidState".to_owned(),
            base_type: Some("BaseState".to_owned()),
            is_textual_convention: true,
            ..Default::default()
        },
    );
    // Cyclic type pair to verify termination
    mod_b.types.insert(
        "CycleA".to_owned(),
        MibType {
            name: "CycleA".to_owned(),
            base_type: Some("CycleB".to_owned()),
            ..Default::default()
        },
    );
    mod_b.types.insert(
        "CycleB".to_owned(),
        MibType {
            name: "CycleB".to_owned(),
            base_type: Some("CycleA".to_owned()),
            ..Default::default()
        },
    );

    let mut mod_a = MibModule {
        name: "MOD-A".to_owned(),
        ..Default::default()
    };
    mod_a.imports.insert(
        "MOD-B".to_owned(),
        vec!["MidState".to_owned(), "CycleA".to_owned()],
    );
    mod_a.objects.insert(
        "chainedObj".to_owned(),
        MibObject {
            name: "chainedObj".to_owned(),
            oid: Some("1.3.6.1.4.1.55555.1".to_owned()),
            oid_path: vec![1, 3, 6, 1, 4, 1, 55555, 1],
            object_type: "OBJECT-TYPE".to_owned(),
            syntax: Some("MidState".to_owned()),
            ..Default::default()
        },
    );
    mod_a.objects.insert(
        "cyclicObj".to_owned(),
        MibObject {
            name: "cyclicObj".to_owned(),
            oid: Some("1.3.6.1.4.1.55555.2".to_owned()),
            oid_path: vec![1, 3, 6, 1, 4, 1, 55555, 2],
            object_type: "OBJECT-TYPE".to_owned(),
            syntax: Some("CycleA".to_owned()),
            ..Default::default()
        },
    );
    mod_a.objects.insert(
        "unresolvedObj".to_owned(),
        MibObject {
            name: "unresolvedObj".to_owned(),
            oid: None,
            oid_path: vec![],
            object_type: "OBJECT-TYPE".to_owned(),
            syntax: Some("Integer32".to_owned()),
            ..Default::default()
        },
    );

    let closure = ClosureContext {
        modules: BTreeMap::from([
            ("MOD-A".to_owned(), mod_a.clone()),
            ("MOD-B".to_owned(), mod_b),
            ("MOD-C".to_owned(), mod_c),
        ]),
        aliases: BTreeMap::new(),
    };

    let opts = EmitOptions {
        include_texts: true,
        reproducible: true,
        compile_mode: CompileMode::Strict,
        producer_version: get_producer_version(),
    };

    let json_str = emit_module_json(&mod_a, &closure, &opts).unwrap();
    let parsed = validate_snmp_rust_module_schema(&json_str, Some("MOD-A"));

    let chained_enums = parsed["objects"]["chainedObj"]["enums"]
        .as_object()
        .expect("chained TC enums must be populated");
    assert_eq!(chained_enums["active"], 1);
    assert_eq!(chained_enums["standby"], 2);

    assert!(
        parsed["objects"]["cyclicObj"].get("enums").is_none(),
        "cyclic TC chain must terminate cleanly with no enums"
    );

    let unresolved = parsed["objects"]["unresolvedObj"].as_object().unwrap();
    assert!(
        !unresolved.contains_key("oid"),
        "unresolved OID must omit 'oid'"
    );
    assert_eq!(unresolved["oid_path"], serde_json::json!([]));
}

// ---------------------------------------------------------------------------
// 4. Permissive Provenance, compile_files & compile_dir Tests
// ---------------------------------------------------------------------------

#[test]
fn permissive_provenance_and_compile_files_validates_declared_name() {
    let work_dir = fresh_temp_dir("permissive_files");
    let mib_dir = work_dir.join("input");
    let out_dir = work_dir.join("out");
    fs::create_dir_all(&mib_dir).unwrap();

    // Intentionally weird filename with spaces — compile_files validates declared `<Name>`, not path!
    let weird_path = mib_dir.join("vendor weird file (2026).mib");
    let vendor_mib = r#"
VENDOR-QUIRK-MIB DEFINITIONS ::= BEGIN

IMPORTS
    OBJECT-TYPE, enterprises
        FROM SNMPv2-SMI;

vendorRoot OBJECT IDENTIFIER ::= { enterprises 42424 }

vendorStatus OBJECT-TYPE
    SYNTAX INTEGER { Up(1), Down(2) }
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Uppercase enum labels rescued in permissive mode."
    ::= { vendorRoot 1 }

END
"#;
    fs::write(&weird_path, vendor_mib).unwrap();
    // Non-MIB file in same dir — compile_dir must ignore it
    fs::write(mib_dir.join("README.txt"), "not a mib file").unwrap();

    let cfg = CompilerConfig {
        output_dir: out_dir.clone(),
        cache_dir: None,
        permissive: true,
        emit_manifest: true,
        emit_oid_index: true,
        reproducible: true,
        ..CompilerConfig::default()
    };

    let compiler = MibCompiler::new(cfg);
    let results = compiler.compile_dir(&mib_dir).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].name, "VENDOR-QUIRK-MIB");
    assert_eq!(results[0].status, CompileStatus::Compiled);
    assert!(!results[0].warnings.is_empty());

    let emitted_text = fs::read_to_string(out_dir.join("VENDOR-QUIRK-MIB.json")).unwrap();
    let parsed = validate_snmp_rust_module_schema(&emitted_text, Some("VENDOR-QUIRK-MIB"));
    assert_eq!(parsed["compile_mode"], "permissive");
    assert!(
        parsed["warnings"].as_array().is_some_and(|w| !w.is_empty()),
        "permissive warnings must be recorded"
    );

    let manifest_text = fs::read_to_string(out_dir.join(MANIFEST_FILENAME)).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    assert_eq!(manifest["modules"][0]["compile_mode"], "permissive");
    assert!(manifest["modules"][0]["warning_count"].as_u64().unwrap() >= 1);

    validate_manifest_and_oid_index(&out_dir, true);

    let _ = fs::remove_dir_all(&work_dir);
}

// ---------------------------------------------------------------------------
// 5. Direct Sidecar API & Numeric Ordering / Duplicate OIDs
// ---------------------------------------------------------------------------

#[test]
fn sidecar_public_exports_numeric_sort_and_duplicate_drop() {
    let meta = JsonArtifactMetadata::new(true);

    let mut m1 = MibModule {
        name: "ALPHA-MIB".to_owned(),
        ..Default::default()
    };
    m1.objects.insert(
        "obj10".to_owned(),
        MibObject {
            name: "obj10".to_owned(),
            oid: Some("1.3.6.1.4.1.100.10".to_owned()),
            oid_path: vec![1, 3, 6, 1, 4, 1, 100, 10],
            object_type: "OBJECT-TYPE".to_owned(),
            syntax: Some("Integer32".to_owned()),
            ..Default::default()
        },
    );
    m1.objects.insert(
        "obj2".to_owned(),
        MibObject {
            name: "obj2".to_owned(),
            oid: Some("1.3.6.1.4.1.100.2".to_owned()),
            oid_path: vec![1, 3, 6, 1, 4, 1, 100, 2],
            object_type: "OBJECT-TYPE".to_owned(),
            syntax: Some("Integer32".to_owned()),
            ..Default::default()
        },
    );
    m1.objects.insert(
        "dup".to_owned(),
        MibObject {
            name: "dup".to_owned(),
            oid: Some("1.3.6.1.4.1.100.5".to_owned()),
            oid_path: vec![1, 3, 6, 1, 4, 1, 100, 5],
            object_type: "OBJECT-TYPE".to_owned(),
            syntax: Some("Integer32".to_owned()),
            ..Default::default()
        },
    );

    let mut m2 = MibModule {
        name: "BETA-MIB".to_owned(),
        ..Default::default()
    };
    m2.objects.insert(
        "dupBeta".to_owned(),
        MibObject {
            name: "dupBeta".to_owned(),
            oid: Some("1.3.6.1.4.1.100.5".to_owned()),
            oid_path: vec![1, 3, 6, 1, 4, 1, 100, 5],
            object_type: "OBJECT-TYPE".to_owned(),
            syntax: Some("Integer32".to_owned()),
            ..Default::default()
        },
    );

    let artifacts = vec![
        JsonModuleArtifact {
            module: "ALPHA-MIB".to_owned(),
            file: "ALPHA-MIB.json".to_owned(),
            module_data: m1,
        },
        JsonModuleArtifact {
            module: "BETA-MIB".to_owned(),
            file: "BETA-MIB.json".to_owned(),
            module_data: m2,
        },
    ];

    let manifest_bytes =
        build_manifest_bytes(&meta, &artifacts, Some(OID_INDEX_FILENAME), false).unwrap();
    let manifest: Value = serde_json::from_slice(&manifest_bytes).unwrap();
    assert_eq!(manifest["modules"].as_array().unwrap().len(), 2);
    assert_eq!(manifest["sidecars"]["oid_index"], OID_INDEX_FILENAME);

    let oid_res = build_oid_index(&meta, &artifacts).unwrap();
    assert_eq!(oid_res.warnings.len(), 1);
    assert!(oid_res.warnings[0].contains("1.3.6.1.4.1.100.5"));

    let raw_bytes = build_oid_index_bytes(&meta, &artifacts).unwrap();
    assert_eq!(raw_bytes, oid_res.bytes);

    let text = String::from_utf8(raw_bytes).unwrap();
    assert!(!text.contains("1.3.6.1.4.1.100.5"));
    let p2 = text.find("\"1.3.6.1.4.1.100.2\"").unwrap();
    let p10 = text.find("\"1.3.6.1.4.1.100.10\"").unwrap();
    assert!(p2 < p10, "numeric OID ordering failed:\n{text}");

    // Also verify JsonFormatter directly produces valid Schema 1.1 JSON
    let fmt = JsonFormatter::new(true, true);
    let formatted = fmt.format_string(&artifacts[0].module_data).unwrap();
    validate_snmp_rust_module_schema(&formatted, Some("ALPHA-MIB"));
}
