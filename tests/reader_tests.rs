//! Integration tests for Phase 4 MIB readers and security hardening.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
#[cfg(any(feature = "zip", feature = "http"))]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use trishul_smi::{FileReader, MibReader, ReaderChain, TrishulError};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("trishul_smi_test_{prefix}_{pid}_{id}"));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn file_reader_probes_extensions_and_extracts_metadata() {
    let dir = TempDir::new("file_ext");
    for (idx, ext) in ["", ".mib", ".txt", ".my"].iter().enumerate() {
        let name = format!("EXT-{idx}-MIB");
        let content = format!("{name} DEFINITIONS ::= BEGIN\nEND\n");
        fs::write(dir.path().join(format!("{name}{ext}")), &content).unwrap();

        let reader = FileReader::new(dir.path(), 1024 * 1024).unwrap();
        let fetched = reader.fetch(&name).unwrap();
        assert_eq!(fetched.content, content);
        assert_eq!(fetched.declared_name.as_deref(), Some(name.as_str()));
        assert!(fetched.is_local_file);
        assert!(fetched.source_path.is_some());
        assert_eq!(fetched.fingerprint.len(), 64);
    }
}

#[test]
fn file_reader_enforces_max_size_toctou_safe() {
    let dir = TempDir::new("file_size");
    let exact = "A".repeat(100);
    let over = "B".repeat(101);
    fs::write(dir.path().join("EXACT-MIB.mib"), &exact).unwrap();
    fs::write(dir.path().join("OVER-MIB.mib"), &over).unwrap();

    let reader = FileReader::new(dir.path(), 100).unwrap();
    assert_eq!(reader.fetch("EXACT-MIB").unwrap().content, exact);

    let err = reader.fetch("OVER-MIB").unwrap_err();
    assert!(matches!(
        err,
        TrishulError::MibSizeLimit {
            limit_bytes: 100,
            ..
        }
    ));
}

#[test]
fn file_reader_decodes_latin1_fallback() {
    let dir = TempDir::new("file_latin1");
    let mut raw = b"LATIN1-MIB DEFINITIONS ::= BEGIN\n-- caf".to_vec();
    raw.push(0xE9); // 'é' in ISO-8859-1, invalid standalone UTF-8
    raw.extend_from_slice(b"\nEND\n");
    fs::write(dir.path().join("LATIN1-MIB.mib"), &raw).unwrap();

    let reader = FileReader::new(dir.path(), 1024 * 1024).unwrap();
    let fetched = reader.fetch("LATIN1-MIB").unwrap();
    assert!(fetched.content.contains("café"));
    assert_eq!(fetched.declared_name.as_deref(), Some("LATIN1-MIB"));
}

#[test]
fn file_reader_discovers_misnamed_file_via_header_scan() {
    let dir = TempDir::new("file_misnamed");
    let content = "-- Vendor header\nCUSTOM-VENDOR-MIB DEFINITIONS ::= BEGIN\nEND\n";
    fs::write(dir.path().join("arbitrary_vendor_dump.dat"), content).unwrap();

    let reader = FileReader::new(dir.path(), 1024 * 1024).unwrap();
    let fetched = reader.fetch("CUSTOM-VENDOR-MIB").unwrap();
    assert_eq!(fetched.content, content);
    assert_eq!(fetched.declared_name.as_deref(), Some("CUSTOM-VENDOR-MIB"));
}

#[cfg(unix)]
#[test]
fn file_reader_blocks_symlink_escape_and_allows_contained_symlink() {
    use std::os::unix::fs::symlink;

    let root = TempDir::new("file_symlink_root");
    let outside = TempDir::new("file_symlink_outside");

    let secret = outside.path().join("secret.mib");
    fs::write(&secret, "SECRET-MIB DEFINITIONS ::= BEGIN END").unwrap();
    symlink(&secret, root.path().join("SECRET-MIB.mib")).unwrap();

    let inside_target = root.path().join("real_inside.mib");
    fs::write(&inside_target, "INSIDE-MIB DEFINITIONS ::= BEGIN END").unwrap();
    symlink(&inside_target, root.path().join("INSIDE-MIB.mib")).unwrap();

    let reader = FileReader::new(root.path(), 1024 * 1024).unwrap();
    assert!(reader.fetch("INSIDE-MIB").is_ok());

    let err = reader.fetch("SECRET-MIB").unwrap_err();
    assert!(
        matches!(err, TrishulError::Writer { .. }),
        "expected symlink escape error, got: {err:?}"
    );
}

