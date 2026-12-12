//! Compiler configuration and input validation helpers.

use std::path::PathBuf;
use std::time::Duration;

use crate::error::TrishulError;

/// Maximum permitted byte length of a validated MIB module name.
pub const MAX_MIB_NAME_LEN: usize = 250;

/// Default remote MIB URL templates.
pub const DEFAULT_SOURCES: &[&str] = &[
    "https://mibs.pysnmp.com/asn1/@mib@",
    "https://mibbrowser.online/mibs/@mib@.mib",
];

/// Configuration for MIB fetching, parsing, caching, and output emission.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct CompilerConfig {
    /// Ordered list of remote URL templates (`@mib@` placeholder) or source identifiers.
    pub sources: Vec<String>,
    /// Directory where compiled JSON IR modules and sidecars are written.
    pub output_dir: PathBuf,
    /// Requested output formats (default: `["json"]`).
    pub formats: Vec<String>,
    /// HTTP request timeout (must be greater than zero).
    pub http_timeout: Duration,
    /// Number of HTTP retry attempts on transient errors.
    pub http_retries: u32,
    /// Optional disk cache directory (`None` disables caching).
    pub cache_dir: Option<PathBuf>,
    /// Cache entry time-to-live in days (`0` means never expire).
    pub cache_ttl_days: u64,
    /// Maximum allowed MIB source size in bytes (must be greater than zero).
    pub max_mib_size: usize,
    /// Omit `DESCRIPTION`, `ORGANIZATION`, `CONTACT-INFO`, and revision descriptions.
    pub no_texts: bool,
    /// Emit `manifest.json` sidecar in `output_dir`.
    pub emit_manifest: bool,
    /// Emit `oid_index.json` sidecar in `output_dir`.
    pub emit_oid_index: bool,
    /// Run compilation without writing output files to disk.
    pub dry_run: bool,
    /// Fix `generated_at` to [`crate::constants::REPRODUCIBLE_GENERATED_AT`].
    pub reproducible: bool,
    /// Enable permissive parsing mode for common vendor MIB quirks.
    pub permissive: bool,
    /// Polling interval for watch mode.
    pub poll_interval: Duration,
    /// Debounce window for watch mode.
    pub debounce_window: Duration,
    /// Optional worker thread count (`None` uses default parallelism; `Some(1)` runs sequentially).
    pub jobs: Option<usize>,
}

impl Default for CompilerConfig {
    fn default() -> Self {
        Self {
            sources: DEFAULT_SOURCES.iter().map(|s| (*s).to_owned()).collect(),
            output_dir: PathBuf::from("./mibs-output"),
            formats: vec!["json".to_owned()],
            http_timeout: Duration::from_secs(30),
            http_retries: 3,
            cache_dir: default_cache_dir(),
            cache_ttl_days: 7,
            max_mib_size: 10 * 1024 * 1024,
            no_texts: false,
            emit_manifest: false,
            emit_oid_index: false,
            dry_run: false,
            reproducible: false,
            permissive: false,
            poll_interval: Duration::from_millis(500),
            debounce_window: Duration::from_millis(300),
            jobs: None,
        }
    }
}

