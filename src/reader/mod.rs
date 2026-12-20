//! Hardened MIB source readers (`FileReader`, `ZipReader`, `HttpReader`) and fallback chain.

use std::fmt::Write as _;
use std::io::Read;
use std::path::PathBuf;

use crate::config::validate_mib_name;
use crate::error::TrishulError;

pub mod file_reader;
#[cfg(feature = "http")]
pub mod http_reader;
#[cfg(feature = "zip")]
pub mod zip_reader;

pub use file_reader::FileReader;
#[cfg(feature = "http")]
pub use http_reader::{HttpReader, is_blocked_ip};
#[cfg(feature = "zip")]
pub use zip_reader::{MAX_NESTED_ZIPS, MAX_ZIP_DEPTH, ZipReader};

/// Standard filename extensions probed when locating a MIB module by name.
pub const MIB_EXTENSIONS: &[&str] = &["", ".mib", ".txt", ".my"];

/// Maximum leading byte count inspected when scanning misnamed files for `DEFINITIONS ::= BEGIN`.
pub(crate) const HEADER_SNIFF_LIMIT: usize = 64 * 1024;

/// A MIB source payload retrieved by a [`MibReader`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedMib {
    /// Decoded MIB source text (UTF-8 or lossless Latin-1 fallback).
    pub content: String,
    /// Local filesystem path if fetched from a local file, otherwise `None`.
    pub source_path: Option<PathBuf>,
    /// Human-readable origin descriptor (file path, `zip:...`, or URL).
    pub origin: String,
    /// Module name declared in `<Name> DEFINITIONS ::= BEGIN`, if detected.
    pub declared_name: Option<String>,
    /// Lowercase SHA-256 hex digest of the decoded source bytes.
    pub fingerprint: String,
    /// Whether this MIB originated from a local file on disk.
    pub is_local_file: bool,
}

/// Alias for [`FetchedMib`] matching `MASTERPLAN.md` naming.
pub type MibSource = FetchedMib;

/// Abstraction over a MIB source (local directory, ZIP archive, or HTTP endpoint).
pub trait MibReader: Send + Sync {
    /// Fetches the requested MIB module by name.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::MibNotFound`] when the module is absent from this source,
    /// [`TrishulError::InvalidMibName`] for invalid names, [`TrishulError::MibSizeLimit`]
    /// if the source exceeds `max_size`, or [`TrishulError::Writer`] / [`TrishulError::Network`]
    /// on I/O, security, or transport failures.
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError>;

    /// Human-readable identifier for this reader source.
    fn source_name(&self) -> &str;

    /// Convenience alias for [`MibReader::fetch`].
    ///
    /// # Errors
    ///
    /// Propagates any error from [`MibReader::fetch`].
    fn read(&self, name: &str) -> Result<FetchedMib, TrishulError> {
        self.fetch(name)
    }
}

/// Ordered fallback chain of [`MibReader`] implementations.
///
/// Continues to the next reader on [`TrishulError::MibNotFound`] and short-circuits
/// immediately on size-limit, security, validation, network, or I/O errors.
#[derive(Default)]
pub struct ReaderChain {
    readers: Vec<Box<dyn MibReader>>,
}

impl std::fmt::Debug for ReaderChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.readers.iter().map(|r| r.source_name()).collect();
        f.debug_struct("ReaderChain")
            .field("readers", &names)
            .finish()
    }
}

impl ReaderChain {
    /// Creates an empty [`ReaderChain`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a [`ReaderChain`] pre-populated with the given boxed readers.
    #[must_use]
    pub fn with_readers(readers: Vec<Box<dyn MibReader>>) -> Self {
        Self { readers }
    }

    /// Appends a reader to the end of the fallback chain.
    pub fn push<R: MibReader + 'static>(&mut self, reader: R) {
        self.readers.push(Box::new(reader));
    }

    /// Appends a boxed reader to the end of the fallback chain.
    pub fn push_boxed(&mut self, reader: Box<dyn MibReader>) {
        self.readers.push(reader);
    }

    /// Returns `true` if no readers are registered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.readers.is_empty()
    }

    /// Returns the number of registered readers.
    #[must_use]
    pub fn len(&self) -> usize {
        self.readers.len()
    }
}

impl MibReader for ReaderChain {
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError> {
        validate_mib_name(mib_name)?;

        let mut all_searched = Vec::new();
        for reader in &self.readers {
            match reader.fetch(mib_name) {
                Ok(mib) => return Ok(mib),
                Err(TrishulError::MibNotFound { searched, .. }) => {
                    if searched.is_empty() {
                        all_searched.push(reader.source_name().to_owned());
                    } else {
                        all_searched.extend(searched);
                    }
                }
                Err(err) => return Err(err),
            }
        }

        Err(TrishulError::MibNotFound {
            name: mib_name.to_owned(),
            searched: all_searched,
        })
    }

    fn source_name(&self) -> &'static str {
        "ReaderChain"
    }
}

/// Reads at most `max_size + 1` bytes from `reader`, returning `Ok(None)` if `max_size` is exceeded.
///
/// # Errors
///
/// Returns any I/O error encountered while reading from `reader`.
pub fn read_bounded_bytes<R: Read>(
    reader: R,
    max_size: usize,
) -> std::io::Result<Option<Vec<u8>>> {
    let limit = (max_size as u64).saturating_add(1);
    let mut buf = Vec::with_capacity(max_size.min(64 * 1024));
    reader.take(limit).read_to_end(&mut buf)?;
    if buf.len() > max_size {
        Ok(None)
    } else {
        Ok(Some(buf))
    }
}

/// Computes a lowercase hexadecimal SHA-256 digest of `data` without external dependencies.
#[must_use]
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
pub(crate) fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, &word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut hex = String::with_capacity(64);
    for word in state {
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    struct StubReader {
        name: &'static str,
        outcome: Result<FetchedMib, TrishulError>,
    }

    impl MibReader for StubReader {
        fn fetch(&self, _mib_name: &str) -> Result<FetchedMib, TrishulError> {
            self.outcome.clone()
        }

        fn source_name(&self) -> &str {
            self.name
        }
    }

    #[test]
    fn reader_chain_continues_on_not_found_and_short_circuits_on_fatal() {
        let mut chain = ReaderChain::new();
        chain.push(StubReader {
            name: "first",
            outcome: Err(TrishulError::MibNotFound {
                name: "FOO-MIB".to_owned(),
                searched: vec!["first:/a".to_owned()],
            }),
        });
        chain.push(StubReader {
            name: "second",
            outcome: Err(TrishulError::MibSizeLimit {
                name: "FOO-MIB".to_owned(),
                limit_bytes: 100,
                actual_bytes: None,
            }),
        });
        chain.push(StubReader {
            name: "third",
            outcome: Ok(FetchedMib {
                content: "FOO-MIB DEFINITIONS ::= BEGIN END".to_owned(),
                source_path: None,
                origin: "third".to_owned(),
                declared_name: Some("FOO-MIB".to_owned()),
                fingerprint: sha256_hex(b"FOO-MIB DEFINITIONS ::= BEGIN END"),
                is_local_file: false,
            }),
        });

        let err = chain.fetch("FOO-MIB").unwrap_err();
        assert!(matches!(err, TrishulError::MibSizeLimit { .. }));
    }
}