#[test]
fn reader_chain_falls_back_on_not_found_and_short_circuits_on_limit() {
    let dir1 = TempDir::new("chain_1");
    let dir2 = TempDir::new("chain_2");

    fs::write(dir1.path().join("OVERSIZE-MIB.mib"), "X".repeat(200)).unwrap();
    fs::write(
        dir2.path().join("OVERSIZE-MIB.mib"),
        "OVERSIZE-MIB DEFINITIONS ::= BEGIN END",
    )
    .unwrap();
    fs::write(
        dir2.path().join("SECOND-MIB.mib"),
        "SECOND-MIB DEFINITIONS ::= BEGIN END",
    )
    .unwrap();

    let mut chain = ReaderChain::new();
    chain.push(FileReader::new(dir1.path(), 50).unwrap());
    chain.push(FileReader::new(dir2.path(), 1024).unwrap());

    // Falls back on MibNotFound
    let second = chain.fetch("SECOND-MIB").unwrap();
    assert_eq!(second.declared_name.as_deref(), Some("SECOND-MIB"));

    // Short-circuits on MibSizeLimit
    let err = chain.fetch("OVERSIZE-MIB").unwrap_err();
    assert!(matches!(err, TrishulError::MibSizeLimit { .. }));

    // Rejects invalid MIB names before touching readers
    let bad = chain.fetch("../etc/passwd").unwrap_err();
    assert!(matches!(bad, TrishulError::InvalidMibName { .. }));
}

