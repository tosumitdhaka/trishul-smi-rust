//! Layer 5: JSON IR Schema 1.1 emitter, shared output semantics, and bundle sidecars.

pub mod json_fmt;
pub mod sidecar;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use json_fmt::{CompactIntArrayFormatter, JsonFormatter, emit_module_json, smi_date_to_iso};
pub use sidecar::{
    JsonModuleArtifact, MANIFEST_FILENAME, OID_INDEX_FILENAME, OidIndexEntry, OidIndexResult,
    build_manifest_bytes, build_oid_index, build_oid_index_bytes,
};
pub(crate) use sidecar::{JsonModuleArtifactRef, build_manifest_bytes_refs, build_oid_index_refs};

use crate::constants::{
    GENERATED_BY, JSON_IR_SCHEMA_VERSION, REPRODUCIBLE_GENERATED_AT, object_type_to_class,
};
use crate::error::TrishulError;
use crate::model::{EmitOptions, MibModule, MibObject};
use crate::resolver::oid_resolver::format_oid;
use crate::version::get_producer_version;

/// Global monotonic counter for collision-free temporary filenames across threads.
static ATOMIC_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Maximum rename retries on Windows transient `PermissionDenied` sharing violations.
const MAX_RENAME_RETRIES: u32 = 5;

/// Shared metadata block stamped onto every JSON IR v1.1 module and sidecar in a compile run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonArtifactMetadata {
    /// JSON IR schema version (`"1.1"`).
    pub schema_version: String,
    /// Producer version string (e.g., `"trishul-smi/0.1.0"`).
    pub producer_version: String,
    /// Producer tool identifier (literal `"trishul-smi"`).
    pub generated_by: String,
    /// UTC ISO-8601 generation timestamp (or [`REPRODUCIBLE_GENERATED_AT`]).
    pub generated_at: String,
}

impl JsonArtifactMetadata {
    /// Creates artifact metadata for a compile run.
    ///
    /// When `reproducible` is `true`, `generated_at` is pinned to [`REPRODUCIBLE_GENERATED_AT`].
    #[must_use]
    pub fn new(reproducible: bool) -> Self {
        Self {
            schema_version: JSON_IR_SCHEMA_VERSION.to_owned(),
            producer_version: get_producer_version(),
            generated_by: GENERATED_BY.to_owned(),
            generated_at: if reproducible {
                REPRODUCIBLE_GENERATED_AT.to_owned()
            } else {
                utc_now_iso8601()
            },
        }
    }

    /// Creates artifact metadata from [`EmitOptions`].
    #[must_use]
    pub fn from_emit_options(opts: &EmitOptions) -> Self {
        Self {
            schema_version: JSON_IR_SCHEMA_VERSION.to_owned(),
            producer_version: if opts.producer_version.is_empty() {
                get_producer_version()
            } else {
                opts.producer_version.clone()
            },
            generated_by: GENERATED_BY.to_owned(),
            generated_at: if opts.reproducible {
                REPRODUCIBLE_GENERATED_AT.to_owned()
            } else {
                utc_now_iso8601()
            },
        }
    }
}

/// Returns the current UTC timestamp formatted as ISO-8601 (`YYYY-MM-DDTHH:MM:SSZ`).
#[must_use]
pub fn utc_now_iso8601() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    epoch_secs_to_iso8601(secs)
}

/// Converts Unix epoch seconds to an ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
///
/// Uses Howard Hinnant's proleptic Gregorian civil-from-days algorithm.
#[must_use]
pub(crate) fn epoch_secs_to_iso8601(secs: u64) -> String {
    let days = (secs / 86_400).cast_signed();
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097).cast_unsigned(); // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe.cast_signed() + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Maps an SMI `object_type` string to its canonical JSON IR `class`.
#[must_use]
pub fn object_class(object_type: &str) -> String {
    if let Some(known) = object_type_to_class(object_type) {
        return known.to_owned();
    }
    object_type.to_ascii_lowercase().replace(['-', ' '], "")
}

/// Returns the canonical dotted-decimal runtime OID for `obj`, or `None` when unresolved.
///
/// Treats `oid_path` as authoritative so `oid` and `oid_path` can never diverge.
#[must_use]
pub fn runtime_oid(obj: &MibObject) -> Option<String> {
    if obj.oid_path.is_empty() {
        None
    } else {
        Some(format_oid(&obj.oid_path))
    }
}

