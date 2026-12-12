//! Core constants for SMIv1/SMIv2 compilation, OID resolution, and JSON IR v1.1.

/// The 11 base RFC SMI modules (including legacy `RFC-1213` alias for `RFC1213-MIB`)
/// recognized without external resolution.
pub const BASE_MIBS: &[&str] = &[
    "SNMPv2-SMI",
    "SNMPv2-TC",
    "SNMPv2-CONF",
    "SNMPv2-MIB",
    "SNMPv2-SMI-v1",
    "SNMPv2-TC-v1",
    "RFC1155-SMI",
    "RFC1213-MIB",
    "RFC-1213",
    "RFC-1212",
    "RFC-1215",
];

/// The 21 well-known OID roots and their numeric arc paths.
pub const WELL_KNOWN_OIDS: &[(&str, &[u32])] = &[
    ("iso", &[1]),
    ("ccitt", &[0]),
    ("joint-iso-ccitt", &[2]),
    ("org", &[1, 3]),
    ("dod", &[1, 3, 6]),
    ("internet", &[1, 3, 6, 1]),
    ("directory", &[1, 3, 6, 1, 1]),
    ("mgmt", &[1, 3, 6, 1, 2]),
    ("mib-2", &[1, 3, 6, 1, 2, 1]),
    ("transmission", &[1, 3, 6, 1, 2, 1, 10]),
    ("experimental", &[1, 3, 6, 1, 3]),
    ("private", &[1, 3, 6, 1, 4]),
    ("enterprises", &[1, 3, 6, 1, 4, 1]),
    ("security", &[1, 3, 6, 1, 5]),
    ("snmpV2", &[1, 3, 6, 1, 6]),
    ("snmpDomains", &[1, 3, 6, 1, 6, 1]),
    ("snmpProxys", &[1, 3, 6, 1, 6, 2]),
    ("snmpModules", &[1, 3, 6, 1, 6, 3]),
    ("snmpMIB", &[1, 3, 6, 1, 6, 3, 1]),
    ("snmpMIBObjects", &[1, 3, 6, 1, 6, 3, 1, 1]),
    ("snmpTraps", &[1, 3, 6, 1, 6, 3, 1, 1, 5]),
];

/// Emitted JSON IR schema version (`"1.1"`).
pub const JSON_IR_SCHEMA_VERSION: &str = "1.1";

/// Producer identifier required by `trishul-snmp-rust` JSON IR v1.1 contract.
pub const GENERATED_BY: &str = "trishul-smi";

/// Disk cache schema version.
pub const CACHE_SCHEMA_VERSION: u32 = 2;

/// Fixed ISO-8601 timestamp emitted when `--reproducible` is enabled.
pub const REPRODUCIBLE_GENERATED_AT: &str = "1970-01-01T00:00:00Z";

/// Mapping from SMI macro/object keyword to JSON IR `class`.
pub const OBJECT_TYPE_TO_CLASS: &[(&str, &str)] = &[
    ("OBJECT-TYPE", "objecttype"),
    ("MODULE-IDENTITY", "moduleidentity"),
    ("OBJECT-IDENTITY", "objectidentity"),
    ("NOTIFICATION-TYPE", "notificationtype"),
    ("TRAP-TYPE", "traptype"),
    ("OBJECT-GROUP", "objectgroup"),
    ("NOTIFICATION-GROUP", "notificationgroup"),
    ("MODULE-COMPLIANCE", "modulecompliance"),
    ("AGENT-CAPABILITIES", "agentcapabilities"),
    ("OBJECT IDENTIFIER", "objectidentifier"),
];

/// Maps an SMI `object_type` string to its JSON IR `class` name.
#[must_use]
pub fn object_type_to_class(object_type: &str) -> Option<&'static str> {
    OBJECT_TYPE_TO_CLASS
        .iter()
        .find(|(k, _)| *k == object_type)
        .map(|(_, v)| *v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_mibs_exact_eleven() {
        assert_eq!(BASE_MIBS.len(), 11);
        let expected = [
            "SNMPv2-SMI",
            "SNMPv2-TC",
            "SNMPv2-CONF",
            "SNMPv2-MIB",
            "SNMPv2-SMI-v1",
            "SNMPv2-TC-v1",
            "RFC1155-SMI",
            "RFC1213-MIB",
            "RFC-1213",
            "RFC-1212",
            "RFC-1215",
        ];
        assert_eq!(BASE_MIBS, expected);
    }

    #[test]
    fn well_known_oids_exact_twenty_one() {
        assert_eq!(WELL_KNOWN_OIDS.len(), 21);
        let expected: &[(&str, &[u32])] = &[
            ("iso", &[1]),
            ("ccitt", &[0]),
            ("joint-iso-ccitt", &[2]),
            ("org", &[1, 3]),
            ("dod", &[1, 3, 6]),
            ("internet", &[1, 3, 6, 1]),
            ("directory", &[1, 3, 6, 1, 1]),
            ("mgmt", &[1, 3, 6, 1, 2]),
            ("mib-2", &[1, 3, 6, 1, 2, 1]),
            ("transmission", &[1, 3, 6, 1, 2, 1, 10]),
            ("experimental", &[1, 3, 6, 1, 3]),
            ("private", &[1, 3, 6, 1, 4]),
            ("enterprises", &[1, 3, 6, 1, 4, 1]),
            ("security", &[1, 3, 6, 1, 5]),
            ("snmpV2", &[1, 3, 6, 1, 6]),
            ("snmpDomains", &[1, 3, 6, 1, 6, 1]),
            ("snmpProxys", &[1, 3, 6, 1, 6, 2]),
            ("snmpModules", &[1, 3, 6, 1, 6, 3]),
            ("snmpMIB", &[1, 3, 6, 1, 6, 3, 1]),
            ("snmpMIBObjects", &[1, 3, 6, 1, 6, 3, 1, 1]),
            ("snmpTraps", &[1, 3, 6, 1, 6, 3, 1, 1, 5]),
        ];
        assert_eq!(WELL_KNOWN_OIDS, expected);
    }

    #[test]
    fn schema_and_reproducible_constants() {
        assert_eq!(JSON_IR_SCHEMA_VERSION, "1.1");
        assert_eq!(GENERATED_BY, "trishul-smi");
        assert_eq!(CACHE_SCHEMA_VERSION, 2);
        assert_eq!(REPRODUCIBLE_GENERATED_AT, "1970-01-01T00:00:00Z");
    }

    #[test]
    fn object_type_class_mapping() {
        assert_eq!(object_type_to_class("OBJECT-TYPE"), Some("objecttype"));
        assert_eq!(
            object_type_to_class("MODULE-IDENTITY"),
            Some("moduleidentity")
        );
        assert_eq!(
            object_type_to_class("NOTIFICATION-TYPE"),
            Some("notificationtype")
        );
        assert_eq!(object_type_to_class("TRAP-TYPE"), Some("traptype"));
        assert_eq!(
            object_type_to_class("OBJECT IDENTIFIER"),
            Some("objectidentifier")
        );
        assert_eq!(object_type_to_class("UNKNOWN"), None);
    }
}
