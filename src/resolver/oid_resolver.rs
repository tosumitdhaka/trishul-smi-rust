//! Layer 4: O(N) BFS parent-chain OID resolution across a loaded module closure.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::Write as _;

use crate::constants::{BASE_MIBS, WELL_KNOWN_OIDS};
use crate::model::{ClosureContext, MibModule, MibObject};

/// Compact non-allocating OID suffix representation for BFS resolution.
enum OidSuffix<'a> {
    Slice(&'a [u32]),
    Trap1(u32),
    Trap2(u32),
}

impl OidSuffix<'_> {
    const fn len(&self) -> usize {
        match self {
            Self::Slice(s) => s.len(),
            Self::Trap1(_) => 1,
            Self::Trap2(_) => 2,
        }
    }

    fn extend_into(&self, dst: &mut Vec<u32>) {
        match *self {
            Self::Slice(s) => dst.extend_from_slice(s),
            Self::Trap1(n) => dst.push(n),
            Self::Trap2(n) => {
                dst.push(0);
                dst.push(n);
            }
        }
    }

    fn to_vec(&self) -> Vec<u32> {
        let mut out = Vec::with_capacity(self.len());
        self.extend_into(&mut out);
        out
    }
}

/// Borrowed internal node representation for O(N) BFS OID resolution.
struct OidNodeRef<'a> {
    module_idx: usize,
    module_name: &'a str,
    object_name: &'a str,
    parent_symbol: Option<&'a str>,
    suffix: OidSuffix<'a>,
    is_root: bool,
}