/// Derives structural `nodetype` (`"table"`, `"row"`, `"column"`, or `"scalar"`)
/// for every `OBJECT-TYPE` in `module`.
///
/// Handles `SEQUENCE OF` tables, `SEQUENCE`-typed rows, `INDEX` / `AUGMENTS` rows,
/// forward-referenced `SEQUENCE` definitions, and column detection via resolved
/// `oid_path` parent or unresolved `oid_parent`.
#[must_use]
pub fn derive_nodetypes(module: &MibModule) -> BTreeMap<String, String> {
    let mut name_to_role: BTreeMap<&str, &'static str> = BTreeMap::new();
    let mut oid_to_role: BTreeMap<&[u32], &'static str> = BTreeMap::new();

    for obj in module.objects.values() {
        if obj.object_type != "OBJECT-TYPE" {
            continue;
        }
        let syntax = obj.syntax.as_deref().map_or("", str::trim);
        let role = if starts_with_ignore_ascii_case(syntax, "SEQUENCE OF") {
            Some("table")
        } else if !obj.index.is_empty() || obj.augments.is_some() {
            Some("row")
        } else if !syntax.is_empty()
            && let Some(typ) = module.types.get(syntax)
            && typ
                .base_type
                .as_deref()
                .is_some_and(|b| starts_with_ignore_ascii_case(b.trim(), "SEQUENCE"))
        {
            Some("row")
        } else {
            None
        };

        if let Some(r) = role {
            name_to_role.insert(obj.name.as_str(), r);
            if !obj.oid_path.is_empty() {
                oid_to_role.insert(obj.oid_path.as_slice(), r);
            }
        }
    }

    for obj in module.objects.values() {
        if obj.object_type != "OBJECT-TYPE" || name_to_role.contains_key(obj.name.as_str()) {
            continue;
        }
        let parent_is_row_by_oid = obj.oid_path.len() >= 2
            && oid_to_role.get(&obj.oid_path[..obj.oid_path.len() - 1]) == Some(&"row");
        let parent_is_row_by_name = obj
            .oid_parent
            .as_deref()
            .is_some_and(|p| name_to_role.get(p) == Some(&"row"));
        if parent_is_row_by_oid || parent_is_row_by_name {
            name_to_role.insert(obj.name.as_str(), "column");
        }
    }

    let mut result = BTreeMap::new();
    for (name, obj) in &module.objects {
        if obj.object_type != "OBJECT-TYPE" {
            continue;
        }
        let role = name_to_role.get(name.as_str()).copied().unwrap_or("scalar");
        result.insert(name.clone(), role.to_owned());
    }
    result
}

/// Returns `true` if `s` starts with ASCII `prefix` (case-insensitive).
#[must_use]
pub(crate) fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// Atomically writes to `target` via a same-directory buffered temp file and rename.
pub(crate) fn atomic_write_with<F>(
    module: &str,
    target: &Path,
    write_fn: F,
) -> Result<(), TrishulError>
where
    F: FnOnce(&mut BufWriter<File>) -> Result<(), TrishulError>,
{
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let file_name = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output");
    let pid = std::process::id();
    let seq = ATOMIC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.{pid}.{seq}.tmp"));

    let file = File::create(&tmp_path).map_err(|err| TrishulError::Writer {
        module: module.to_owned(),
        path: target.to_path_buf(),
        source: Arc::new(err),
    })?;
    let mut writer = BufWriter::with_capacity(64 * 1024, file);

    if let Err(err) = write_fn(&mut writer) {
        drop(writer);
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = writer.flush() {
        drop(writer);
        let _ = fs::remove_file(&tmp_path);
        return Err(TrishulError::Writer {
            module: module.to_owned(),
            path: target.to_path_buf(),
            source: Arc::new(err),
        });
    }
    drop(writer);

    let mut last_err = None;
    for attempt in 0..MAX_RENAME_RETRIES {
        match fs::rename(&tmp_path, target) {
            Ok(()) => return Ok(()),
            Err(err)
                if cfg!(windows)
                    && err.kind() == std::io::ErrorKind::PermissionDenied
                    && attempt + 1 < MAX_RENAME_RETRIES =>
            {
                last_err = Some(err);
                std::thread::sleep(Duration::from_millis(10 * u64::from(attempt + 1)));
            }
            Err(err) => {
                last_err = Some(err);
                break;
            }
        }
    }

    let _ = fs::remove_file(&tmp_path);
    let source =
        last_err.unwrap_or_else(|| std::io::Error::other("atomic rename failed after retries"));
    Err(TrishulError::Writer {
        module: module.to_owned(),
        path: target.to_path_buf(),
        source: Arc::new(source),
    })
}

/// Atomically writes `data` to `target` via a same-directory temp file and rename.
pub(crate) fn atomic_write_file(
    module: &str,
    target: &Path,
    data: &[u8],
) -> Result<(), TrishulError> {
    atomic_write_with(module, target, |writer| {
        writer.write_all(data).map_err(|err| TrishulError::Writer {
            module: module.to_owned(),
            path: target.to_path_buf(),
            source: Arc::new(err),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_secs_to_iso8601_known_dates() {
        assert_eq!(epoch_secs_to_iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(epoch_secs_to_iso8601(1_700_000_000), "2023-11-14T22:13:20Z");
        // Leap day 2024-02-29T12:34:56Z
        assert_eq!(epoch_secs_to_iso8601(1_709_210_096), "2024-02-29T12:34:56Z");
    }

    #[test]
    fn artifact_metadata_reproducible_pins_timestamp() {
        let meta = JsonArtifactMetadata::new(true);
        assert_eq!(meta.schema_version, "1.1");
        assert_eq!(meta.generated_by, "trishul-smi");
        assert_eq!(meta.generated_at, REPRODUCIBLE_GENERATED_AT);
    }
}
