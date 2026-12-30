//! Integration tests for Phase 5: dependency graph, OID resolver, disk cache,
//! and `MibResolver` orchestration.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::needless_raw_string_hashes
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use trishul_smi::{
    ClosureContext, CompileMode, CompilerConfig, FetchedMib, FileReader, MibCache, MibModule,
    MibObject, MibReader, MibResolver, TrishulError, build_dependency_graph, resolve_oids,
    topological_sort, topological_sort_with_cycles,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("trishul_resolver_test_{prefix}_{pid}_{id}"));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Configurable in-memory mock reader for testing error/fallback semantics.
struct MockReader {
    responses: BTreeMap<String, Result<FetchedMib, TrishulError>>,
}

impl MockReader {
    fn new(responses: BTreeMap<String, Result<FetchedMib, TrishulError>>) -> Self {
        Self { responses }
    }
}

impl MibReader for MockReader {
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError> {
        match self.responses.get(mib_name) {
            Some(Ok(mib)) => Ok(mib.clone()),
            Some(Err(err)) => Err(err.clone()),
            None => Err(TrishulError::MibNotFound {
                name: mib_name.to_owned(),
                searched: vec!["mock".to_owned()],
            }),
        }
    }

    fn source_name(&self) -> &'static str {
        "mock"
    }
}

#[test]
fn deterministic_kahn_min_heap_ordering() {
    let mut graph = BTreeMap::new();
    graph.insert("Z-BASE".to_owned(), BTreeSet::new());
    graph.insert("A-BASE".to_owned(), BTreeSet::new());
    graph.insert("M-BASE".to_owned(), BTreeSet::new());
    graph.insert(
        "C-MID".to_owned(),
        BTreeSet::from(["Z-BASE".to_owned(), "A-BASE".to_owned()]),
    );
    graph.insert(
        "B-MID".to_owned(),
        BTreeSet::from(["M-BASE".to_owned(), "A-BASE".to_owned()]),
    );
    graph.insert(
        "TOP-MIB".to_owned(),
        BTreeSet::from(["C-MID".to_owned(), "B-MID".to_owned()]),
    );

    let first = topological_sort(&graph);
    let second = topological_sort(&graph);
    assert_eq!(first, second);
    // A-BASE, M-BASE, Z-BASE are ready first in min-heap order:
    // pop A-BASE (B-MID and C-MID still wait on M-BASE / Z-BASE),
    // pop M-BASE -> B-MID becomes ready,
    // pop B-MID (lexicographically < Z-BASE!),
    // pop Z-BASE -> C-MID becomes ready,
    // pop C-MID -> TOP-MIB becomes ready,
    // pop TOP-MIB.
    assert_eq!(
        first,
        vec!["A-BASE", "M-BASE", "B-MID", "Z-BASE", "C-MID", "TOP-MIB"]
    );
}

#[test]
fn tarjan_scc_cycle_detection_and_non_aborting_closure() {
    let dir = TempDir::new("cycles");
    fs::write(
        dir.path().join("CYCLE-A.mib"),
        r#"CYCLE-A DEFINITIONS ::= BEGIN
IMPORTS enterprises FROM SNMPv2-SMI
        bRoot FROM CYCLE-B;
aRoot OBJECT IDENTIFIER ::= { enterprises 100 }
aLeaf OBJECT IDENTIFIER ::= { bRoot 1 }
END
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("CYCLE-B.mib"),
        r#"CYCLE-B DEFINITIONS ::= BEGIN
IMPORTS aRoot FROM CYCLE-A;
bRoot OBJECT IDENTIFIER ::= { aRoot 2 }
END
"#,
    )
    .unwrap();

    let reader = FileReader::new(dir.path(), 1024 * 1024).unwrap();
    let cfg = CompilerConfig {
        cache_dir: None,
        ..Default::default()
    };
    let resolver = MibResolver::new(&reader, &cfg);
    let result = resolver.resolve(&["CYCLE-A"]).unwrap();

    assert_eq!(
        result.topo.cycles,
        vec![vec!["CYCLE-A".to_owned(), "CYCLE-B".to_owned()]]
    );
    // Non-aborting: both modules are loaded, warned, and OIDs still resolve!
    assert_eq!(result.context.modules.len(), 2);
    assert!(
        result.context.modules["CYCLE-A"]
            .warnings
            .iter()
            .any(|w| w.contains("circular dependency"))
    );
    assert_eq!(
        result.context.modules["CYCLE-A"].objects["aLeaf"]
            .oid
            .as_deref(),
        Some("1.3.6.1.4.1.100.2.1")
    );
}

