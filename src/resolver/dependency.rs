//! Layer 4: Dependency graph construction, deterministic Kahn's min-heap
//! topological sorting, and Tarjan's strongly connected components (SCC) cycle detection.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use crate::model::{MibModule, TopoResult};

/// Builds a directed dependency graph from loaded MIB modules.
///
/// Each key `M` maps to the set of modules that `M` directly `IMPORTS` from
/// (reconciled through `aliases` and filtered to modules present in `modules`).
#[must_use]
pub fn build_dependency_graph(
    modules: &BTreeMap<String, MibModule>,
    aliases: &BTreeMap<String, String>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut graph = BTreeMap::new();
    for (name, module) in modules {
        let mut deps = BTreeSet::new();
        for imported_mod in module.imports.keys() {
            let resolved = aliases
                .get(imported_mod)
                .map_or(imported_mod.as_str(), String::as_str);
            if modules.contains_key(resolved) {
                deps.insert(resolved.to_owned());
            }
        }
        graph.insert(name.clone(), deps);
    }
    graph
}

/// Computes a deterministic topological ordering of `graph` using Kahn's algorithm
/// with a min-heap (`BinaryHeap<Reverse<String>>`).
///
/// Dependencies appear before the modules that depend on them. If the graph
/// contains cycles, any remaining cyclic nodes are appended in deterministic
/// lexicographical order so every node appears exactly once.
#[must_use]
pub fn topological_sort(graph: &BTreeMap<String, BTreeSet<String>>) -> Vec<String> {
    let mut universe = BTreeSet::new();
    for (node, deps) in graph {
        universe.insert(node.clone());
        for dep in deps {
            universe.insert(dep.clone());
        }
    }

    let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for node in &universe {
        let deps_count = graph.get(node).map_or(0, BTreeSet::len);
        in_degree.insert(node.clone(), deps_count);
        dependents.entry(node.clone()).or_default();
        if let Some(deps) = graph.get(node) {
            for dep in deps {
                dependents
                    .entry(dep.clone())
                    .or_default()
                    .insert(node.clone());
            }
        }
    }

    let mut heap: BinaryHeap<Reverse<String>> = in_degree
        .iter()
        .filter_map(|(node, &deg)| {
            if deg == 0 {
                Some(Reverse(node.clone()))
            } else {
                None
            }
        })
        .collect();

    let mut ordered = Vec::with_capacity(universe.len());
    let mut visited = BTreeSet::new();

    while let Some(Reverse(u)) = heap.pop() {
        if !visited.insert(u.clone()) {
            continue;
        }
        ordered.push(u.clone());

        if let Some(children) = dependents.get(&u) {
            for v in children {
                if let Some(deg) = in_degree.get_mut(v) {
                    *deg = deg.saturating_sub(1);
                    if *deg == 0 {
                        heap.push(Reverse(v.clone()));
                    }
                }
            }
        }
    }

    // Non-aborting fallback for nodes trapped in or downstream of cycles.
    if ordered.len() < universe.len() {
        for node in universe {
            if visited.insert(node.clone()) {
                ordered.push(node);
            }
        }
    }

    ordered
}