impl CompilerConfig {
    /// Validates configuration invariants (positive timeouts, non-zero size limit, valid source URLs).
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidConfig`] or [`TrishulError::InvalidUrl`] if any field is invalid.
    pub fn validate(&self) -> Result<(), TrishulError> {
        if self.http_timeout.is_zero() {
            return Err(TrishulError::InvalidConfig {
                field: "http_timeout".to_owned(),
                reason: "must be greater than zero".to_owned(),
            });
        }
        if self.max_mib_size == 0 {
            return Err(TrishulError::InvalidConfig {
                field: "max_mib_size".to_owned(),
                reason: "must be greater than zero".to_owned(),
            });
        }
        if self.poll_interval.is_zero() {
            return Err(TrishulError::InvalidConfig {
                field: "poll_interval".to_owned(),
                reason: "must be greater than zero".to_owned(),
            });
        }
        if self.jobs == Some(0) {
            return Err(TrishulError::InvalidConfig {
                field: "jobs".to_owned(),
                reason: "must be greater than zero".to_owned(),
            });
        }
        for src in &self.sources {
            validate_source_url(src)?;
        }
        Ok(())
    }
}

/// Resolves `$HOME/.cache/trishul-smi` (or `%USERPROFILE%\.cache\trishul-smi` on Windows).
#[must_use]
pub fn default_cache_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".cache").join("trishul-smi"))
}

/// Validates a MIB module name against path traversal and invalid characters.
///
/// Enforces `^[A-Za-z0-9][A-Za-z0-9._-]*$` with length `<= 250`, rejecting empty names,
/// NUL bytes, control characters, path separators (`/` and `\`), and `..`.
///
/// # Errors
///
/// Returns [`TrishulError::InvalidMibName`] if validation fails.
pub fn validate_mib_name(name: &str) -> Result<(), TrishulError> {
    if name.is_empty() {
        return Err(TrishulError::InvalidMibName {
            name: name.to_owned(),
            reason: "MIB name must not be empty".to_owned(),
        });
    }
    if name.len() > MAX_MIB_NAME_LEN {
        return Err(TrishulError::InvalidMibName {
            name: name.to_owned(),
            reason: format!("MIB name exceeds maximum length of {MAX_MIB_NAME_LEN} characters"),
        });
    }
    if name.contains('\0') {
        return Err(TrishulError::InvalidMibName {
            name: name.to_owned(),
            reason: "MIB name must not contain NUL bytes".to_owned(),
        });
    }
    if name.bytes().any(|b| b.is_ascii_control()) {
        return Err(TrishulError::InvalidMibName {
            name: name.to_owned(),
            reason: "MIB name must not contain control characters".to_owned(),
        });
    }
    if name.contains('/') || name.contains('\\') {
        return Err(TrishulError::InvalidMibName {
            name: name.to_owned(),
            reason: "MIB name must not contain path separators".to_owned(),
        });
    }
    if name.contains("..") {
        return Err(TrishulError::InvalidMibName {
            name: name.to_owned(),
            reason: "MIB name must not contain '..'".to_owned(),
        });
    }

    let bytes = name.as_bytes();
    if !bytes[0].is_ascii_alphanumeric() {
        return Err(TrishulError::InvalidMibName {
            name: name.to_owned(),
            reason: "MIB name must start with an ASCII letter or digit".to_owned(),
        });
    }
    if !bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(TrishulError::InvalidMibName {
            name: name.to_owned(),
            reason: "MIB name may only contain ASCII letters, digits, '.', '_', or '-'".to_owned(),
        });
    }

    Ok(())
}

/// Validates an HTTP/HTTPS URL for scheme, host presence, and absence of control characters.
///
/// # Errors
///
/// Returns [`TrishulError::InvalidUrl`] if the URL is malformed or uses a disallowed scheme.
pub fn validate_url(url: &str) -> Result<(), TrishulError> {
    if url.is_empty() {
        return Err(TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: "URL must not be empty".to_owned(),
        });
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: "URL must not contain whitespace or control characters".to_owned(),
        });
    }

    let rest = if url.len() >= 8 && url.as_bytes()[..8].eq_ignore_ascii_case(b"https://") {
        &url[8..]
    } else if url.len() >= 7 && url.as_bytes()[..7].eq_ignore_ascii_case(b"http://") {
        &url[7..]
    } else {
        return Err(TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: "URL scheme must be 'http' or 'https'".to_owned(),
        });
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err(TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: "URL must include a non-empty host".to_owned(),
        });
    }
    if authority.contains('\\') {
        return Err(TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: "URL authority must not contain backslashes".to_owned(),
        });
    }
    if authority.contains('@') {
        return Err(TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: "URL authority must not contain userinfo".to_owned(),
        });
    }

    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((inner, after)) = bracketed.split_once(']') else {
            return Err(TrishulError::InvalidUrl {
                url: url.to_owned(),
                reason: "unclosed IPv6 bracket in host".to_owned(),
            });
        };
        if inner.contains('[') || inner.contains(']') {
            return Err(TrishulError::InvalidUrl {
                url: url.to_owned(),
                reason: "malformed brackets in host".to_owned(),
            });
        }
        if !after.is_empty() {
            validate_port(url, after)?;
        }
        inner
    } else if let Some((h, port_part)) = authority.split_once(':') {
        validate_port(url, &format!(":{port_part}"))?;
        h
    } else {
        authority
    };

    if host.is_empty() || host == "." || host == ".." || host.contains('[') || host.contains(']') {
        return Err(TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: "URL must include a valid host".to_owned(),
        });
    }

    Ok(())
}

fn validate_port(url: &str, colon_port: &str) -> Result<(), TrishulError> {
    let port_str = colon_port
        .strip_prefix(':')
        .ok_or_else(|| TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: "unexpected characters after host".to_owned(),
        })?;
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: format!("invalid port '{port_str}'"),
        });
    }
    let port: u16 = port_str.parse().map_err(|_| TrishulError::InvalidUrl {
        url: url.to_owned(),
        reason: format!("invalid port '{port_str}'"),
    })?;
    if port == 0 {
        return Err(TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: "port must be between 1 and 65535".to_owned(),
        });
    }
    Ok(())
}

/// Validates a remote MIB source URL template (requires valid `http`/`https` URL and `@mib@` placeholder).
///
/// # Errors
///
/// Returns [`TrishulError::InvalidUrl`] if URL validation fails or `@mib@` is absent.
pub fn validate_source_url(url: &str) -> Result<(), TrishulError> {
    validate_url(url)?;
    if !url.contains("@mib@") {
        return Err(TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: "source URL template must contain '@mib@' placeholder".to_owned(),
        });
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn valid_mib_names() {
        for name in [
            "IF-MIB",
            "SNMPv2-SMI",
            "RFC1213-MIB",
            "A",
            "123-MIB",
            "CISCO_SMI.v2-1",
        ] {
            assert!(validate_mib_name(name).is_ok(), "expected valid: {name}");
        }
        let max_len = "A".repeat(250);
        assert!(validate_mib_name(&max_len).is_ok());
    }

    #[test]
    fn invalid_mib_names() {
        let too_long = "A".repeat(251);
        let invalid_cases = [
            "",
            too_long.as_str(),
            "../etc/passwd",
            "foo/bar",
            "foo\\bar",
            "foo..bar",
            ".hidden",
            "-leading-hyphen",
            "_leading_underscore",
            "MIB\0NAME",
            "MIB\nNAME",
            "MIB NAME",
            "MIB$NAME",
            "MIB:NAME",
            "über-MIB",
        ];
        for case in invalid_cases {
            let res = validate_mib_name(case);
            assert!(res.is_err(), "expected invalid: {case:?}");
            assert!(matches!(res, Err(TrishulError::InvalidMibName { .. })));
        }
    }

    #[test]
    fn valid_urls_and_source_templates() {
        assert!(validate_url("https://mibs.pysnmp.com/asn1/@mib@").is_ok());
        assert!(validate_url("http://example.com:8080/mibs/IF-MIB").is_ok());
        assert!(validate_url("https://[::1]:8443/mibs/@mib@").is_ok());

        assert!(validate_source_url("https://mibs.pysnmp.com/asn1/@mib@").is_ok());
        assert!(validate_source_url("https://mibbrowser.online/mibs/@mib@.mib").is_ok());
    }

    #[test]
    fn invalid_urls_and_source_templates() {
        for bad in [
            "",
            "ftp://example.com/@mib@",
            "file:///etc/passwd",
            "https://",
            "https:///path",
            "https://user:pass@example.com/@mib@",
            "https://example.com:0/@mib@",
            "https://example.com:99999/@mib@",
            "https://[::1/@mib@",
            "https://example.com/no space/@mib@",
        ] {
            assert!(
                matches!(validate_url(bad), Err(TrishulError::InvalidUrl { .. })),
                "expected invalid URL: {bad:?}"
            );
        }

        // Valid URL but missing @mib@ placeholder
        assert!(matches!(
            validate_source_url("https://example.com/mibs/IF-MIB"),
            Err(TrishulError::InvalidUrl { .. })
        ));
    }

    #[test]
    fn compiler_config_defaults_and_validation() {
        let cfg = CompilerConfig::default();
        assert_eq!(
            cfg.sources,
            vec![
                "https://mibs.pysnmp.com/asn1/@mib@",
                "https://mibbrowser.online/mibs/@mib@.mib",
            ]
        );
        assert_eq!(cfg.output_dir, PathBuf::from("./mibs-output"));
        assert_eq!(cfg.formats, vec!["json"]);
        assert_eq!(cfg.http_timeout, Duration::from_secs(30));
        assert_eq!(cfg.http_retries, 3);
        assert_eq!(cfg.cache_ttl_days, 7);
        assert_eq!(cfg.max_mib_size, 10 * 1024 * 1024);
        assert!(!cfg.no_texts);
        assert!(!cfg.emit_manifest);
        assert!(!cfg.emit_oid_index);
        assert!(!cfg.dry_run);
        assert!(!cfg.reproducible);
        assert!(!cfg.permissive);
        assert_eq!(cfg.poll_interval, Duration::from_millis(500));
        assert_eq!(cfg.debounce_window, Duration::from_millis(300));
        assert_eq!(cfg.jobs, None);
        assert!(cfg.validate().is_ok());

        let mut zero_timeout = cfg.clone();
        zero_timeout.http_timeout = Duration::ZERO;
        assert!(matches!(
            zero_timeout.validate(),
            Err(TrishulError::InvalidConfig { .. })
        ));

        let mut zero_size = cfg.clone();
        zero_size.max_mib_size = 0;
        assert!(matches!(
            zero_size.validate(),
            Err(TrishulError::InvalidConfig { .. })
        ));

        let mut zero_poll = cfg.clone();
        zero_poll.poll_interval = Duration::ZERO;
        assert!(matches!(
            zero_poll.validate(),
            Err(TrishulError::InvalidConfig { ref field, .. }) if field == "poll_interval"
        ));

        let mut zero_jobs = cfg.clone();
        zero_jobs.jobs = Some(0);
        assert!(matches!(
            zero_jobs.validate(),
            Err(TrishulError::InvalidConfig { ref field, .. }) if field == "jobs"
        ));

        let mut valid_jobs = cfg.clone();
        valid_jobs.jobs = Some(4);
        assert!(valid_jobs.validate().is_ok());

        let mut bad_source = cfg;
        bad_source.sources = vec!["https://example.com/missing-placeholder".to_owned()];
        assert!(matches!(
            bad_source.validate(),
            Err(TrishulError::InvalidUrl { .. })
        ));
    }

    #[test]
    fn url_validation_audit_regressions() {
        // Case-insensitive HTTP/HTTPS schemes must be accepted.
        assert!(validate_url("HTTPS://example.com/mibs/@mib@").is_ok());
        assert!(validate_url("Http://example.com:8080/mibs/@mib@").is_ok());
        assert!(validate_url("hTtPs://[::1]:443/mibs/@mib@").is_ok());

        // Reject signed ports (+80), empty ports, Unicode whitespace, backslashes in authority,
        // and unbracketed brackets in host.
        for bad in [
            "http://example.com:+80/mibs/@mib@",
            "https://[::1]:+443/mibs/@mib@",
            "http://example.com:/mibs/@mib@",
            "https://example.com/\u{00A0}mibs/@mib@",
            "https://example.com/\u{2003}mibs/@mib@",
            "https://example.com\\evil.com/@mib@",
            "https://example.com]/@mib@",
            "https://example.com]:8080/@mib@",
            "https://exa[mple.com/@mib@",
            "https://[[::1]]/@mib@",
        ] {
            assert!(
                matches!(validate_url(bad), Err(TrishulError::InvalidUrl { .. })),
                "expected invalid URL: {bad:?}"
            );
        }
    }
}