#[test]
fn tarjan_detects_three_node_and_self_loop_cycles() {
    let mut graph = BTreeMap::new();
    graph.insert("N1".to_owned(), BTreeSet::from(["N2".to_owned()]));
    graph.insert("N2".to_owned(), BTreeSet::from(["N3".to_owned()]));
    graph.insert("N3".to_owned(), BTreeSet::from(["N1".to_owned()]));
    graph.insert("SELF".to_owned(), BTreeSet::from(["SELF".to_owned()]));

    let topo = topological_sort_with_cycles(&graph);
    assert_eq!(
        topo.cycles,
        vec![
            vec!["N1".to_owned(), "N2".to_owned(), "N3".to_owned()],
            vec!["SELF".to_owned()],
        ]
    );
    assert_eq!(topo.ordered.len(), 4);
    let g2 = build_dependency_graph(&BTreeMap::new(), &BTreeMap::new());
    assert!(g2.is_empty());
}

#[test]
fn oid_resolution_multihop_imports_all_constructs_and_well_known() {
    let dir = TempDir::new("multihop");
    fs::write(
        dir.path().join("ROOT-MIB.mib"),
        r#"ROOT-MIB DEFINITIONS ::= BEGIN
IMPORTS MODULE-IDENTITY, OBJECT-IDENTITY, enterprises FROM SNMPv2-SMI;
rootMod MODULE-IDENTITY
    LAST-UPDATED "202601010000Z"
    ORGANIZATION "Test Org"
    CONTACT-INFO "test@example.com"
    DESCRIPTION "Root"
    ::= { enterprises 5555 }
hop1 OBJECT IDENTIFIER ::= { rootMod 1 }
hop2 OBJECT IDENTIFIER ::= { hop1 2 }
hop3 OBJECT-IDENTITY
    STATUS current
    DESCRIPTION "Hop 3"
    ::= { hop2 3 }
END
"#,
    )
    .unwrap();

    fs::write(
        dir.path().join("MID-MIB.mib"),
        r#"MID-MIB DEFINITIONS ::= BEGIN
IMPORTS hop3 FROM ROOT-MIB;
hop4 OBJECT IDENTIFIER ::= { hop3 4 }
hop5 OBJECT IDENTIFIER ::= { hop4 5 }
hop6 OBJECT IDENTIFIER ::= { hop5 6 }
hop7 OBJECT IDENTIFIER ::= { hop6 7 }
END
"#,
    )
    .unwrap();

    fs::write(
        dir.path().join("LEAF-MIB.mib"),
        r#"LEAF-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, NOTIFICATION-TYPE, Integer32 FROM SNMPv2-SMI
    OBJECT-GROUP, NOTIFICATION-GROUP, MODULE-COMPLIANCE FROM SNMPv2-CONF
    AGENT-CAPABILITIES FROM SNMPv2-CONF
    TRAP-TYPE FROM RFC-1215
    hop7 FROM MID-MIB;

hop8 OBJECT IDENTIFIER ::= { hop7 8 }
hop9 OBJECT IDENTIFIER ::= { hop8 9 }
hop10 OBJECT IDENTIFIER ::= { hop9 10 }

leafScalar OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Scalar"
    ::= { hop10 1 }

leafNotif NOTIFICATION-TYPE
    OBJECTS { leafScalar }
    STATUS current
    DESCRIPTION "Notif"
    ::= { hop10 2 }

leafTrap TRAP-TYPE
    ENTERPRISE hop10
    DESCRIPTION "V1 trap"
    ::= 7

leafObjGroup OBJECT-GROUP
    OBJECTS { leafScalar }
    STATUS current
    DESCRIPTION "Group"
    ::= { hop10 3 }

leafNotifGroup NOTIFICATION-GROUP
    NOTIFICATIONS { leafNotif }
    STATUS current
    DESCRIPTION "Notif group"
    ::= { hop10 4 }

leafCompliance MODULE-COMPLIANCE
    STATUS current
    DESCRIPTION "Compliance"
    MODULE
        MANDATORY-GROUPS { leafObjGroup }
    ::= { hop10 5 }

leafAgentCap AGENT-CAPABILITIES
    PRODUCT-RELEASE "1.0"
    STATUS current
    DESCRIPTION "Caps"
    SUPPORTS LEAF-MIB
        INCLUDES { leafObjGroup }
    ::= { hop10 6 }
END
"#,
    )
    .unwrap();

    let reader = FileReader::new(dir.path(), 1024 * 1024).unwrap();
    let cfg = CompilerConfig {
        cache_dir: None,
        ..Default::default()
    };
    let resolver = MibResolver::new(&reader, &cfg);
    let res = resolver.resolve(&["LEAF-MIB"]).unwrap();

    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);
    assert!(res.missing.is_empty(), "missing: {:?}", res.missing);

    let leaf = &res.context.modules["LEAF-MIB"];
    assert_eq!(
        leaf.objects["hop10"].oid.as_deref(),
        Some("1.3.6.1.4.1.5555.1.2.3.4.5.6.7.8.9.10")
    );
    assert_eq!(
        leaf.objects["leafScalar"].oid.as_deref(),
        Some("1.3.6.1.4.1.5555.1.2.3.4.5.6.7.8.9.10.1")
    );
    assert_eq!(
        leaf.notifications["leafNotif"].oid.as_deref(),
        Some("1.3.6.1.4.1.5555.1.2.3.4.5.6.7.8.9.10.2")
    );
    assert_eq!(
        leaf.notifications["leafTrap"].oid.as_deref(),
        Some("1.3.6.1.4.1.5555.1.2.3.4.5.6.7.8.9.10.0.7")
    );
    assert_eq!(
        leaf.objects["leafObjGroup"].oid.as_deref(),
        Some("1.3.6.1.4.1.5555.1.2.3.4.5.6.7.8.9.10.3")
    );
    assert_eq!(
        leaf.objects["leafNotifGroup"].oid.as_deref(),
        Some("1.3.6.1.4.1.5555.1.2.3.4.5.6.7.8.9.10.4")
    );
    assert_eq!(
        leaf.objects["leafCompliance"].oid.as_deref(),
        Some("1.3.6.1.4.1.5555.1.2.3.4.5.6.7.8.9.10.5")
    );
    assert_eq!(
        leaf.objects["leafAgentCap"].oid.as_deref(),
        Some("1.3.6.1.4.1.5555.1.2.3.4.5.6.7.8.9.10.6")
    );
}