/// Detects all dependency cycles in `graph` using Tarjan's strongly connected
/// components (SCC) algorithm.
///
/// Returns both multi-node cycles and self-loops, with each cycle sorted
/// lexicographically and the outer list sorted deterministically.
#[must_use]
pub fn find_cycles(graph: &BTreeMap<String, BTreeSet<String>>) -> Vec<Vec<String>> {
    struct TarjanState<'a> {
        graph: &'a BTreeMap<String, BTreeSet<String>>,
        index: usize,
        indices: BTreeMap<String, usize>,
        lowlink: BTreeMap<String, usize>,
        on_stack: BTreeSet<String>,
        stack: Vec<String>,
        cycles: Vec<Vec<String>>,
    }

    impl TarjanState<'_> {
        fn strongconnect(&mut self, v: &str) {
            let v_idx = self.index;
            self.indices.insert(v.to_owned(), v_idx);
            self.lowlink.insert(v.to_owned(), v_idx);
            self.index += 1;
            self.stack.push(v.to_owned());
            self.on_stack.insert(v.to_owned());

            if let Some(neighbors) = self.graph.get(v) {
                for w in neighbors {
                    if !self.indices.contains_key(w) {
                        self.strongconnect(w);
                        let w_low = self.lowlink.get(w).copied().unwrap_or(usize::MAX);
                        if let Some(v_low) = self.lowlink.get_mut(v)
                            && w_low < *v_low
                        {
                            *v_low = w_low;
                        }
                    } else if self.on_stack.contains(w) {
                        let w_idx = self.indices.get(w).copied().unwrap_or(usize::MAX);
                        if let Some(v_low) = self.lowlink.get_mut(v)
                            && w_idx < *v_low
                        {
                            *v_low = w_idx;
                        }
                    }
                }
            }

            let v_low = self.lowlink.get(v).copied().unwrap_or(usize::MAX);
            if v_low == v_idx {
                let mut scc = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack.remove(&w);
                    let done = w == v;
                    scc.push(w);
                    if done {
                        break;
                    }
                }

                let is_self_loop = scc.len() == 1
                    && self
                        .graph
                        .get(&scc[0])
                        .is_some_and(|deps| deps.contains(&scc[0]));

                if scc.len() > 1 || is_self_loop {
                    scc.sort();
                    self.cycles.push(scc);
                }
            }
        }
    }

    let mut universe = BTreeSet::new();
    for (node, deps) in graph {
        universe.insert(node.clone());
        for dep in deps {
            universe.insert(dep.clone());
        }
    }

    let mut state = TarjanState {
        graph,
        index: 0,
        indices: BTreeMap::new(),
        lowlink: BTreeMap::new(),
        on_stack: BTreeSet::new(),
        stack: Vec::new(),
        cycles: Vec::new(),
    };

    for node in universe {
        if !state.indices.contains_key(&node) {
            state.strongconnect(&node);
        }
    }

    state.cycles.sort();
    state.cycles
}

/// Computes both the deterministic topological ordering and any Tarjan SCC cycles.
#[must_use]
pub fn topological_sort_with_cycles(graph: &BTreeMap<String, BTreeSet<String>>) -> TopoResult {
    TopoResult {
        ordered: topological_sort(graph),
        cycles: find_cycles(graph),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_graph(edges: &[(&str, &[&str])]) -> BTreeMap<String, BTreeSet<String>> {
        let mut g = BTreeMap::new();
        for (node, deps) in edges {
            let set = deps.iter().map(|d| (*d).to_owned()).collect();
            g.insert((*node).to_owned(), set);
        }
        g
    }

    #[test]
    fn kahn_min_heap_is_deterministic_lexicographically() {
        // Z depends on nothing, A depends on nothing, M depends on Z and A.
        let g = make_graph(&[
            ("Z-MIB", &[]),
            ("A-MIB", &[]),
            ("M-MIB", &["Z-MIB", "A-MIB"]),
        ]);
        let res = topological_sort_with_cycles(&g);
        assert_eq!(res.cycles, Vec::<Vec<String>>::new());
        assert_eq!(res.ordered, vec!["A-MIB", "Z-MIB", "M-MIB"]);
    }

    #[test]
    fn tarjan_detects_multi_node_and_self_loop_cycles() {
        let g = make_graph(&[
            ("A", &["B"]),
            ("B", &["C"]),
            ("C", &["A"]),
            ("SELF", &["SELF"]),
            ("LEAF", &["A"]),
        ]);
        let res = topological_sort_with_cycles(&g);
        assert_eq!(
            res.cycles,
            vec![
                vec!["A".to_owned(), "B".to_owned(), "C".to_owned()],
                vec!["SELF".to_owned()],
            ]
        );
        // Non-aborting: all 5 nodes are still present in `ordered`.
        assert_eq!(res.ordered.len(), 5);
    }

    #[test]
    fn build_dependency_graph_reconciles_aliases() {
        let mut m1 = MibModule {
            name: "DECLARED-BASE".to_owned(),
            ..Default::default()
        };
        m1.imports.clear();

        let mut m2 = MibModule {
            name: "APP-MIB".to_owned(),
            ..Default::default()
        };
        m2.imports
            .insert("REQUESTED-BASE".to_owned(), vec!["foo".to_owned()]);
        m2.imports
            .insert("SNMPv2-SMI".to_owned(), vec!["enterprises".to_owned()]);

        let modules =
            BTreeMap::from([("DECLARED-BASE".to_owned(), m1), ("APP-MIB".to_owned(), m2)]);
        let aliases = BTreeMap::from([("REQUESTED-BASE".to_owned(), "DECLARED-BASE".to_owned())]);

        let graph = build_dependency_graph(&modules, &aliases);
        assert_eq!(
            graph.get("APP-MIB"),
            Some(&BTreeSet::from(["DECLARED-BASE".to_owned()]))
        );
        assert_eq!(graph.get("DECLARED-BASE"), Some(&BTreeSet::new()));
    }
}
