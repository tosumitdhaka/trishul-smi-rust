//! Criterion benchmarks matching the 4 `docs/benchmarks.md` corpora:
//! - Small: 1 MIB / 25 objects
//! - Medium: 10 MIBs / 250 objects
//! - Large: 50 MIBs / 2,500 objects
//! - Heavy Single: 1 MIB / 500 objects
//!
//! Each corpus is benchmarked with both `texts=ON` and `texts=OFF`.

#![allow(missing_docs, clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fmt::Write as _;

use criterion::{BenchmarkId, Criterion, black_box, criterion_group, criterion_main};
use trishul_smi::{
    CompileMode, CompilerConfig, EmitOptions, FetchedMib, MibReader, MibResolver, TrishulError,
    emit_module_json,
};

struct MemoryCorpusReader {
    modules: BTreeMap<String, FetchedMib>,
}

impl MibReader for MemoryCorpusReader {
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError> {
        self.modules
            .get(mib_name)
            .cloned()
            .ok_or_else(|| TrishulError::MibNotFound {
                name: mib_name.to_owned(),
                searched: vec!["bench-memory".to_owned()],
            })
    }

    fn source_name(&self) -> &'static str {
        "MemoryCorpusReader"
    }
}

fn generate_mib_source(mod_index: usize, object_count: usize) -> (String, String) {
    let mod_name = format!("BENCH-MOD-{mod_index:03}-MIB");
    let root_ident = format!("benchMod{mod_index:03}");
    let enterprise_arc = 50000 + mod_index;

    let mut out = String::with_capacity(object_count * 240 + 512);
    let _ = writeln!(out, "{mod_name} DEFINITIONS ::= BEGIN");
    out.push_str(
        "IMPORTS\n    MODULE-IDENTITY, OBJECT-TYPE, Integer32, enterprises\n        FROM SNMPv2-SMI;\n\n",
    );
    let _ = writeln!(
        out,
        "{root_ident} MODULE-IDENTITY\n    LAST-UPDATED \"202601010000Z\"\n    ORGANIZATION \"Trishul Benchmark\"\n    CONTACT-INFO \"bench@example.com\"\n    DESCRIPTION \"Synthetic benchmark MIB module {mod_index}.\"\n    ::= {{ enterprises {enterprise_arc} }}\n"
    );

    for obj_idx in 1..=object_count {
        let _ = writeln!(
            out,
            "benchObj{mod_index:03}N{obj_idx:04} OBJECT-TYPE\n    SYNTAX Integer32 (0..65535)\n    MAX-ACCESS read-only\n    STATUS current\n    DESCRIPTION \"Synthetic benchmark scalar object {obj_idx} in module {mod_index}.\"\n    ::= {{ {root_ident} {obj_idx} }}\n"
        );
    }

    out.push_str("END\n");
    (mod_name, out)
}

fn build_corpus(mib_count: usize, objects_per_mib: usize) -> (MemoryCorpusReader, Vec<String>) {
    let mut modules = BTreeMap::new();
    let mut names = Vec::with_capacity(mib_count);

    for i in 0..mib_count {
        let (name, content) = generate_mib_source(i, objects_per_mib);
        let fingerprint = format!("bench:{name}:{}", content.len());
        modules.insert(
            name.clone(),
            FetchedMib {
                content,
                source_path: None,
                origin: format!("bench:{name}"),
                declared_name: Some(name.clone()),
                fingerprint,
                is_local_file: false,
            },
        );
        names.push(name);
    }

    (MemoryCorpusReader { modules }, names)
}

fn run_pipeline(reader: &MemoryCorpusReader, roots: &[String], include_texts: bool) -> usize {
    let config = CompilerConfig {
        cache_dir: None,
        no_texts: !include_texts,
        reproducible: true,
        jobs: Some(1),
        ..CompilerConfig::default()
    };
    let resolver = MibResolver::new(reader, &config);
    let root_refs: Vec<&str> = roots.iter().map(String::as_str).collect();
    let resolution = resolver.resolve(&root_refs).unwrap();

    let emit_opts = EmitOptions {
        include_texts,
        reproducible: true,
        compile_mode: CompileMode::Strict,
        ..EmitOptions::default()
    };

    let mut total_bytes = 0usize;
    for name in &resolution.topo.ordered {
        if let Some(module) = resolution.context.modules.get(name) {
            let json = emit_module_json(module, &resolution.context, &emit_opts).unwrap();
            total_bytes += json.len();
        }
    }
    total_bytes
}

fn bench_corpora(c: &mut Criterion) {
    let corpora: &[(&str, usize, usize)] = &[
        ("small_1x25", 1, 25),
        ("medium_10x250", 10, 25),
        ("large_50x2500", 50, 50),
        ("heavy_single_1x500", 1, 500),
    ];

    let mut group = c.benchmark_group("smi_compile_pipeline");
    for &(label, mibs, objs_per_mib) in corpora {
        let (reader, roots) = build_corpus(mibs, objs_per_mib);

        for (texts_label, include_texts) in [("texts_on", true), ("texts_off", false)] {
            group.bench_with_input(
                BenchmarkId::new(label, texts_label),
                &include_texts,
                |b, &inc| {
                    b.iter(|| black_box(run_pipeline(&reader, &roots, inc)));
                },
            );
        }
    }
    group.finish();
}

criterion_group!(benches, bench_corpora);
criterion_main!(benches);