#[test]
fn oid_resolution_ambiguous_provider_and_parent_cycle() {
    let mut mod_p1 = MibModule {
        name: "P1-MIB".to_owned(),
        ..Default::default()
    };
    mod_p1.objects.insert(
        "sharedRoot".to_owned(),
        MibObject {
            name: "sharedRoot".to_owned(),
            object_type: "OBJECT IDENTIFIER".to_owned(),
            oid_parent: Some("enterprises".to_owned()),
            oid_subids: vec![1],
            ..Default::default()
        },
    );

    let mut mod_p2 = MibModule {
        name: "P2-MIB".to_owned(),
        ..Default::default()
    };
    mod_p2.objects.insert(
        "sharedRoot".to_owned(),
        MibObject {
            name: "sharedRoot".to_owned(),
            object_type: "OBJECT IDENTIFIER".to_owned(),
            oid_parent: Some("enterprises".to_owned()),
            oid_subids: vec![2],
            ..Default::default()
        },
    );

    let mut consumer = MibModule {
        name: "CONS-MIB".to_owned(),
        ..Default::default()
    };
    // No explicit import for `sharedRoot` -> hits Step 4 (ambiguous closure provider!)
    consumer.objects.insert(
        "ambigChild".to_owned(),
        MibObject {
            name: "ambigChild".to_owned(),
            object_type: "OBJECT IDENTIFIER".to_owned(),
            oid_parent: Some("sharedRoot".to_owned()),
            oid_subids: vec![9],
            ..Default::default()
        },
    );
    // Self-cycle in OID parent
    consumer.objects.insert(
        "selfCycle".to_owned(),
        MibObject {
            name: "selfCycle".to_owned(),
            object_type: "OBJECT IDENTIFIER".to_owned(),
            oid_parent: Some("selfCycle".to_owned()),
            oid_subids: vec![1],
            ..Default::default()
        },
    );

    let mut ctx = ClosureContext {
        modules: BTreeMap::from([
            ("P1-MIB".to_owned(), mod_p1),
            ("P2-MIB".to_owned(), mod_p2),
            ("CONS-MIB".to_owned(), consumer),
        ]),
        aliases: BTreeMap::new(),
    };
    resolve_oids(&mut ctx);

    let c = &ctx.modules["CONS-MIB"];
    assert!(c.objects["ambigChild"].oid.is_none());
    assert_eq!(c.objects["ambigChild"].oid_path, Vec::<u32>::new());
    assert!(
        c.warnings
            .iter()
            .any(|w| w.contains("ambiguous OID parent"))
    );
    assert!(c.objects["selfCycle"].oid.is_none());
    assert!(c.warnings.iter().any(|w| w.contains("OID parent cycle")));
}