/// Resolves OIDs for all objects and notifications across `ctx.modules` in O(N) time
/// using a BFS parent-chain traversal.
///
/// Parent resolution precedence for a symbol `(module, parent_sym)`:
/// 1. Local module definition (`objects` or `notifications` in `module`)
/// 2. Explicit `IMPORTS` (reconciled via `ctx.aliases`)
/// 3. The 21 [`WELL_KNOWN_OIDS`] roots
/// 4. Unique closure provider across all loaded modules (ambiguous providers are
///    left unresolved with a warning on `module.warnings`)
///
/// Handles `TRAP-TYPE` (`ENTERPRISE snmpTraps` -> `snmpTraps.<trap_number>`,
/// enterprise-specific traps -> `enterprise.0.<trap_number>`)
/// as well as `OBJECT IDENTIFIER`, `OBJECT-TYPE`, `MODULE-IDENTITY`, `OBJECT-IDENTITY`,
/// `NOTIFICATION-TYPE`, `OBJECT-GROUP`, `NOTIFICATION-GROUP`, `MODULE-COMPLIANCE`,
/// and `AGENT-CAPABILITIES`.
///
/// Guards against OID parent cycles so resolution always terminates in O(N) time.
#[allow(clippy::too_many_lines)]
pub fn resolve_oids(ctx: &mut ClosureContext) {
    let (mut resolved, mut module_warnings) = {
        let well_known: HashMap<&str, &[u32]> = WELL_KNOWN_OIDS.iter().copied().collect();

        let estimated_nodes: usize = ctx
            .modules
            .values()
            .map(|m| m.objects.len() + m.notifications.len())
            .sum();

        let mut modules_vec: Vec<&MibModule> = Vec::with_capacity(ctx.modules.len());
        let mut nodes: Vec<OidNodeRef<'_>> = Vec::with_capacity(estimated_nodes);
        let mut by_mod_sym: HashMap<(&str, &str), usize> = HashMap::with_capacity(estimated_nodes);
        let mut by_sym: HashMap<&str, Vec<usize>> = HashMap::with_capacity(estimated_nodes);

        for (mod_idx, (mod_name, module)) in ctx.modules.iter().enumerate() {
            let mod_name_str = mod_name.as_str();
            modules_vec.push(module);
            for (obj_name, obj) in &module.objects {
                let obj_name_str = obj_name.as_str();
                let idx = push_node(&mut nodes, mod_idx, mod_name_str, obj_name_str, obj);
                by_mod_sym
                    .entry((mod_name_str, obj_name_str))
                    .or_insert(idx);
                by_sym.entry(obj_name_str).or_default().push(idx);
            }
            for (notif_name, notif) in &module.notifications {
                let notif_name_str = notif_name.as_str();
                let idx = push_node(&mut nodes, mod_idx, mod_name_str, notif_name_str, notif);
                by_mod_sym
                    .entry((mod_name_str, notif_name_str))
                    .or_insert(idx);
                by_sym.entry(notif_name_str).or_default().push(idx);
            }
        }

        let n = nodes.len();
        let mut resolved: Vec<Option<Vec<u32>>> = vec![None; n];
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
        let mut parent_of: Vec<Option<usize>> = vec![None; n];
        let mut queue: VecDeque<usize> = VecDeque::new();
        let mut module_warnings: BTreeMap<usize, Vec<String>> = BTreeMap::new();

        for (i, node) in nodes.iter().enumerate() {
            if node.is_root {
                resolved[i] = Some(node.suffix.to_vec());
                queue.push_back(i);
                continue;
            }

            let Some(parent_sym) = node.parent_symbol else {
                continue;
            };

            // 1. Local module definition
            if let Some(&p_idx) = by_mod_sym.get(&(node.module_name, parent_sym)) {
                children[p_idx].push(i);
                parent_of[i] = Some(p_idx);
                continue;
            }

            // 2. Explicit IMPORTS (via alias reconciliation)
            let mut import_match: Option<usize> = None;
            let mut imported_from_non_base = false;
            let module = modules_vec[node.module_idx];
            for (imp_mod, syms) in &module.imports {
                if syms.iter().any(|s| s == parent_sym) {
                    let target_mod = ctx
                        .aliases
                        .get(imp_mod)
                        .map_or(imp_mod.as_str(), String::as_str);
                    if let Some(&p_idx) = by_mod_sym.get(&(target_mod, parent_sym)) {
                        import_match = Some(p_idx);
                        break;
                    }
                    if !BASE_MIBS.contains(&target_mod) && !BASE_MIBS.contains(&imp_mod.as_str()) {
                        imported_from_non_base = true;
                    }
                }
            }
            if let Some(p_idx) = import_match {
                children[p_idx].push(i);
                parent_of[i] = Some(p_idx);
                continue;
            }
            if imported_from_non_base {
                // Explicitly imported from a non-base module that lacks `parent_sym`:
                // do not fall through to WELL_KNOWN_OIDS or unrelated closure providers.
                continue;
            }

            // 3. WELL_KNOWN_OIDS (21 roots)
            if let Some(&wk_path) = well_known.get(parent_sym) {
                let mut path = Vec::with_capacity(wk_path.len() + node.suffix.len());
                path.extend_from_slice(wk_path);
                node.suffix.extend_into(&mut path);
                resolved[i] = Some(path);
                queue.push_back(i);
                continue;
            }

            // 4. Unique closure provider (deduplicated by provider module name)
            if let Some(candidates) = by_sym.get(parent_sym) {
                let mut distinct_providers: BTreeMap<&str, usize> = BTreeMap::new();
                for &idx in candidates {
                    distinct_providers
                        .entry(nodes[idx].module_name)
                        .or_insert(idx);
                }
                if distinct_providers.len() == 1 {
                    if let Some(&p_idx) = distinct_providers.values().next() {
                        children[p_idx].push(i);
                        parent_of[i] = Some(p_idx);
                    }
                } else if distinct_providers.len() > 1 {
                    let providers: Vec<&str> = distinct_providers.keys().copied().collect();
                    module_warnings
                        .entry(node.module_idx)
                        .or_default()
                        .push(format!(
                            "ambiguous OID parent '{parent_sym}' for '{}' (providers: {})",
                            node.object_name,
                            providers.join(", ")
                        ));
                }
            }
        }

        // O(N) BFS propagation from all root-resolved nodes.
        while let Some(p_idx) = queue.pop_front() {
            if children[p_idx].is_empty() {
                continue;
            }
            let Some(parent_path) = resolved[p_idx].clone() else {
                continue;
            };
            for &child_idx in &children[p_idx] {
                if resolved[child_idx].is_some() {
                    continue;
                }
                let suffix = &nodes[child_idx].suffix;
                let mut full_path = Vec::with_capacity(parent_path.len() + suffix.len());
                full_path.extend_from_slice(&parent_path);
                suffix.extend_into(&mut full_path);
                resolved[child_idx] = Some(full_path);
                queue.push_back(child_idx);
            }
        }

        // Detect OID parent cycles among unresolved nodes for diagnostics (O(N) total).
        let mut cycle_checked = vec![false; n];
        for start in 0..n {
            if resolved[start].is_some() || cycle_checked[start] || parent_of[start].is_none() {
                continue;
            }
            let mut path_seen = BTreeSet::new();
            let mut cur = Some(start);
            while let Some(idx) = cur {
                if !path_seen.insert(idx) {
                    module_warnings
                        .entry(nodes[start].module_idx)
                        .or_default()
                        .push(format!(
                            "OID parent cycle detected involving '{}'",
                            nodes[start].object_name
                        ));
                    break;
                }
                if cycle_checked[idx] {
                    break;
                }
                cycle_checked[idx] = true;
                cur = parent_of[idx];
            }
        }

        (resolved, module_warnings)
    };

    // Write back resolved OIDs and warnings into ClosureContext in identical deterministic order.
    let mut node_idx = 0usize;
    for (mod_idx, module) in ctx.modules.values_mut().enumerate() {
        for obj in module.objects.values_mut() {
            if let Some(path) = resolved.get_mut(node_idx).and_then(Option::take) {
                obj.oid = Some(format_oid(&path));
                obj.oid_path = path;
            } else {
                obj.oid = None;
                obj.oid_path.clear();
            }
            node_idx += 1;
        }
        for notif in module.notifications.values_mut() {
            if let Some(path) = resolved.get_mut(node_idx).and_then(Option::take) {
                notif.oid = Some(format_oid(&path));
                notif.oid_path = path;
            } else {
                notif.oid = None;
                notif.oid_path.clear();
            }
            node_idx += 1;
        }
        if let Some(warnings) = module_warnings.remove(&mod_idx) {
            module.warnings.extend(warnings);
        }
    }
}

