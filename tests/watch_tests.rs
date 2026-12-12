//! Integration tests for debounced watch mode.

#![cfg(feature = "watch")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use trishul_smi::{
    CompileStatus, CompilerConfig, MibCompiler, MibWatcher, WatchConfig, WatchEvent,
};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn make_temp_dir(tag: &str) -> PathBuf {
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "trishul_smi_p7_watch_{tag}_{}_{seq}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

const BASE_MIB: &str = r#"
WATCH-BASE-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, Integer32
        FROM SNMPv2-SMI;

watchRoot OBJECT IDENTIFIER ::= { iso 3 6 1 4 1 99980 }

watchBaseScalar OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Base scalar."
    ::= { watchRoot 1 }
END
"#;

const APP_MIB_V1: &str = r#"
WATCH-APP-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, Integer32
        FROM SNMPv2-SMI
    watchRoot
        FROM WATCH-BASE-MIB;

watchAppScalar OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Version 1."
    ::= { watchRoot 2 }
END
"#;

const APP_MIB_V2: &str = r#"
WATCH-APP-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, Integer32
        FROM SNMPv2-SMI
    watchRoot
        FROM WATCH-BASE-MIB;

watchAppScalar OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Version 2 updated description."
    ::= { watchRoot 2 }

watchAppScalarTwo OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Added in version 2."
    ::= { watchRoot 3 }
END
"#;

const ADOPTED_MIB: &str = r#"
WATCH-EXTRA-MIB DEFINITIONS ::= BEGIN
IMPORTS
    OBJECT-TYPE, Integer32
        FROM SNMPv2-SMI
    watchRoot
        FROM WATCH-BASE-MIB;

watchExtraScalar OBJECT-TYPE
    SYNTAX Integer32
    MAX-ACCESS read-only
    STATUS current
    DESCRIPTION "Newly created MIB adopted automatically."
    ::= { watchRoot 4 }
END
"#;

#[test]
fn watch_mode_debounces_edits_tracks_closure_and_adopts_new_files() {
    let mib_dir = make_temp_dir("mibs");
    let out_dir = make_temp_dir("out");

    fs::write(mib_dir.join("WATCH-BASE-MIB.mib"), BASE_MIB).unwrap();
    fs::write(mib_dir.join("WATCH-APP-MIB.mib"), APP_MIB_V1).unwrap();
    // Non-MIB file must be ignored by sniffer.
    fs::write(mib_dir.join("README.txt"), "not a mib file\n").unwrap();

    let compiler_cfg = CompilerConfig {
        output_dir: out_dir.clone(),
        cache_dir: None,
        reproducible: true,
        poll_interval: Duration::from_millis(20),
        debounce_window: Duration::from_millis(150),
        ..CompilerConfig::default()
    };
    let compiler = MibCompiler::new(compiler_cfg)
        .add_mib_dir(&mib_dir)
        .unwrap();

    let watch_cfg = WatchConfig {
        poll_interval: Duration::from_millis(20),
        debounce_window: Duration::from_millis(150),
        watch_dirs: vec![mib_dir.clone()],
        initial_files: Vec::new(),
        initial_modules: vec!["WATCH-APP-MIB".to_owned()],
    };

    let mut watcher = MibWatcher::new(compiler, watch_cfg);
    let stop = Arc::new(AtomicBool::new(false));
    let events: Arc<Mutex<Vec<WatchEvent>>> = Arc::new(Mutex::new(Vec::new()));

    let stop_bg = Arc::clone(&stop);
    let events_bg = Arc::clone(&events);
    let handle = thread::spawn(move || {
        watcher
            .run(&stop_bg, |ev| {
                events_bg.lock().unwrap().push(ev.clone());
            })
            .unwrap()
    });

    // Wait for cycle 0 (initial compile).
    for _ in 0..200 {
        if !events.lock().unwrap().is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(events.lock().unwrap().len(), 1);
    assert!(out_dir.join("WATCH-APP-MIB.json").is_file());
    assert!(out_dir.join("WATCH-BASE-MIB.json").is_file());

    // 1. Modify WATCH-APP-MIB.mib (burst of 2 quick writes -> debounced into 1 recompile).
    thread::sleep(Duration::from_millis(20));
    fs::write(
        mib_dir.join("WATCH-APP-MIB.mib"),
        format!("{APP_MIB_V1}\n-- edit 1\n"),
    )
    .unwrap();
    thread::sleep(Duration::from_millis(10));
    fs::write(mib_dir.join("WATCH-APP-MIB.mib"), APP_MIB_V2).unwrap();

    // Wait until the watcher has recompiled the final V2 edit (tolerant of CI scheduler jitter).
    let mut updated_json = String::new();
    for _ in 0..250 {
        if events.lock().unwrap().len() >= 2
            && let Ok(content) = fs::read_to_string(out_dir.join("WATCH-APP-MIB.json"))
            && content.contains("watchAppScalarTwo")
        {
            updated_json = content;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(events.lock().unwrap().len() >= 2);
    assert!(
        updated_json.contains("watchAppScalarTwo"),
        "expected WATCH-APP-MIB.json to include watchAppScalarTwo, got: {updated_json}"
    );

    // 2. Create a brand-new MIB file in watched --mib-dir -> adopted and compiled!
    let prev_count = events.lock().unwrap().len();
    fs::write(mib_dir.join("WATCH-EXTRA-MIB.mib"), ADOPTED_MIB).unwrap();
    fs::write(mib_dir.join("notes.txt"), "still not a mib").unwrap();

    for _ in 0..250 {
        let adopted_seen = events.lock().unwrap()[prev_count..].iter().any(|ev| {
            ev.adopted_files
                .iter()
                .any(|p| p.ends_with("WATCH-EXTRA-MIB.mib"))
        });
        if adopted_seen {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    {
        let evs = events.lock().unwrap();
        assert!(
            evs.len() > prev_count,
            "expected recompile for newly adopted MIB"
        );
        let adopted_ev = evs[prev_count..]
            .iter()
            .find(|ev| {
                ev.adopted_files
                    .iter()
                    .any(|p| p.ends_with("WATCH-EXTRA-MIB.mib"))
            })
            .expect("expected WATCH-EXTRA-MIB.mib in adopted_files");
        assert!(
            adopted_ev
                .results
                .iter()
                .any(|r| r.name == "WATCH-EXTRA-MIB" && r.status == CompileStatus::Compiled)
        );
    }
    assert!(out_dir.join("WATCH-EXTRA-MIB.json").is_file());

    // 3. Clean shutdown via stop flag.
    stop.store(true, Ordering::Release);
    let summary = handle.join().unwrap();
    assert!(summary.cycles >= 3);
    assert!(summary.total_recompiles >= 2);
    assert!(summary.tracked_files.len() >= 3);

    let _ = fs::remove_dir_all(&mib_dir);
    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn watch_mode_handles_deleted_file_without_panicking() {
    let mib_dir = make_temp_dir("delete_mibs");
    let out_dir = make_temp_dir("delete_out");

    let base_path = mib_dir.join("WATCH-BASE-MIB.mib");
    let extra_path = mib_dir.join("WATCH-EXTRA-MIB.mib");
    fs::write(&base_path, BASE_MIB).unwrap();
    fs::write(&extra_path, ADOPTED_MIB).unwrap();

    let compiler_cfg = CompilerConfig {
        output_dir: out_dir.clone(),
        cache_dir: None,
        reproducible: true,
        ..CompilerConfig::default()
    };
    let compiler = MibCompiler::new(compiler_cfg)
        .add_mib_dir(&mib_dir)
        .unwrap();

    let watch_cfg = WatchConfig {
        poll_interval: Duration::from_millis(20),
        debounce_window: Duration::from_millis(30),
        watch_dirs: vec![mib_dir.clone()],
        initial_files: Vec::new(),
        initial_modules: Vec::new(),
    };

    let mut watcher = MibWatcher::new(compiler, watch_cfg);
    let init = watcher.run_initial_compile().unwrap();
    assert_eq!(init.cycle, 0);
    assert_eq!(watcher.tracked_files().len(), 2);

    // Delete WATCH-EXTRA-MIB.mib and scan + recompile cleanly.
    fs::remove_file(&extra_path).unwrap();
    let (changed, adopted) = watcher.scan_for_changes();
    assert_eq!(changed.len(), 1);
    assert_eq!(adopted, Vec::<PathBuf>::new());
    assert_eq!(watcher.tracked_files().len(), 1);

    let ev = watcher.recompile(changed, adopted).unwrap();
    assert_eq!(ev.cycle, 1);
    assert!(ev.results.iter().any(|r| r.name == "WATCH-BASE-MIB"));

    let _ = fs::remove_dir_all(&mib_dir);
    let _ = fs::remove_dir_all(&out_dir);
}