#[test]
fn cache_offline_fallback_on_mib_not_found_vs_network_error() {
    let cache_dir = TempDir::new("net_vs_notfound");
    let cache = MibCache::new(cache_dir.path(), 7);

    let cached_mod = MibModule {
        name: "REMOTE-MIB".to_owned(),
        ..Default::default()
    };
    cache
        .put(
            "REMOTE-MIB",
            &cached_mod,
            "fp-initial",
            CompileMode::Strict,
            true,
        )
        .unwrap();

    // Case 1: Reader returns MibNotFound -> MibResolver falls back to offline cache!
    let not_found_reader = MockReader::new(BTreeMap::new());
    let cfg = CompilerConfig {
        cache_dir: Some(cache_dir.path().to_path_buf()),
        ..Default::default()
    };
    let resolver_nf = MibResolver::new(&not_found_reader, &cfg);
    let res_nf = resolver_nf.resolve(&["REMOTE-MIB"]).unwrap();
    assert!(res_nf.context.modules.contains_key("REMOTE-MIB"));
    assert!(res_nf.cached_modules.contains("REMOTE-MIB"));
    assert!(res_nf.errors.is_empty());

    // Case 2: Reader returns TrishulError::Network -> NEVER fall back to stale cache!
    let mut net_responses = BTreeMap::new();
    net_responses.insert(
        "REMOTE-MIB".to_owned(),
        Err(TrishulError::Network {
            url: "https://example.com/REMOTE-MIB".to_owned(),
            status: Some(503),
            message: "service unavailable".to_owned(),
        }),
    );
    let net_reader = MockReader::new(net_responses);
    let resolver_net = MibResolver::new(&net_reader, &cfg);
    let res_net = resolver_net.resolve(&["REMOTE-MIB"]).unwrap();
    assert!(!res_net.context.modules.contains_key("REMOTE-MIB"));
    assert!(!res_net.cached_modules.contains("REMOTE-MIB"));
    assert!(matches!(
        res_net.errors.get("REMOTE-MIB"),
        Some(TrishulError::Network { .. })
    ));
}