fn push_node<'a>(
    nodes: &mut Vec<OidNodeRef<'a>>,
    module_idx: usize,
    mod_name: &'a str,
    obj_name: &'a str,
    obj: &'a MibObject,
) -> usize {
    let idx = nodes.len();
    if obj.object_type == "TRAP-TYPE" {
        let suffix = obj.trap_number.map_or(OidSuffix::Slice(&[]), |n| {
            if obj.enterprise.as_deref() == Some("snmpTraps") {
                OidSuffix::Trap1(n)
            } else {
                OidSuffix::Trap2(n)
            }
        });
        let parent_symbol = if obj.trap_number.is_some() {
            obj.enterprise.as_deref()
        } else {
            None
        };
        nodes.push(OidNodeRef {
            module_idx,
            module_name: mod_name,
            object_name: obj_name,
            parent_symbol,
            suffix,
            is_root: false,
        });
    } else {
        let is_root = obj.oid_parent.is_none() && !obj.oid_subids.is_empty();
        nodes.push(OidNodeRef {
            module_idx,
            module_name: mod_name,
            object_name: obj_name,
            parent_symbol: obj.oid_parent.as_deref(),
            suffix: OidSuffix::Slice(&obj.oid_subids),
            is_root,
        });
    }
    idx
}

/// Formats a numeric OID arc slice as a dotted-decimal string.
#[must_use]
pub fn format_oid(path: &[u32]) -> String {
    let mut out = String::with_capacity(path.len() * 3);
    for (i, arc) in path.iter().enumerate() {
        if i > 0 {
            out.push('.');
        }
        let _ = write!(out, "{arc}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MibModule;

    #[test]
    fn resolves_well_known_and_trap_type() {
        let mut m = MibModule {
            name: "TRAP-MIB".to_owned(),
            ..Default::default()
        };
        m.objects.insert(
            "myVendor".to_owned(),
            MibObject {
                name: "myVendor".to_owned(),
                object_type: "OBJECT IDENTIFIER".to_owned(),
                oid_parent: Some("enterprises".to_owned()),
                oid_subids: vec![4242],
                ..Default::default()
            },
        );
        m.notifications.insert(
            "myTrap".to_owned(),
            MibObject {
                name: "myTrap".to_owned(),
                object_type: "TRAP-TYPE".to_owned(),
                enterprise: Some("myVendor".to_owned()),
                trap_number: Some(6),
                ..Default::default()
            },
        );

        let mut ctx = ClosureContext {
            modules: BTreeMap::from([("TRAP-MIB".to_owned(), m)]),
            aliases: BTreeMap::new(),
        };
        resolve_oids(&mut ctx);

        let mod_ref = &ctx.modules["TRAP-MIB"];
        assert_eq!(
            mod_ref.objects["myVendor"].oid.as_deref(),
            Some("1.3.6.1.4.1.4242")
        );
        assert_eq!(
            mod_ref.notifications["myTrap"].oid.as_deref(),
            Some("1.3.6.1.4.1.4242.0.6")
        );
        assert_eq!(
            mod_ref.notifications["myTrap"].oid_path,
            vec![1, 3, 6, 1, 4, 1, 4242, 0, 6]
        );
    }

    #[test]
    fn oid_parent_cycle_terminates_without_infinite_loop() {
        let mut m = MibModule {
            name: "CYCLE-MIB".to_owned(),
            ..Default::default()
        };
        m.objects.insert(
            "nodeA".to_owned(),
            MibObject {
                name: "nodeA".to_owned(),
                object_type: "OBJECT IDENTIFIER".to_owned(),
                oid_parent: Some("nodeB".to_owned()),
                oid_subids: vec![1],
                ..Default::default()
            },
        );
        m.objects.insert(
            "nodeB".to_owned(),
            MibObject {
                name: "nodeB".to_owned(),
                object_type: "OBJECT IDENTIFIER".to_owned(),
                oid_parent: Some("nodeA".to_owned()),
                oid_subids: vec![2],
                ..Default::default()
            },
        );

        let mut ctx = ClosureContext {
            modules: BTreeMap::from([("CYCLE-MIB".to_owned(), m)]),
            aliases: BTreeMap::new(),
        };
        resolve_oids(&mut ctx);

        let mod_ref = &ctx.modules["CYCLE-MIB"];
        assert!(mod_ref.objects["nodeA"].oid.is_none());
        assert_eq!(mod_ref.objects["nodeA"].oid_path, Vec::<u32>::new());
        assert!(mod_ref.objects["nodeB"].oid.is_none());
        assert!(mod_ref.warnings.iter().any(|w| w.contains("cycle")));
    }

    #[test]
    fn resolves_mib2_imported_from_rfc_1213_base_alias() {
        let mut m = MibModule {
            name: "DNS-SERVER-MIB".to_owned(),
            ..Default::default()
        };
        m.imports
            .insert("RFC-1213".to_owned(), vec!["mib-2".to_owned()]);
        m.objects.insert(
            "dns".to_owned(),
            MibObject {
                name: "dns".to_owned(),
                object_type: "OBJECT-IDENTITY".to_owned(),
                oid_parent: Some("mib-2".to_owned()),
                oid_subids: vec![32],
                ..Default::default()
            },
        );

        let mut ctx = ClosureContext {
            modules: BTreeMap::from([("DNS-SERVER-MIB".to_owned(), m)]),
            aliases: BTreeMap::new(),
        };
        resolve_oids(&mut ctx);

        let dns = &ctx.modules["DNS-SERVER-MIB"].objects["dns"];
        assert_eq!(dns.oid.as_deref(), Some("1.3.6.1.2.1.32"));
        assert_eq!(dns.oid_path, vec![1, 3, 6, 1, 2, 1, 32]);
    }
}
