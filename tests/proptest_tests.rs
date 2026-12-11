//! Property-based tests verifying no-panic invariants, name validation,
//! topological sort determinism, and numeric OID sorting invariants.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use serde_json::Value;
use trishul_smi::parser::lexer::{Lexer, decode_bytes_lossy};
use trishul_smi::parser::preprocessor::strip_macros;
use trishul_smi::{
    CompileMode, JsonArtifactMetadata, JsonModuleArtifact, MibModule, MibObject, build_oid_index,
    format_oid, is_mib_source, parse_mib, topological_sort, validate_mib_name,
};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn lexer_never_panics_on_arbitrary_bytes(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        let decoded = decode_bytes_lossy(&bytes);
        let _ = Lexer::new(decoded.as_bytes()).tokenize();
        let _ = is_mib_source(&decoded);
        let _ = strip_macros(&decoded);
    }

    #[test]
    fn parser_never_panics_on_arbitrary_utf8(src in ".*") {
        let _ = parse_mib(&src, CompileMode::Strict);
        let _ = parse_mib(&src, CompileMode::Permissive);
    }

    #[test]
    fn parser_never_stack_overflows_on_deeply_nested_delimiters(
        depth in 1usize..400,
        open in prop_oneof![Just('{'), Just('('), Just('[')],
    ) {
        let close = match open {
            '{' => '}',
            '(' => ')',
            _ => ']',
        };
        let mut s = String::from("DEEP-MIB DEFINITIONS ::= BEGIN\nfoo OBJECT-TYPE SYNTAX ");
        for _ in 0..depth {
            s.push(open);
        }
        s.push_str(" INTEGER ");
        for _ in 0..depth {
            s.push(close);
        }
        s.push_str("\nEND\n");
        let _ = parse_mib(&s, CompileMode::Strict);
        let _ = parse_mib(&s, CompileMode::Permissive);
    }

    #[test]
    fn validate_mib_name_accepts_valid_identifiers(
        first in "[A-Za-z0-9]",
        rest in "[A-Za-z0-9_-]{0,60}",
    ) {
        let name = format!("{first}{rest}");
        prop_assert!(validate_mib_name(&name).is_ok(), "unexpectedly rejected {name}");
    }

    #[test]
    fn validate_mib_name_rejects_traversal_and_separators(
        prefix in "[A-Za-z0-9]{1,8}",
        bad in prop_oneof![Just("/"), Just("\\"), Just(".."), Just("\0"), Just("\n"), Just(" ")],
        suffix in "[A-Za-z0-9]{0,8}",
    ) {
        let name = format!("{prefix}{bad}{suffix}");
        prop_assert!(validate_mib_name(&name).is_err(), "unexpectedly accepted {name:?}");
    }

    #[test]
    fn kahn_topological_sort_is_deterministic_across_edge_orders(
        node_count in 2usize..12,
        raw_edges in prop::collection::vec((0usize..12, 0usize..12), 0..30),
        reverse_insert in any::<bool>(),
    ) {
        let mut graph_a: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut graph_b: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for i in 0..node_count {
            let name = format!("MOD-{i:02}");
            graph_a.insert(name.clone(), BTreeSet::new());
            graph_b.insert(name, BTreeSet::new());
        }

        // Only add DAG edges (u < v) so both graphs are acyclic.
        let dag_edges: Vec<(usize, usize)> = raw_edges
            .into_iter()
            .filter_map(|(a, b)| {
                let u = a % node_count;
                let v = b % node_count;
                if u < v { Some((u, v)) } else { None }
            })
            .collect();

        for &(u, v) in &dag_edges {
            graph_a
                .get_mut(&format!("MOD-{v:02}"))
                .unwrap()
                .insert(format!("MOD-{u:02}"));
        }

        if reverse_insert {
            for &(u, v) in dag_edges.iter().rev() {
                graph_b
                    .get_mut(&format!("MOD-{v:02}"))
                    .unwrap()
                    .insert(format!("MOD-{u:02}"));
            }
        } else {
            for &(u, v) in &dag_edges {
                graph_b
                    .get_mut(&format!("MOD-{v:02}"))
                    .unwrap()
                    .insert(format!("MOD-{u:02}"));
            }
        }

        let order_a = topological_sort(&graph_a);
        let order_b = topological_sort(&graph_b);
        prop_assert_eq!(&order_a, &order_b);
        prop_assert_eq!(order_a.len(), node_count);

        // Verify every dependency appears before its dependent.
        let pos: BTreeMap<&str, usize> = order_a
            .iter()
            .enumerate()
            .map(|(idx, n)| (n.as_str(), idx))
            .collect();
        for (node, deps) in &graph_a {
            for dep in deps {
                prop_assert!(pos[dep.as_str()] < pos[node.as_str()]);
            }
        }
    }

    #[test]
    fn oid_format_and_numeric_index_sorting_invariants(
        arcs_list in prop::collection::vec(prop::collection::vec(0u32..250, 2..6), 1..20)
    ) {
        let mut module = MibModule {
            name: "PROP-OID-MIB".to_owned(),
            ..MibModule::default()
        };

        for (i, arcs) in arcs_list.iter().enumerate() {
            let formatted = format_oid(arcs);
            let parsed_back: Vec<u32> = formatted
                .split('.')
                .map(|s| s.parse::<u32>().unwrap())
                .collect();
            prop_assert_eq!(&parsed_back, arcs);

            let obj_name = format!("obj{i}");
            module.objects.insert(
                obj_name.clone(),
                MibObject {
                    name: obj_name,
                    oid: Some(formatted),
                    oid_path: arcs.clone(),
                    object_type: "OBJECT-TYPE".to_owned(),
                    ..MibObject::default()
                },
            );
        }

        let metadata = JsonArtifactMetadata::new(true);
        let artifact = JsonModuleArtifact {
            module: module.name.clone(),
            file: "PROP-OID-MIB.json".to_owned(),
            module_data: module,
        };
        let index = build_oid_index(&metadata, &[artifact]).unwrap();
        let json_str = String::from_utf8(index.bytes).unwrap();
        let parsed: Value = serde_json::from_str(&json_str).unwrap();

        // Extract OID keys in emitted JSON order from the raw text to verify numeric key ordering.
        let mut emitted_oids: Vec<Vec<u32>> = Vec::new();
        let oids_obj = parsed["oids"].as_object().unwrap();
        let mut in_oids = false;
        for line in json_str.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("\"oids\":") {
                in_oids = true;
                continue;
            }
            if in_oids && trimmed == "}" {
                break;
            }
            if in_oids
                && let Some(rest) = trimmed.strip_prefix('"')
                && let Some((key, after)) = rest.split_once("\": {")
                && after.is_empty()
                && oids_obj.contains_key(key)
            {
                let tuple: Vec<u32> = key
                    .split('.')
                    .map(|p| p.parse::<u32>().unwrap())
                    .collect();
                emitted_oids.push(tuple);
            }
        }

        prop_assert_eq!(emitted_oids.len(), oids_obj.len());
        for pair in emitted_oids.windows(2) {
            prop_assert!(
                pair[0] <= pair[1],
                "OID index not numerically sorted: {:?} > {:?}",
                pair[0],
                pair[1]
            );
        }
    }
}