#[test]
fn resolver_cache_hit_and_fingerprint_invalidation() {
    let mib_dir = TempDir::new("mib_src");
    let cache_dir = TempDir::new("mib_cache");

    let mib_path = mib_dir.path().join("CACHE-TEST-MIB.mib");
    fs::write(
        &mib_path,
        r#"CACHE-TEST-MIB DEFINITIONS ::= BEGIN
IMPORTS enterprises FROM SNMPv2-SMI;
myRoot OBJECT IDENTIFIER ::= { enterprises 111 }
END
"#,
    )
    .unwrap();

    let reader = FileReader::new(mib_dir.path(), 1024 * 1024).unwrap();
    let cfg = CompilerConfig {
        cache_dir: Some(cache_dir.path().to_path_buf()),
        ..Default::default()
    };
    let resolver = MibResolver::new(&reader, &cfg);

    // First run: cold compile, populates cache.
    let res1 = resolver.resolve(&["CACHE-TEST-MIB"]).unwrap();
    assert!(!res1.cached_modules.contains("CACHE-TEST-MIB"));
    assert_eq!(
        res1.context.modules["CACHE-TEST-MIB"].objects["myRoot"]
            .oid
            .as_deref(),
        Some("1.3.6.1.4.1.111")
    );

    // Second run: same source -> cache hit!
    let res2 = resolver.resolve(&["CACHE-TEST-MIB"]).unwrap();
    assert!(res2.cached_modules.contains("CACHE-TEST-MIB"));

    // Modify source -> fingerprint mismatch -> re-compiles!
    fs::write(
        &mib_path,
        r#"CACHE-TEST-MIB DEFINITIONS ::= BEGIN
IMPORTS enterprises FROM SNMPv2-SMI;
myRoot OBJECT IDENTIFIER ::= { enterprises 222 }
END
"#,
    )
    .unwrap();
    let res3 = resolver.resolve(&["CACHE-TEST-MIB"]).unwrap();
    assert!(!res3.cached_modules.contains("CACHE-TEST-MIB"));
    assert_eq!(
        res3.context.modules["CACHE-TEST-MIB"].objects["myRoot"]
            .oid
            .as_deref(),
        Some("1.3.6.1.4.1.222")
    );
}

#[cfg(feature = "binary-cache")]
#[test]
fn postcard_binary_cache_round_trip() {
    let cache_dir = TempDir::new("postcard");
    let cache = MibCache::new(cache_dir.path(), 7);
    let mut module = MibModule {
        name: "POSTCARD-MIB".to_owned(),
        ..Default::default()
    };
    module.objects.insert(
        "item1".to_owned(),
        MibObject {
            name: "item1".to_owned(),
            object_type: "OBJECT IDENTIFIER".to_owned(),
            oid_parent: Some("enterprises".to_owned()),
            oid_subids: vec![77],
            ..Default::default()
        },
    );

    cache
        .put("POSTCARD-MIB", &module, "fp-pc", CompileMode::Strict, true)
        .unwrap();

    // Remove .json so only .bin is read via postcard.
    fs::remove_file(cache.json_path("POSTCARD-MIB").unwrap()).unwrap();
    let loaded = cache
        .get("POSTCARD-MIB", "fp-pc", CompileMode::Strict, true)
        .unwrap()
        .unwrap();
    assert_eq!(loaded, module);
}

#[test]
fn misnamed_file_alias_reconciliation() {
    let dir = TempDir::new("alias");
    // File is named `OLD-ALIAS-MIB.mib`? No, FileReader scans misnamed files by header,
    // OR if `vendor_file.mib` declares `REAL-DECLARED-MIB`, requesting `REAL-DECLARED-MIB` finds it.
    // To test `requested -> declared` alias reconciliation, suppose a file is named `REQ-NAME.mib`
    // on disk while declaring `DECLARED-NAME DEFINITIONS ::= BEGIN`.
    fs::write(
        dir.path().join("REQ-NAME.mib"),
        r#"DECLARED-NAME DEFINITIONS ::= BEGIN
IMPORTS enterprises FROM SNMPv2-SMI;
aliasRoot OBJECT IDENTIFIER ::= { enterprises 888 }
END
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("CONSUMER-MIB.mib"),
        r#"CONSUMER-MIB DEFINITIONS ::= BEGIN
IMPORTS aliasRoot FROM REQ-NAME;
childNode OBJECT IDENTIFIER ::= { aliasRoot 1 }
END
"#,
    )
    .unwrap();

    let reader = FileReader::new(dir.path(), 1024 * 1024).unwrap();
    let cfg = CompilerConfig {
        cache_dir: None,
        ..Default::default()
    };
    let resolver = MibResolver::new(&reader, &cfg);
    let res = resolver.resolve(&["CONSUMER-MIB"]).unwrap();

    assert_eq!(
        res.context.aliases.get("REQ-NAME").map(String::as_str),
        Some("DECLARED-NAME")
    );
    assert!(res.context.modules.contains_key("DECLARED-NAME"));
    assert_eq!(
        res.context.modules["CONSUMER-MIB"].objects["childNode"]
            .oid
            .as_deref(),
        Some("1.3.6.1.4.1.888.1")
    );
    assert_eq!(
        res.topo.ordered,
        vec!["DECLARED-NAME".to_owned(), "CONSUMER-MIB".to_owned()]
    );
}