#[cfg(feature = "zip")]
mod zip_tests {
    use super::*;
    use std::io::Cursor;
    use trishul_smi::{MAX_NESTED_ZIPS, MAX_ZIP_DEPTH, ZipReader};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    fn make_zip_bytes(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            for (name, data, mode) in entries {
                let opts =
                    SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
                if mode.is_some() {
                    let target = std::str::from_utf8(data).unwrap();
                    writer.add_symlink(*name, target, opts).unwrap();
                } else {
                    writer.start_file(*name, opts).unwrap();
                    writer.write_all(data).unwrap();
                }
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn zip_reader_reads_named_and_misnamed_entries() {
        let dir = TempDir::new("zip_basic");
        let zip_path = dir.path().join("mibs.zip");
        let data = make_zip_bytes(&[
            (
                "subdir/IF-MIB.mib",
                b"IF-MIB DEFINITIONS ::= BEGIN END",
                None,
            ),
            (
                "vendor/weird_name.dat",
                b"MISNAMED-MIB DEFINITIONS ::= BEGIN END",
                None,
            ),
        ]);
        fs::write(&zip_path, data).unwrap();

        let reader = ZipReader::new(&zip_path, 64 * 1024).unwrap();
        let if_mib = reader.fetch("IF-MIB").unwrap();
        assert_eq!(if_mib.declared_name.as_deref(), Some("IF-MIB"));
        assert!(!if_mib.is_local_file);

        let misnamed = reader.fetch("MISNAMED-MIB").unwrap();
        assert_eq!(misnamed.declared_name.as_deref(), Some("MISNAMED-MIB"));
    }

    #[test]
    fn zip_reader_rejects_zip_bomb_exceeding_max_size() {
        let dir = TempDir::new("zip_bomb");
        let zip_path = dir.path().join("bomb.zip");
        let big = vec![b'A'; 512];
        let data = make_zip_bytes(&[("BOMB-MIB.mib", &big, None)]);
        fs::write(&zip_path, data).unwrap();

        let reader = ZipReader::new(&zip_path, 128).unwrap();
        let err = reader.fetch("BOMB-MIB").unwrap_err();
        assert!(matches!(
            err,
            TrishulError::MibSizeLimit {
                limit_bytes: 128,
                ..
            }
        ));
    }

    #[test]
    fn zip_reader_rejects_path_traversal_and_symlinks() {
        let dir = TempDir::new("zip_traversal");

        let trav_zip = dir.path().join("trav.zip");
        fs::write(
            &trav_zip,
            make_zip_bytes(&[("../../EVIL-MIB.mib", b"EVIL", None)]),
        )
        .unwrap();
        let reader_trav = ZipReader::new(&trav_zip, 4096).unwrap();
        assert!(matches!(
            reader_trav.fetch("EVIL-MIB"),
            Err(TrishulError::Writer { .. })
        ));

        let abs_zip = dir.path().join("abs.zip");
        fs::write(
            &abs_zip,
            make_zip_bytes(&[("/etc/EVIL-MIB.mib", b"EVIL", None)]),
        )
        .unwrap();
        let reader_abs = ZipReader::new(&abs_zip, 4096).unwrap();
        assert!(matches!(
            reader_abs.fetch("EVIL-MIB"),
            Err(TrishulError::Writer { .. })
        ));

        let sym_zip = dir.path().join("sym.zip");
        fs::write(
            &sym_zip,
            make_zip_bytes(&[("SYM-MIB.mib", b"/etc/passwd", Some(0o120_777))]),
        )
        .unwrap();
        let reader_sym = ZipReader::new(&sym_zip, 4096).unwrap();
        assert!(matches!(
            reader_sym.fetch("SYM-MIB"),
            Err(TrishulError::Writer { .. })
        ));
    }

    #[test]
    fn zip_reader_enforces_max_nested_depth_of_five() {
        let dir = TempDir::new("zip_depth");

        // Depth 5 (allowed): outer -> z1 -> z2 -> z3 -> z4 -> z5(DEEP-MIB.mib)
        let mut inner_ok =
            make_zip_bytes(&[("DEEP-MIB.mib", b"DEEP-MIB DEFINITIONS ::= BEGIN END", None)]);
        for level in (1..=MAX_ZIP_DEPTH).rev() {
            let name = format!("level_{level}.zip");
            inner_ok = make_zip_bytes(&[(&name, &inner_ok, None)]);
        }
        let ok_path = dir.path().join("depth_ok.zip");
        fs::write(&ok_path, inner_ok).unwrap();
        let ok_reader = ZipReader::new(&ok_path, 64 * 1024).unwrap();
        assert!(ok_reader.fetch("DEEP-MIB").is_ok());

        // Depth 6 (> MAX_ZIP_DEPTH, rejected)
        let mut inner_too_deep =
            make_zip_bytes(&[("DEEP-MIB.mib", b"DEEP-MIB DEFINITIONS ::= BEGIN END", None)]);
        for level in (1..=MAX_ZIP_DEPTH + 1).rev() {
            let name = format!("level_{level}.zip");
            inner_too_deep = make_zip_bytes(&[(&name, &inner_too_deep, None)]);
        }
        let bad_path = dir.path().join("depth_bad.zip");
        fs::write(&bad_path, inner_too_deep).unwrap();
        let bad_reader = ZipReader::new(&bad_path, 64 * 1024).unwrap();
        assert!(matches!(
            bad_reader.fetch("DEEP-MIB"),
            Err(TrishulError::Writer { .. })
        ));
    }

    #[test]
    fn zip_reader_enforces_max_nested_count_of_32() {
        let dir = TempDir::new("zip_count");
        let empty_zip = make_zip_bytes(&[("OTHER.mib", b"OTHER DEFINITIONS ::= BEGIN END", None)]);

        let mut entries = Vec::new();
        let names: Vec<String> = (0..=MAX_NESTED_ZIPS)
            .map(|i| format!("nested_{i:02}.zip"))
            .collect();
        for name in &names {
            entries.push((name.as_str(), empty_zip.as_slice(), None));
        }

        let zip_path = dir.path().join("many.zip");
        fs::write(&zip_path, make_zip_bytes(&entries)).unwrap();

        let reader = ZipReader::new(&zip_path, 64 * 1024).unwrap();
        let err = reader.fetch("MISSING-MIB").unwrap_err();
        assert!(
            matches!(err, TrishulError::Writer { .. }),
            "expected nested ZIP count limit error, got: {err:?}"
        );
    }

    #[test]
    fn zip_reader_enforces_4x_aggregate_budget_during_pass2_header_sniff() {
        let dir = TempDir::new("zip_pass2_budget");
        let max_size = 200usize;
        // 5 non-matching entries * 200 bytes = 1000 bytes > 4 * 200 = 800 aggregate budget.
        let payload = vec![b'X'; 200];
        let entries: Vec<(&str, &[u8], Option<u32>)> = vec![
            ("other_1.dat", payload.as_slice(), None),
            ("other_2.dat", payload.as_slice(), None),
            ("other_3.dat", payload.as_slice(), None),
            ("other_4.dat", payload.as_slice(), None),
            ("other_5.dat", payload.as_slice(), None),
        ];
        let zip_path = dir.path().join("pass2_budget.zip");
        fs::write(&zip_path, make_zip_bytes(&entries)).unwrap();

        let reader = ZipReader::new(&zip_path, max_size).unwrap();
        let err = reader.fetch("MISSING-MIB").unwrap_err();
        assert!(
            matches!(
                err,
                TrishulError::MibSizeLimit {
                    limit_bytes: 800,
                    ..
                }
            ),
            "expected 4x aggregate budget MibSizeLimit in Pass 2 sniff, got: {err:?}"
        );
    }

    #[test]
    fn zip_reader_enforces_4x_aggregate_nested_budget() {
        let dir = TempDir::new("zip_budget");
        let max_size = 512usize;
        // Each nested zip contains 1100 bytes uncompressed (~1100+ bytes zip payload),
        // so 3 nested zips exceed 4 * 512 = 2048 aggregate bytes.
        let payload = vec![b'Z'; 1100];
        let nested_zip = make_zip_bytes(&[("OTHER.mib", &payload, None)]);
        assert!(nested_zip.len() > max_size);

        let outer = make_zip_bytes(&[
            ("n1.zip", &nested_zip, None),
            ("n2.zip", &nested_zip, None),
            ("n3.zip", &nested_zip, None),
        ]);
        let zip_path = dir.path().join("budget.zip");
        fs::write(&zip_path, outer).unwrap();

        let reader = ZipReader::new(&zip_path, max_size).unwrap();
        let err = reader.fetch("MISSING-MIB").unwrap_err();
        assert!(
            matches!(err, TrishulError::MibSizeLimit { .. }),
            "expected 4x aggregate budget MibSizeLimit, got: {err:?}"
        );
    }
}

#[cfg(feature = "http")]
mod http_tests {
    use std::net::IpAddr;
    use std::time::Duration;
    use trishul_smi::{HttpReader, MibReader, TrishulError, is_blocked_ip};

    #[test]
    fn ssrf_blocks_all_required_non_global_ipv4_and_ipv6_ranges() {
        let blocked = [
            // IPv4 loopback
            "127.0.0.1",
            "127.255.255.254",
            // IPv4 RFC1918 private
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.0.1",
            "192.168.255.254",
            // IPv4 link-local
            "169.254.169.254",
            // IPv4 CGNAT (100.64.0.0/10)
            "100.64.0.1",
            "100.127.255.254",
            // IPv4 multicast / unspecified / broadcast / documentation / reserved
            "224.0.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "192.0.2.1",
            "198.51.100.1",
            "203.0.113.1",
            "198.18.0.1",
            "240.0.0.1",
            // IPv6 loopback / unspecified / multicast / link-local / ULA / documentation
            "::1",
            "::",
            "ff02::1",
            "fe80::1",
            "fc00::1",
            "fd12:3456:789a::1",
            "2001:db8::1",
            // Discard-Only (100::/64)
            "100::1",
            // IPv4-mapped IPv6 (::ffff:0:0/96) & IPv4-translated (::ffff:0:0:0/96)
            "::ffff:127.0.0.1",
            "::ffff:0:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:8.8.8.8",
            // 6to4 (2002::/16)
            "2002:7f00:1::1",
            // Teredo (2001::/32)
            "2001:0:4136:e378::1",
            // NAT64 (64:ff9b::/96 & 64:ff9b:1::/48)
            "64:ff9b::127.0.0.1",
            "64:ff9b:1::1",
        ];

        for ip_str in blocked {
            let ip: IpAddr = ip_str.parse().unwrap();
            assert!(is_blocked_ip(ip), "expected SSRF block for {ip_str}");
        }

        for allowed in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
            let ip: IpAddr = allowed.parse().unwrap();
            assert!(
                !is_blocked_ip(ip),
                "expected global IP {allowed} to be allowed"
            );
        }
    }

    #[test]
    fn http_reader_blocks_loopback_and_localhost_via_ssrf_and_dns_pinning() {
        for url in [
            "http://127.0.0.1:18080/@mib@",
            "http://[::1]:18080/@mib@",
            "http://localhost:18080/@mib@",
        ] {
            let reader =
                HttpReader::new(vec![url.to_owned()], Duration::from_secs(2), 0, 1024).unwrap();
            let err = reader.fetch("IF-MIB").unwrap_err();
            assert!(
                matches!(err, TrishulError::Network { ref message, .. } if message.contains("SSRF protection blocked")),
                "expected SSRF block for {url}, got: {err:?}"
            );
        }
    }
}
