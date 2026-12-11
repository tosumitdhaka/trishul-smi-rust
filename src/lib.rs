#![forbid(unsafe_code)]
//! Pure-Rust SMIv1/SMIv2 MIB compiler, validator, linter, and `PySNMP` converter
//! emitting JSON IR Schema 1.1.

pub mod compiler;
pub mod config;
pub mod constants;
pub mod error;
pub mod model;
pub mod output;
pub mod parser;
pub mod reader;
pub mod resolver;
pub mod version;

pub use compiler::MibCompiler;
pub use config::{CompilerConfig, validate_mib_name, validate_source_url, validate_url};
pub use constants::{
    BASE_MIBS, CACHE_SCHEMA_VERSION, GENERATED_BY, JSON_IR_SCHEMA_VERSION, OBJECT_TYPE_TO_CLASS,
    REPRODUCIBLE_GENERATED_AT, WELL_KNOWN_OIDS, object_type_to_class,
};
pub use error::TrishulError;
pub use model::{
    ClosureContext, CompileMode, CompileResult, CompileStatus, Constraint, DuplicateEnumLabel,
    EmitOptions, IndexItem, MibLanguage, MibModule, MibObject, MibType, Revision, Span, TopoResult,
    ValidationResult,
};
pub use output::{
    CompactIntArrayFormatter, JsonArtifactMetadata, JsonFormatter, JsonModuleArtifact,
    MANIFEST_FILENAME, OID_INDEX_FILENAME, OidIndexEntry, OidIndexResult, build_manifest_bytes,
    build_oid_index, build_oid_index_bytes, derive_nodetypes, emit_module_json, object_class,
    runtime_oid, smi_date_to_iso,
};
pub use parser::smi_parser::{MAX_DEPTH, parse_mib, validate_mib};
pub use parser::sniffer::{extract_declared_module_name, is_mib_file, is_mib_source};
pub use reader::{FetchedMib, FileReader, MibReader, MibSource, ReaderChain};
#[cfg(feature = "http")]
pub use reader::{HttpReader, is_blocked_ip};
#[cfg(feature = "zip")]
pub use reader::{MAX_NESTED_ZIPS, MAX_ZIP_DEPTH, ZipReader};
pub use resolver::{
    CacheEntry, MibCache, MibResolver, ResolveResult, build_dependency_graph, find_cycles,
    format_oid, resolve_oids, topological_sort, topological_sort_with_cycles,
};
pub use version::{VERSION, get_producer_version};
