//! Crate version and producer identification helpers.

/// Semantic version of `trishul-smi` from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Returns the formatted producer version string (e.g., `"trishul-smi/0.1.0"`).
#[must_use]
pub fn get_producer_version() -> String {
    format!("trishul-smi/{VERSION}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_matches_cargo_pkg() {
        assert_ne!(VERSION, "");
        assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn producer_version_format() {
        let pv = get_producer_version();
        assert_eq!(pv, format!("trishul-smi/{VERSION}"));
    }
}
