//! Optional JSON bundle sidecars (`manifest.json` and `oid_index.json`).
//!
//! Sidecars are deterministic, additive metadata artifacts paired with
//! `trishul-snmp-rust/src/mib/loader.rs`.

use std::collections::{BTreeMap, BTreeSet};

use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};

use crate::error::TrishulError;
use crate::model::{CompileMode, MibModule, MibObject};
use crate::output::{JsonArtifactMetadata, derive_nodetypes, object_class, runtime_oid};

/// Default filename for the bundle inventory sidecar.
pub const MANIFEST_FILENAME: &str = "manifest.json";

/// Default filename for the numeric OID accelerator sidecar.
pub const OID_INDEX_FILENAME: &str = "oid_index.json";

/// A successfully emitted JSON module artifact inside a bundle directory.
#[derive(Clone, Debug)]
pub struct JsonModuleArtifact {
    /// Declared MIB module name.
    pub module: String,
    /// Relative filename inside the bundle directory (e.g., `"IF-MIB.json"`).
    pub file: String,
    /// Resolved in-memory module data.
    pub module_data: MibModule,
}

/// Borrowed view of an emitted JSON module artifact used internally by [`crate::compiler::MibCompiler`]
/// to avoid cloning [`MibModule`] ASTs during sidecar generation.
#[derive(Copy, Clone, Debug)]
pub(crate) struct JsonModuleArtifactRef<'a> {
    pub(crate) module: &'a str,
    pub(crate) file: &'a str,
    pub(crate) module_data: &'a MibModule,
}

/// A single entry in `oid_index.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OidIndexEntry {
    /// Owning MIB module name.
    pub module: String,
    /// Symbol name of the object or notification.
    pub object: String,
    /// Canonical JSON IR `class` (e.g., `"objecttype"`, `"notificationtype"`).
    pub class: String,
    /// Raw SMI macro keyword (e.g., `"OBJECT-TYPE"`, `"NOTIFICATION-TYPE"`).
    pub object_type: String,
    /// Structural `nodetype` (`"scalar"`, `"table"`, `"row"`, `"column"`) for `OBJECT-TYPE` nodes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nodetype: Option<String>,
}

/// Output of [`build_oid_index`], containing serialized JSON bytes and any duplicate-OID warnings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OidIndexResult {
    /// Pretty-printed UTF-8 JSON bytes for `oid_index.json`.
    pub bytes: Vec<u8>,
    /// Warnings emitted when duplicate OIDs were dropped from the index.
    pub warnings: Vec<String>,
}

/// Validates that a sidecar filename is a safe single-segment basename (no `/`, `\`, `..`, or control chars).
fn validate_sidecar_filename(context: &str, filename: &str) -> Result<(), TrishulError> {
    if filename.is_empty()
        || filename == "."
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
        || filename.contains(':')
        || filename.contains('\0')
        || filename.bytes().any(|b| b.is_ascii_control())
    {
        return Err(TrishulError::CodeGen {
            module: context.to_owned(),
            message: format!("unsafe sidecar filename '{filename}'"),
        });
    }
    Ok(())
}

/// Collapses duplicate artifact writes targeting the same on-disk filename (last wins)
/// and returns a deterministically sorted slice by `(module, file)`.
fn final_artifacts_refs<'a>(
    modules: &[JsonModuleArtifactRef<'a>],
) -> Vec<JsonModuleArtifactRef<'a>> {
    let mut by_file: BTreeMap<&'a str, JsonModuleArtifactRef<'a>> = BTreeMap::new();
    for &artifact in modules {
        by_file.insert(artifact.file, artifact);
    }
    let mut list: Vec<JsonModuleArtifactRef<'a>> = by_file.into_values().collect();
    list.sort_by(|a, b| a.module.cmp(b.module).then_with(|| a.file.cmp(b.file)));
    list
}

#[derive(Serialize)]
struct ManifestModuleEntry<'a> {
    module: &'a str,
    file: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    compile_mode: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    warning_count: Option<usize>,
}

#[derive(Serialize)]
struct ManifestPayload<'a> {
    schema_version: &'a str,
    producer_version: &'a str,
    generated_by: &'a str,
    generated_at: &'a str,
    modules: Vec<ManifestModuleEntry<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sidecars: Option<BTreeMap<&'static str, &'a str>>,
}