#[test]
fn trap_type_with_enterprise_snmp_traps_omits_zero_arc() {
    let dir = TempDir::new("snmp_traps");
    fs::write(
        dir.path().join("SNMP-TRAP-MIB.mib"),
        r#"SNMP-TRAP-MIB DEFINITIONS ::= BEGIN
IMPORTS
    TRAP-TYPE FROM RFC-1215
    snmpTraps FROM SNMPv2-MIB;

coldStartTrap TRAP-TYPE
    ENTERPRISE snmpTraps
    DESCRIPTION "Standard trap under snmpTraps"
    ::= 1
END
"#,
    )
    .unwrap();

    let reader = FileReader::new(dir.path(), 1024 * 1024).unwrap();
    let cfg = CompilerConfig {
        cache_dir: None,
        ..Default::default()
    };
    let resolver = MibResolver::new(&reader, &cfg);
    let res = resolver.resolve(&["SNMP-TRAP-MIB"]).unwrap();
    assert!(res.errors.is_empty(), "errors: {:?}", res.errors);

    let trap = &res.context.modules["SNMP-TRAP-MIB"].notifications["coldStartTrap"];
    assert_eq!(trap.oid.as_deref(), Some("1.3.6.1.6.3.1.1.5.1"));
    assert_eq!(trap.oid_path, vec![1, 3, 6, 1, 6, 3, 1, 1, 5, 1]);
}

#[test]
fn explicit_non_base_import_miss_does_not_leak_to_unrelated_provider() {
    // PROVIDER-A is explicitly imported for `targetRoot`, but does NOT define it.
    let provider_a = MibModule {
        name: "PROVIDER-A".to_owned(),
        ..Default::default()
    };

    // UNRELATED-B defines `targetRoot`, but CONSUMER-MIB never imported from UNRELATED-B.
    let mut unrelated_b = MibModule {
        name: "UNRELATED-B".to_owned(),
        ..Default::default()
    };
    unrelated_b.objects.insert(
        "targetRoot".to_owned(),
        MibObject {
            name: "targetRoot".to_owned(),
            object_type: "OBJECT IDENTIFIER".to_owned(),
            oid_parent: Some("enterprises".to_owned()),
            oid_subids: vec![999],
            ..Default::default()
        },
    );

    let mut consumer = MibModule {
        name: "CONSUMER-MIB".to_owned(),
        ..Default::default()
    };
    consumer.imports.insert(
        "PROVIDER-A".to_owned(),
        vec!["targetRoot".to_owned(), "enterprises".to_owned()],
    );
    consumer.objects.insert(
        "childFromMissingImport".to_owned(),
        MibObject {
            name: "childFromMissingImport".to_owned(),
            object_type: "OBJECT IDENTIFIER".to_owned(),
            oid_parent: Some("targetRoot".to_owned()),
            oid_subids: vec![1],
            ..Default::default()
        },
    );
    consumer.objects.insert(
        "childFromNonBaseWellKnownName".to_owned(),
        MibObject {
            name: "childFromNonBaseWellKnownName".to_owned(),
            object_type: "OBJECT IDENTIFIER".to_owned(),
            oid_parent: Some("enterprises".to_owned()),
            oid_subids: vec![2],
            ..Default::default()
        },
    );

    let mut ctx = ClosureContext {
        modules: BTreeMap::from([
            ("PROVIDER-A".to_owned(), provider_a),
            ("UNRELATED-B".to_owned(), unrelated_b),
            ("CONSUMER-MIB".to_owned(), consumer),
        ]),
        aliases: BTreeMap::new(),
    };
    resolve_oids(&mut ctx);

    let c = &ctx.modules["CONSUMER-MIB"];
    assert!(c.objects["childFromMissingImport"].oid.is_none());
    assert_eq!(
        c.objects["childFromMissingImport"].oid_path,
        Vec::<u32>::new()
    );
    assert!(c.objects["childFromNonBaseWellKnownName"].oid.is_none());
    assert_eq!(
        c.objects["childFromNonBaseWellKnownName"].oid_path,
        Vec::<u32>::new()
    );
}

