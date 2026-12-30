//! Linux-only, trusted, out-of-tree benchmark driver; not a shipped binary.
#![forbid(unsafe_code)]
use serde_json::{Value, json};
use std::{
    collections::BTreeMap, env, error::Error, fs, path::PathBuf, process::Command, time::Instant,
};
use trishul_smi::{
    CompileMode, CompileResult, CompileStatus, CompilerConfig, MibCompiler, parse_mib,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
#[derive(Debug)]
struct Oracle(String);
impl std::fmt::Display for Oracle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl Error for Oracle {}
fn oracle(ok: bool, msg: &str) -> Result<()> {
    if !ok {
        return Err(Oracle(msg.to_owned()).into());
    }
    Ok(())
}
fn require(ok: bool, msg: &str) -> Result<()> {
    if !ok {
        return Err(msg.into());
    }
    Ok(())
}

// All modules and OIDs are synthetic. Every leaf imports the provider; the
// resolver must return the provider as a dependency, not a missing or empty hit.
fn fixture(leaves: usize, points: usize) -> Result<Vec<String>> {
    fs::create_dir("sources")?;
    fs::write(
        "sources/BASE-BENCH.mib",
        "BASE-BENCH DEFINITIONS ::= BEGIN\nbenchRoot OBJECT IDENTIFIER ::= { enterprises 424242 }\nEND\n",
    )?;
    let mut roots = Vec::new();
    for i in 1..=leaves {
        let module = format!("LEAF-{i}-BENCH");
        let mut s = format!(
            "{module} DEFINITIONS ::= BEGIN\nIMPORTS benchRoot FROM BASE-BENCH;\nbranch{i} OBJECT IDENTIFIER ::= {{ benchRoot {i} }}\n"
        );
        for j in 1..=points {
            s.push_str(&format!("point{i}N{j} OBJECT-TYPE\n SYNTAX INTEGER (0..65535)\n MAX-ACCESS read-only\n STATUS current\n DESCRIPTION \"CI point {i}/{j}.\"\n ::= {{ branch{i} {j} }}\n"));
        }
        s.push_str("END\n");
        fs::write(format!("sources/{module}.mib"), s)?;
        roots.push(module);
    }
    Ok(roots)
}
fn compiler(permissive: bool, cache: bool) -> Result<MibCompiler> {
    Ok(MibCompiler::new(CompilerConfig {
        sources: vec![],
        output_dir: "objects".into(),
        cache_dir: cache.then(|| PathBuf::from("native-cache")),
        cache_ttl_days: 0,
        jobs: Some(1),
        permissive,
        reproducible: true,
        emit_manifest: true,
        emit_oid_index: true,
        ..Default::default()
    })
    .add_mib_dir("sources")?)
}
fn clock_ns() -> Result<u64> {
    // Thread scheduler runtime (ns) on Linux. This profile builds with no
    // parallel feature and confirms there is just one process thread.
    Ok(fs::read_to_string("/proc/thread-self/schedstat")?
        .split_whitespace()
        .next()
        .ok_or("no schedstat")?
        .parse()?)
}
fn peak_bytes() -> Result<u64> {
    for l in fs::read_to_string("/proc/self/status")?.lines() {
        if let Some(v) = l.strip_prefix("VmHWM:") {
            let p: Vec<_> = v.split_whitespace().collect();
            require(p.len() == 2 && p[1] == "kB", "unrecognized VmHWM")?;
            return Ok(p[0]
                .parse::<u64>()?
                .checked_mul(1024)
                .ok_or("VmHWM overflow")?);
        }
    }
    Err("VmHWM unavailable".into())
}
// Compare the complete canonical artifact documents, not just a list of exits.
// Remove only the producer_version at these artifact roots (recorded in build
// provenance). No warnings, named objects, OIDs or schema versions are erased.
fn evidence(
    results: &[CompileResult],
    roots: &[String],
    points: usize,
    cached: bool,
    offline: bool,
) -> Result<Vec<u8>> {
    let real = roots == ["IF-MIB"];
    let mut names = roots.to_vec();
    if real {
        for name in [
            "IANAifType-MIB",
            "SNMPv2-CONF",
            "SNMPv2-MIB",
            "SNMPv2-SMI",
            "SNMPv2-TC",
        ] {
            names.push(name.into());
        }
    } else {
        names.push("BASE-BENCH".into());
    }
    names.sort();
    let mut got: Vec<_> = results.iter().map(|r| r.name.clone()).collect();
    got.sort();
    oracle(got == names, "wrong/non-unique dependency closure")?;
    let mut docs = BTreeMap::new();
    let mut status = BTreeMap::new();
    let expected = if cached {
        CompileStatus::Cached
    } else {
        CompileStatus::Compiled
    };
    for r in results {
        oracle(
            r.status == expected
                && r.error.is_none()
                && r.warnings.is_empty()
                && r.missing_dependencies.is_empty()
                && r.is_dependency == !roots.contains(&r.name),
            "unexpected compile status/diagnostic/dependency",
        )?;
        let expected_origin = if offline {
            format!("cache:{}", r.name)
        } else {
            fs::canonicalize(PathBuf::from("sources").join(format!("{}.mib", r.name)))?
                .display()
                .to_string()
        };
        oracle(
            r.source_path.as_deref() == Some(expected_origin.as_str()),
            "wrong source/cache origin",
        )?;
        status.insert(
            &r.name,
            json!([
                r.status,
                r.is_dependency,
                r.warnings,
                r.missing_dependencies
            ]),
        );
    }
    let mut rows = names.clone();
    rows.push("manifest".into());
    rows.push("oid_index".into());
    oracle(
        fs::read_dir("objects")?.count() == rows.len(),
        "unexpected or missing output file",
    )?;
    for n in rows {
        let p = PathBuf::from("objects").join(format!("{n}.json"));
        oracle(
            p.symlink_metadata()?.file_type().is_file() && fs::metadata(&p)?.len() <= 8_388_608,
            "invalid artifact file",
        )?;
        let mut v: Value = serde_json::from_slice(&fs::read(p)?)?;
        oracle(
            v["generated_by"] == "trishul-smi"
                && v["generated_at"] == "1970-01-01T00:00:00Z"
                && v["producer_version"] == trishul_smi::get_producer_version()
                && v["schema_version"].is_string(),
            "bad artifact provenance",
        )?;
        v.as_object_mut()
            .ok_or("bad artifact root")?
            .remove("producer_version");
        docs.insert(n, v);
    }
    let manifest = docs["manifest"]["modules"]
        .as_array()
        .ok_or("no manifest modules")?;
    let mut manifested = Vec::new();
    for m in manifest {
        let n = m["module"].as_str().ok_or("missing manifest module")?;
        oracle(m["file"] == format!("{n}.json"), "bad manifest file")?;
        manifested.push(n.to_owned())
    }
    manifested.sort();
    oracle(manifested == names, "wrong manifest closure")?;
    let index = docs["oid_index"]["oids"].as_object().ok_or("no OID map")?;
    if real {
        let oid = "1.3.6.1.2.1.2.2.1.8";
        oracle(
            index.len() == 178
                && docs["IF-MIB"]["objects"]["ifOperStatus"]["oid"] == oid
                && index.get(oid).is_some_and(|v| {
                    v["module"] == "IF-MIB"
                        && v["object"] == "ifOperStatus"
                        && v["class"] == "objecttype"
                }),
            "invalid real closure/OID oracle",
        )?;
        return Ok(serde_json::to_vec(&(status, docs))?);
    }
    let base = "1.3.6.1.4.1.424242";
    oracle(
        index.len() == 1 + roots.len() * (1 + points),
        "wrong OID index size",
    )?;
    oracle(
        docs["BASE-BENCH"]["objects"]["benchRoot"]["oid"] == base
            && index
                .get(base)
                .is_some_and(|x| x["module"] == "BASE-BENCH" && x["object"] == "benchRoot"),
        "unresolved or wrong base OID",
    )?;
    for (ix, n) in roots.iter().enumerate() {
        let i = ix + 1;
        let obs = docs[n]["objects"]
            .as_object()
            .ok_or("missing module objects")?;
        oracle(
            docs[n]["module"] == n.as_str() && obs.len() == points + 1,
            "bad leaf object count",
        )?;
        for j in 0..=points {
            let (name, oid) = if j == 0 {
                (format!("branch{i}"), format!("{base}.{i}"))
            } else {
                (format!("point{i}N{j}"), format!("{base}.{i}.{j}"))
            };
            oracle(
                obs.get(&name).is_some_and(|x| x["oid"] == oid)
                    && index
                        .get(&oid)
                        .is_some_and(|x| x["object"] == name && x["module"] == n.as_str()),
                "wrong or missing resolved object/index",
            )?;
        }
    }
    Ok(serde_json::to_vec(&(status, docs))?)
}
// This profile uses the JSON cache, not the optional binary-cache feature.
// Validate each entry before measuring and ensure no warm/offline call rewrote it.
fn cache_files() -> Result<Vec<PathBuf>> {
    let mut dirs = vec![PathBuf::from("native-cache")];
    let mut files = Vec::new();
    let mut count = 0;
    while let Some(dir) = dirs.pop() {
        for item in fs::read_dir(dir)? {
            let item = item?;
            count += 1;
            require(count <= 128, "cache tree limit")?;
            let path = item.path();
            let typ = item.file_type()?;
            if typ.is_dir() {
                dirs.push(path);
            } else {
                require(
                    typ.is_file()
                        && path.extension().is_some_and(|s| s == "json")
                        && item.metadata()?.len() <= 4_194_304,
                    "unknown native cache format",
                )?;
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}
fn cache_proof(perm: bool, roots: &[String]) -> Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut names = roots.to_vec();
    names.push("BASE-BENCH".into());
    names.sort();
    let mut found = Vec::new();
    let mut proof = Vec::new();
    for p in cache_files()? {
        let name = p
            .file_stem()
            .and_then(|x| x.to_str())
            .ok_or("cache module name")?
            .to_string();
        require(names.contains(&name), "unknown native cache content")?;
        let b = fs::read(&p)?;
        let data: Value = serde_json::from_slice(&b)?;
        let src = PathBuf::from("sources").join(format!("{name}.mib"));
        let h = Command::new("/usr/bin/sha256sum").arg(src).output()?;
        require(h.status.success(), "source hash unavailable")?;
        let hash = String::from_utf8(h.stdout)?
            .split_whitespace()
            .next()
            .ok_or("no hash")?
            .to_owned();
        require(
            data["source_fingerprint"] == hash
                && data["module"]["name"] == name
                && data["compile_mode"] == if perm { "Permissive" } else { "Strict" }
                && data["include_texts"] == true,
            "unrecognized cache identity/mode/fingerprint",
        )?;
        found.push(name);
        proof.push((p, b));
    }
    found.sort();
    oracle(names == found, "wrong native cache closure")?;
    Ok(proof)
}
fn run() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.len() == 2 && args[0] == "--prime-medium" {
        require(
            matches!(args[1].as_str(), "strict" | "permissive"),
            "unknown prime mode",
        )?;
        let roots: Vec<String> = (1..=10).map(|i| format!("LEAF-{i}-BENCH")).collect();
        let result = compiler(args[1] == "permissive", true)?.compile_modules(&roots)?;
        evidence(&result, &roots, 25, false, false)?;
        return Ok(());
    }
    let (fixtures, a) = if args.first().is_some_and(|s| s == "--fixtures") && args.len() == 6 {
        (Some(PathBuf::from(&args[1])), &args[2..])
    } else {
        (None, &args[..])
    };
    require(
        a.len() == 4 && a[0] == "--case" && a[2] == "--reps",
        "expected --case CASE --reps N",
    )?;
    let (panel, mode) = a[1].rsplit_once('-').ok_or("bad case")?;
    require(matches!(mode, "strict" | "permissive"), "bad mode")?;
    let (leaves, points, warm, offline) = match panel {
        "cold-small" => (1, 25, false, false),
        "cold-medium" => (10, 25, false, false),
        "warm-medium" => (10, 25, true, false),
        "offline-medium" => (10, 25, true, true),
        "ifmib-real" => (0, 0, false, false),
        "sentinel-warm" if mode == "permissive" => (10, 25, true, false),
        _ => return Err("unknown case".into()),
    };
    let reps: usize = a[3].parse()?;
    require((1..=512).contains(&reps), "invalid reps")?;
    let perm = mode == "permissive";
    require(
        fs::read_dir("/proc/self/task")?.count() == 1,
        "native CPU profile requires one thread",
    )?;
    require(
        parse_mib(
            "NOT A MIB",
            if perm {
                CompileMode::Permissive
            } else {
                CompileMode::Strict
            },
        )
        .is_err(),
        "negative parsing control failed",
    )?;
    let real = panel == "ifmib-real";
    let roots = if real {
        let dir = fixtures.ok_or("real fixtures not supplied")?;
        fs::create_dir("sources")?;
        for n in [
            "IF-MIB",
            "SNMPv2-SMI",
            "SNMPv2-TC",
            "SNMPv2-CONF",
            "SNMPv2-MIB",
            "IANAifType-MIB",
        ] {
            let file = format!("{n}.mib");
            fs::copy(dir.join(&file), PathBuf::from("sources").join(file))?;
        }
        vec!["IF-MIB".to_owned()]
    } else {
        fixture(leaves, points)?
    };
    let units = if real { 178 } else { 1 + leaves * (1 + points) };
    if warm {
        // The priming compiler runs in its own native process. Its RSS and
        // CPU never enter this process's VmHWM or native compile-call timer.
        let status = Command::new(env::current_exe()?)
            .arg("--prime-medium")
            .arg(mode)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        require(status.success(), "native cache priming unavailable")?;
    }
    let cached = if warm {
        Some(cache_proof(perm, &roots)?)
    } else {
        None
    };
    if offline {
        fs::remove_dir_all("sources")?;
        fs::create_dir("sources")?;
    }

    let mut semantic = None;
    let (mut cpu, mut wall) = (0u64, 0u128);
    for _ in 0..reps {
        if std::path::Path::new("objects").exists() {
            fs::remove_dir_all("objects")?
        }
        // A new FileReader prevents header-index reuse across iterations.
        let c = compiler(perm, warm)?;
        let cpu0 = clock_ns()?;
        let t = Instant::now();
        let result = c.compile_modules(&roots)?;
        wall += t.elapsed().as_nanos();
        cpu += clock_ns()?.checked_sub(cpu0).ok_or("clock reversed")?;
        let e = evidence(&result, &roots, points, warm, offline)?;
        if let Some(prev) = &semantic {
            require(prev == &e, "semantic drift between repetitions")?
        } else {
            semantic = Some(e)
        }
    }
    if let Some(proof) = cached {
        let files = cache_files()?;
        oracle(files.len() == proof.len(), "cache inventory changed")?;
        for ((p, b), f) in proof.into_iter().zip(files) {
            oracle(p == f && fs::read(p)? == b, "cache reprime or mutation")?;
        }
    }
    fs::write("receipt-content", semantic.ok_or("no samples")?)?;
    let h = Command::new("/usr/bin/sha256sum")
        .arg("receipt-content")
        .output()?;
    require(h.status.success(), "sha256sum failed")?;
    let raw = String::from_utf8(h.stdout)?;
    let sha = raw.split_whitespace().next().ok_or("absent checksum")?;
    require(
        sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "bad checksum",
    )?;
    println!(
        "{}",
        json!({"semantic_sha256":sha,"units":reps*units,"reps":reps,"native_cpu_ns":cpu,"native_wall_ns":wall,"peak_rss_bytes":peak_bytes()?})
    );
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("benchmark worker: {e}");
        std::process::exit(if e.downcast_ref::<Oracle>().is_some() {
            42
        } else {
            2
        });
    }
}