/// Builds the deterministic `manifest.json` payload bytes.
///
/// # Errors
///
/// Returns [`TrishulError::CodeGen`] if any module or sidecar filename fails
/// containment validation or JSON serialization fails.
pub fn build_manifest_bytes(
    metadata: &JsonArtifactMetadata,
    modules: &[JsonModuleArtifact],
    oid_index_filename: Option<&str>,
    permissive: bool,
) -> Result<Vec<u8>, TrishulError> {
    let refs: Vec<JsonModuleArtifactRef<'_>> = modules
        .iter()
        .map(|a| JsonModuleArtifactRef {
            module: a.module.as_str(),
            file: a.file.as_str(),
            module_data: &a.module_data,
        })
        .collect();
    build_manifest_bytes_refs(metadata, &refs, oid_index_filename, permissive)
}

pub(crate) fn build_manifest_bytes_refs(
    metadata: &JsonArtifactMetadata,
    modules: &[JsonModuleArtifactRef<'_>],
    oid_index_filename: Option<&str>,
    permissive: bool,
) -> Result<Vec<u8>, TrishulError> {
    let artifacts = final_artifacts_refs(modules);
    let mut manifest_modules = Vec::with_capacity(artifacts.len());

    for artifact in artifacts {
        validate_sidecar_filename(MANIFEST_FILENAME, artifact.file)?;
        let is_perm = permissive || artifact.module_data.compile_mode == CompileMode::Permissive;
        let (compile_mode, warning_count) = if is_perm {
            let mut unique_warnings: BTreeSet<&str> = BTreeSet::new();
            for w in artifact
                .module_data
                .parser_warnings
                .iter()
                .chain(artifact.module_data.warnings.iter())
            {
                unique_warnings.insert(w.as_str());
            }
            (Some("permissive"), Some(unique_warnings.len()))
        } else {
            (None, None)
        };
        manifest_modules.push(ManifestModuleEntry {
            module: artifact.module,
            file: artifact.file,
            compile_mode,
            warning_count,
        });
    }

    let sidecars = if let Some(oid_idx) = oid_index_filename {
        validate_sidecar_filename(MANIFEST_FILENAME, oid_idx)?;
        let mut map = BTreeMap::new();
        map.insert("oid_index", oid_idx);
        Some(map)
    } else {
        None
    };

    let payload = ManifestPayload {
        schema_version: &metadata.schema_version,
        producer_version: &metadata.producer_version,
        generated_by: &metadata.generated_by,
        generated_at: &metadata.generated_at,
        modules: manifest_modules,
        sidecars,
    };

    serde_json::to_vec_pretty(&payload).map_err(|err| TrishulError::CodeGen {
        module: MANIFEST_FILENAME.to_owned(),
        message: format!("failed to serialize {MANIFEST_FILENAME}: {err}"),
    })
}

/// Custom serializer emitting `oids` keys in exact numeric OID arc-tuple (`Vec<u32>`) order.
struct NumericOidMap<'a>(&'a BTreeMap<Vec<u32>, (String, OidIndexEntry)>);

impl Serialize for NumericOidMap<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (oid_str, entry) in self.0.values() {
            map.serialize_entry(oid_str, entry)?;
        }
        map.end()
    }
}

#[derive(Serialize)]
struct OidIndexPayload<'a> {
    schema_version: &'a str,
    producer_version: &'a str,
    generated_by: &'a str,
    generated_at: &'a str,
    oids: NumericOidMap<'a>,
}

fn make_oid_index_entry(
    module_name: &str,
    obj: &MibObject,
    nodetypes: &BTreeMap<String, String>,
) -> OidIndexEntry {
    let nodetype = if obj.object_type == "OBJECT-TYPE" {
        Some(
            nodetypes
                .get(&obj.name)
                .cloned()
                .unwrap_or_else(|| "scalar".to_owned()),
        )
    } else {
        None
    };
    OidIndexEntry {
        module: module_name.to_owned(),
        object: obj.name.clone(),
        class: object_class(&obj.object_type),
        object_type: obj.object_type.clone(),
        nodetype,
    }
}

fn merge_oid_index_entry(
    oid_map: &mut BTreeMap<Vec<u32>, (String, OidIndexEntry)>,
    duplicate_modules: &mut BTreeMap<Vec<u32>, (String, BTreeSet<String>)>,
    oid_path: Vec<u32>,
    oid_str: String,
    entry: OidIndexEntry,
) {
    if let Some((_, mods)) = duplicate_modules.get_mut(&oid_path) {
        mods.insert(entry.module);
        return;
    }

    if let Some((existing_oid, existing)) = oid_map.remove(&oid_path) {
        let mut mods = BTreeSet::new();
        mods.insert(existing.module);
        mods.insert(entry.module);
        duplicate_modules.insert(oid_path, (existing_oid, mods));
        return;
    }

    oid_map.insert(oid_path, (oid_str, entry));
}