#[test]
fn private_cache_does_not_touch_legacy_or_python_entries() {
    let dir = TempDir::new("producer_namespaces");
    let module = MibModule {
        name: "OWN-MIB".into(),
        ..Default::default()
    };
    let cache = MibCache::new(dir.path(), 0);
    let mut witnesses = Vec::new();
    for subdir in ["compiled", "compiled-python"] {
        let foreign = dir.path().join(subdir);
        fs::create_dir_all(&foreign).unwrap();
        for ext in ["json", "bin"] {
            let p = foreign.join(format!("OWN-MIB.{ext}"));
            fs::write(&p, b"sentinel: not Rust-owned").unwrap();
            let stamp = fs::metadata(&p).unwrap().modified().unwrap();
            witnesses.push((p, stamp));
        }
    }
    assert!(
        cache
            .get_offline_fallback("OWN-MIB", CompileMode::Strict, true)
            .unwrap()
            .is_none()
    );
    cache
        .put("OWN-MIB", &module, "fp", CompileMode::Strict, true)
        .unwrap();
    assert_eq!(cache.compiled_dir(), dir.path().join("compiled-rust"));
    assert!(
        cache
            .get_offline_fallback("OWN-MIB", CompileMode::Strict, true)
            .unwrap()
            .is_some()
    );
    assert!(
        cache
            .get_offline_fallback("OWN-MIB", CompileMode::Permissive, true)
            .unwrap()
            .is_none()
    );
    assert!(
        cache
            .get_offline_fallback("OWN-MIB", CompileMode::Strict, false)
            .unwrap()
            .is_none()
    );
    for (p, stamp) in witnesses {
        assert_eq!(fs::read(&p).unwrap(), b"sentinel: not Rust-owned");
        assert_eq!(fs::metadata(p).unwrap().modified().unwrap(), stamp);
    }
}

#[cfg(unix)]
#[test]
fn cache_accepts_linked_root_but_not_linked_producer_directory() {
    use std::os::unix::fs::symlink;
    let dir = TempDir::new("producer_links");
    let root = dir.path().join("root");
    fs::create_dir(&root).unwrap();
    let linked_root = dir.path().join("linked-root");
    symlink(&root, &linked_root).unwrap();
    let cache = MibCache::new(&linked_root, 0);
    let module = MibModule {
        name: "TEST-MIB".into(),
        ..Default::default()
    };
    cache
        .put("TEST-MIB", &module, "fp", CompileMode::Strict, true)
        .unwrap();
    assert!(
        cache
            .get_offline_fallback("TEST-MIB", CompileMode::Strict, true)
            .unwrap()
            .is_some()
    );
    let own = cache.compiled_dir();
    let sibling = root.join("compiled-python");
    fs::rename(&own, &sibling).unwrap();
    symlink(&sibling, &own).unwrap();
    assert!(!matches!(
        cache.get_offline_fallback("TEST-MIB", CompileMode::Strict, true),
        Ok(Some(_))
    ));
    assert!(
        cache
            .put("TEST-MIB", &module, "different", CompileMode::Strict, true)
            .is_err()
    );
    let bytes = fs::read(sibling.join("TEST-MIB.json")).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("\"fp\""));
}

#[test]
fn collision_cache_status_tracks_final_winner_in_both_orders() {
    for (alias, win_oid, win_cached) in [("Z-ALIAS", "1.4", false), ("A-ALIAS", "1.3", true)] {
        let dir = TempDir::new("cache_winner");
        let src = dir.path().join("source");
        fs::create_dir(&src).unwrap();
        for (name, suffix) in [("REAL-MIB", "3"), (alias, "4")] {
            fs::write(src.join(format!("{name}.mib")), format!("REAL-MIB DEFINITIONS ::= BEGIN\nroot OBJECT IDENTIFIER ::= {{ iso {suffix} }}\nEND\n")).unwrap();
        }
        let cfg = CompilerConfig {
            cache_dir: Some(dir.path().join("cache")),
            ..Default::default()
        };
        let reader = FileReader::new(&src, 1024 * 1024).unwrap();
        let resolver = MibResolver::new(&reader, &cfg).with_jobs(Some(1));
        let first = resolver.resolve(&["REAL-MIB"]).unwrap();
        assert!(!first.cached_modules.contains("REAL-MIB"));
        let both = resolver.resolve(&["REAL-MIB", alias]).unwrap();
        assert_eq!(
            both.context.modules["REAL-MIB"].objects["root"]
                .oid
                .as_deref(),
            Some(win_oid)
        );
        assert_eq!(both.cached_modules.contains("REAL-MIB"), win_cached);
    }
}

