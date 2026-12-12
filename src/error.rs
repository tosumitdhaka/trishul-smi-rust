//! Error types for `trishul-smi`.

use std::path::PathBuf;
use std::sync::Arc;
use thiserror::Error;

/// Unified error type returned by all `trishul-smi` compiler, reader, resolver, and emitter APIs.
#[non_exhaustive]
#[derive(Debug, Clone, Error)]
pub enum TrishulError {
    /// Requested MIB module could not be located in any configured source.
    #[error("MIB '{name}' not found (searched: {})", searched.join(", "))]
    MibNotFound {
        /// Name of the missing MIB module.
        name: String,
        /// List of source locations probed.
        searched: Vec<String>,
    },

    /// MIB source exceeded the configured maximum byte size limit.
    #[error("MIB '{name}' exceeds size limit of {limit_bytes} bytes")]
    MibSizeLimit {
        /// Name or path of the oversized MIB.
        name: String,
        /// Configured maximum size in bytes.
        limit_bytes: u64,
        /// Observed size in bytes, if known.
        actual_bytes: Option<u64>,
    },

    /// Syntax or structural error encountered while lexing or parsing a MIB.
    #[error(
        "parse error{} at line {line}, column {column}: unexpected token '{token}'",
        module.as_deref().map_or_else(String::new, |m| format!(" in {m}"))
    )]
    Parse {
        /// Module name, if already parsed from the header.
        module: Option<String>,
        /// 1-based source line number.
        line: usize,
        /// 1-based source column number.
        column: usize,
        /// Offending token text.
        token: String,
        /// Tokens or grammar constructs expected at this position.
        expected: Vec<String>,
        /// Optional remediation hint (e.g., `--permissive`).
        hint: Option<String>,
        /// Contextual source excerpt around the error.
        excerpt: String,
    },

    /// Circular `IMPORTS` dependency detected between modules.
    #[error("circular dependency detected: {}", cycle.join(" -> "))]
    CircularDependency {
        /// Ordered cycle of module names.
        cycle: Vec<String>,
    },

    /// Network, TLS, HTTP status, or SSRF policy error while fetching a remote MIB.
    #[error("network error for '{url}': {message}")]
    Network {
        /// Target URL.
        url: String,
        /// HTTP status code, if received.
        status: Option<u16>,
        /// Human-readable failure description.
        message: String,
    },

    /// Error during JSON IR or sidecar code generation.
    #[error("code generation error in module '{module}': {message}")]
    CodeGen {
        /// Module being emitted.
        module: String,
        /// Failure description.
        message: String,
    },

    /// Filesystem I/O error while reading or writing MIB or output files.
    #[error("I/O error for module '{module}' at '{}': {source}", path.display())]
    Writer {
        /// Module or operation context.
        module: String,
        /// Filesystem path involved.
        path: PathBuf,
        /// Shared underlying I/O error (wrapped in `Arc` so `TrishulError` implements `Clone`).
        #[source]
        source: Arc<std::io::Error>,
    },

    /// Cache read, write, or validation failure.
    #[error("cache error at '{}': {message}", path.display())]
    MibCache {
        /// Cache file or directory path.
        path: PathBuf,
        /// Failure description.
        message: String,
    },

    /// MIB module name failed security/character validation.
    #[error("invalid MIB name '{name}': {reason}")]
    InvalidMibName {
        /// Rejected MIB name.
        name: String,
        /// Reason the name was rejected.
        reason: String,
    },

    /// URL or URL template failed validation.
    #[error("invalid URL '{url}': {reason}")]
    InvalidUrl {
        /// Rejected URL string.
        url: String,
        /// Reason the URL was rejected.
        reason: String,
    },

    /// Invalid compiler configuration value.
    #[error("invalid configuration for '{field}': {reason}")]
    InvalidConfig {
        /// Configuration field name.
        field: String,
        /// Validation failure reason.
        reason: String,
    },
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::error::Error;

    #[test]
    fn error_is_clone_and_send_sync() {
        fn assert_traits<T: Clone + Send + Sync + std::fmt::Debug + std::fmt::Display>() {}
        assert_traits::<TrishulError>();
    }

    #[test]
    fn writer_error_clones_and_preserves_source() {
        let io_err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "access denied");
        let err = TrishulError::Writer {
            module: "IF-MIB".to_owned(),
            path: PathBuf::from("/tmp/IF-MIB.json"),
            source: Arc::new(io_err),
        };
        let cloned = err.clone();
        assert!(cloned.to_string().contains("IF-MIB"));
        assert!(cloned.to_string().contains("access denied"));
        assert!(cloned.source().is_some());
    }

    #[test]
    fn display_formatting_variants() {
        let e1 = TrishulError::MibNotFound {
            name: "FOO-MIB".to_owned(),
            searched: vec!["./mibs".to_owned()],
        };
        assert!(e1.to_string().contains("FOO-MIB"));

        let e2 = TrishulError::Parse {
            module: Some("TEST-MIB".to_owned()),
            line: 12,
            column: 4,
            token: "BAD".to_owned(),
            expected: vec!["DEFINITIONS".to_owned()],
            hint: None,
            excerpt: "TEST-MIB BAD".to_owned(),
        };
        let msg = e2.to_string();
        assert!(msg.contains("TEST-MIB"));
        assert!(msg.contains("line 12, column 4"));
        assert!(msg.contains("BAD"));

        let e3 = TrishulError::CircularDependency {
            cycle: vec!["A".to_owned(), "B".to_owned(), "A".to_owned()],
        };
        assert!(e3.to_string().contains("A -> B -> A"));
    }
}