/// Builds the deterministic `oid_index.json` payload and returns any duplicate-OID warnings.
///
/// Keys in `"oids"` are ordered strictly numerically by OID arc tuple (`Vec<u32>`),
/// not lexicographically. Ambiguous duplicate OIDs are omitted and reported in `warnings`.
///
/// # Errors
///
/// Returns [`TrishulError::CodeGen`] if JSON serialization fails.
pub fn build_oid_index(
    metadata: &JsonArtifactMetadata,
    modules: &[JsonModuleArtifact],
) -> Result<OidIndexResult, TrishulError> {
    let refs: Vec<JsonModuleArtifactRef<'_>> = modules
        .iter()
        .map(|a| JsonModuleArtifactRef {
            module: a.module.as_str(),
            file: a.file.as_str(),
            module_data: &a.module_data,
        })
        .collect();
    build_oid_index_refs(metadata, &refs)
}

pub(crate) fn build_oid_index_refs(
    metadata: &JsonArtifactMetadata,
    modules: &[JsonModuleArtifactRef<'_>],
) -> Result<OidIndexResult, TrishulError> {
    let artifacts = final_artifacts_refs(modules);
    let mut oid_map: BTreeMap<Vec<u32>, (String, OidIndexEntry)> = BTreeMap::new();
    let mut duplicate_modules: BTreeMap<Vec<u32>, (String, BTreeSet<String>)> = BTreeMap::new();

    for artifact in artifacts {
        let nodetypes = derive_nodetypes(artifact.module_data);
        for obj in artifact.module_data.objects.values() {
            let Some(oid_str) = runtime_oid(obj) else {
                continue;
            };
            let entry = make_oid_index_entry(artifact.module, obj, &nodetypes);
            merge_oid_index_entry(
                &mut oid_map,
                &mut duplicate_modules,
                obj.oid_path.clone(),
                oid_str,
                entry,
            );
        }
        for notif in artifact.module_data.notifications.values() {
            let Some(oid_str) = runtime_oid(notif) else {
                continue;
            };
            let entry = make_oid_index_entry(artifact.module, notif, &nodetypes);
            merge_oid_index_entry(
                &mut oid_map,
                &mut duplicate_modules,
                notif.oid_path.clone(),
                oid_str,
                entry,
            );
        }
    }

    let mut warnings = Vec::new();
    if !duplicate_modules.is_empty() {
        let details: Vec<String> = duplicate_modules
            .values()
            .map(|(oid, mods)| {
                let mod_list: Vec<&str> = mods.iter().map(String::as_str).collect();
                format!("{oid} ({})", mod_list.join(", "))
            })
            .collect();
        warnings.push(format!(
            "Omitting {} duplicate OID(s) from {OID_INDEX_FILENAME}: {}",
            duplicate_modules.len(),
            details.join(", ")
        ));
    }

    let payload = OidIndexPayload {
        schema_version: &metadata.schema_version,
        producer_version: &metadata.producer_version,
        generated_by: &metadata.generated_by,
        generated_at: &metadata.generated_at,
        oids: NumericOidMap(&oid_map),
    };

    let bytes = serde_json::to_vec_pretty(&payload).map_err(|err| TrishulError::CodeGen {
        module: OID_INDEX_FILENAME.to_owned(),
        message: format!("failed to serialize {OID_INDEX_FILENAME}: {err}"),
    })?;

    Ok(OidIndexResult { bytes, warnings })
}

/// Convenience helper returning only the serialized `oid_index.json` bytes.
///
/// # Errors
///
/// Returns [`TrishulError::CodeGen`] if JSON serialization fails.
pub fn build_oid_index_bytes(
    metadata: &JsonArtifactMetadata,
    modules: &[JsonModuleArtifact],
) -> Result<Vec<u8>, TrishulError> {
    build_oid_index(metadata, modules).map(|res| res.bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn sample_module_with_oids(name: &str, entries: &[(&str, &[u32])]) -> MibModule {
        let mut m = MibModule {
            name: name.to_owned(),
            ..Default::default()
        };
        for &(obj_name, path) in entries {
            let oid_str = path
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(".");
            m.objects.insert(
                obj_name.to_owned(),
                MibObject {
                    name: obj_name.to_owned(),
                    oid: Some(oid_str),
                    oid_path: path.to_vec(),
                    object_type: "OBJECT-TYPE".to_owned(),
                    syntax: Some("Integer32".to_owned()),
                    ..Default::default()
                },
            );
        }
        m
    }

    #[test]
    fn oid_index_sorts_numerically_not_lexicographically() {
        let meta = JsonArtifactMetadata::new(true);
        let m = sample_module_with_oids(
            "TEST-MIB",
            &[
                ("arc10", &[1, 3, 6, 1, 2, 1, 10]),
                ("arc2", &[1, 3, 6, 1, 2, 1, 2]),
                ("arc100", &[1, 3, 6, 1, 2, 1, 100]),
                ("arc9", &[1, 3, 6, 1, 2, 1, 9]),
            ],
        );
        let artifacts = vec![JsonModuleArtifact {
            module: "TEST-MIB".to_owned(),
            file: "TEST-MIB.json".to_owned(),
            module_data: m,
        }];

        let res = build_oid_index(&meta, &artifacts).unwrap();
        assert_eq!(res.warnings, Vec::<String>::new());
        let text = String::from_utf8(res.bytes).unwrap();
        let pos2 = text.find("\"1.3.6.1.2.1.2\"").unwrap();
        let pos9 = text.find("\"1.3.6.1.2.1.9\"").unwrap();
        let pos10 = text.find("\"1.3.6.1.2.1.10\"").unwrap();
        let pos100 = text.find("\"1.3.6.1.2.1.100\"").unwrap();
        assert!(
            pos2 < pos9 && pos9 < pos10 && pos10 < pos100,
            "got:\n{text}"
        );
    }

    #[test]
    fn oid_index_drops_duplicate_oids_with_warning() {
        let meta = JsonArtifactMetadata::new(true);
        let m1 = sample_module_with_oids(
            "MOD-A",
            &[
                ("dupA", &[1, 3, 6, 1, 99, 1]),
                ("uniqA", &[1, 3, 6, 1, 99, 2]),
            ],
        );
        let m2 = sample_module_with_oids("MOD-B", &[("dupB", &[1, 3, 6, 1, 99, 1])]);
        let artifacts = vec![
            JsonModuleArtifact {
                module: "MOD-A".to_owned(),
                file: "MOD-A.json".to_owned(),
                module_data: m1,
            },
            JsonModuleArtifact {
                module: "MOD-B".to_owned(),
                file: "MOD-B.json".to_owned(),
                module_data: m2,
            },
        ];

        let res = build_oid_index(&meta, &artifacts).unwrap();
        assert_eq!(res.warnings.len(), 1);
        assert!(res.warnings[0].contains("1.3.6.1.99.1"));
        assert!(res.warnings[0].contains("MOD-A"));
        assert!(res.warnings[0].contains("MOD-B"));

        let text = String::from_utf8(res.bytes).unwrap();
        assert!(!text.contains("1.3.6.1.99.1"));
        assert!(text.contains("1.3.6.1.99.2"));
    }

    #[test]
    fn manifest_rejects_traversal_filename() {
        let meta = JsonArtifactMetadata::new(true);
        let artifacts = vec![JsonModuleArtifact {
            module: "EVIL-MIB".to_owned(),
            file: "../evil.json".to_owned(),
            module_data: MibModule::default(),
        }];
        let err = build_manifest_bytes(&meta, &artifacts, None, false).unwrap_err();
        assert!(matches!(err, TrishulError::CodeGen { .. }));

        for bad in [".", "C:evil.json", "foo:bar.json"] {
            let bad_artifacts = vec![JsonModuleArtifact {
                module: "EVIL-MIB".to_owned(),
                file: bad.to_owned(),
                module_data: MibModule::default(),
            }];
            let err = build_manifest_bytes(&meta, &bad_artifacts, None, false).unwrap_err();
            assert!(
                matches!(err, TrishulError::CodeGen { .. }),
                "should reject {bad}"
            );
        }
    }

    #[test]
    fn manifest_merges_parser_and_general_warnings_for_warning_count() {
        let meta = JsonArtifactMetadata::new(true);
        let mut m = MibModule {
            name: "WARN-MIB".to_owned(),
            compile_mode: CompileMode::Permissive,
            ..Default::default()
        };
        m.parser_warnings.push("dup warning".to_owned());
        m.parser_warnings.push("parser only".to_owned());
        m.warnings.push("dup warning".to_owned());
        m.warnings.push("resolver only".to_owned());

        let artifacts = vec![JsonModuleArtifact {
            module: "WARN-MIB".to_owned(),
            file: "WARN-MIB.json".to_owned(),
            module_data: m,
        }];
        let bytes = build_manifest_bytes(&meta, &artifacts, None, false).unwrap();
        let val: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(val["modules"][0]["compile_mode"], "permissive");
        assert_eq!(val["modules"][0]["warning_count"], 3);
    }
}