#[cfg(unix)]
#[test]
fn isolated_cache_skips_nonregular_entries_and_never_rewrites_them() {
    use std::os::unix::fs::symlink;
    let dir = TempDir::new("entry_kind");
    let cache = MibCache::new(dir.path(), 0);
    let module = MibModule {
        name: "EXAMPLE".into(),
        ..Default::default()
    };
    cache
        .put("EXAMPLE", &module, "original", CompileMode::Strict, true)
        .unwrap();
    let saved = dir.path().join("saved");
    fs::create_dir(&saved).unwrap();
    for ext in ["json", "bin"] {
        let own = cache.compiled_dir().join(format!("EXAMPLE.{ext}"));
        if own.exists() {
            let dest = saved.join(format!("EXAMPLE.{ext}"));
            fs::rename(&own, &dest).unwrap();
            symlink(&dest, &own).unwrap();
        }
    }
    assert!(!matches!(
        cache.get_offline_fallback("EXAMPLE", CompileMode::Strict, true),
        Ok(Some(_))
    ));
    assert!(
        cache
            .put("EXAMPLE", &module, "replacement", CompileMode::Strict, true)
            .is_err()
    );
    for file in fs::read_dir(saved).unwrap() {
        let file = file.unwrap();
        assert!(
            fs::symlink_metadata(cache.compiled_dir().join(file.file_name()))
                .unwrap()
                .is_symlink()
        );
    }
}

#[test]
fn invalid_cached_declared_name_misses_but_valid_alias_is_retained() {
    let root = TempDir::new("declared_name");
    let cache = MibCache::new(root.path(), 0);
    let module = MibModule {
        name: "DECLARED-MIB".into(),
        ..Default::default()
    };
    cache
        .put("ALIAS-MIB", &module, "fp", CompileMode::Strict, true)
        .unwrap();
    assert_eq!(
        cache
            .get_offline_fallback("ALIAS-MIB", CompileMode::Strict, true)
            .unwrap()
            .unwrap()
            .name,
        "DECLARED-MIB"
    );
    let path = cache.json_path("ALIAS-MIB").unwrap();
    #[cfg(feature = "binary-cache")]
    fs::remove_file(cache.bin_path("ALIAS-MIB").unwrap()).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    json["module"]["name"] = serde_json::json!("invalid name");
    fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
    assert!(
        cache
            .get("ALIAS-MIB", "fp", CompileMode::Strict, true)
            .unwrap()
            .is_none()
    );
    assert!(
        cache
            .get_offline_fallback("ALIAS-MIB", CompileMode::Strict, true)
            .unwrap()
            .is_none()
    );
    assert!(path.exists());
}

#[cfg(feature = "binary-cache")]
#[test]
fn matching_new_json_cache_hit_is_not_hidden_by_mismatching_binary_entry() {
    let root = TempDir::new("bin_json_matching");
    let cache = MibCache::new(root.path(), 0);
    let module = MibModule {
        name: "SAMPLE".into(),
        ..Default::default()
    };
    cache
        .put("SAMPLE", &module, "older", CompileMode::Strict, true)
        .unwrap();
    let path = cache.bin_path("SAMPLE").unwrap();
    let previous = fs::read(&path).unwrap();
    cache
        .put("SAMPLE", &module, "newer", CompileMode::Permissive, false)
        .unwrap();
    fs::write(&path, previous).unwrap();
    assert!(
        cache
            .get("SAMPLE", "newer", CompileMode::Permissive, false)
            .unwrap()
            .is_some()
    );
    assert!(
        cache
            .get_offline_fallback("SAMPLE", CompileMode::Permissive, false)
            .unwrap()
            .is_some()
    );
}
