//! Hardened HTTP/HTTPS MIB reader with `@mib@` URL template expansion, SSRF IP blocklist,
//! per-hop `reqwest::dns::Resolve` DNS pinning, manual redirect validation, exponential backoff,
//! and bounded response streaming.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::redirect::Policy;

use crate::config::{CompilerConfig, validate_mib_name, validate_source_url, validate_url};
use crate::error::TrishulError;
use crate::parser::lexer::decode_bytes_lossy;
use crate::parser::sniffer::extract_declared_module_name;
use crate::reader::{FetchedMib, MibReader, read_bounded_bytes, sha256_hex};

/// Maximum number of manual HTTP redirect hops followed per request.
pub const MAX_REDIRECTS: usize = 5;

/// HTTP/HTTPS MIB reader with SSRF protection and DNS pinning.
#[derive(Debug, Clone)]
pub struct HttpReader {
    sources: Vec<String>,
    client: Client,
    retries: u32,
    max_size: usize,
    source_label: String,
    #[cfg(test)]
    allow_first_hop_loopback: bool,
}

impl HttpReader {
    /// Creates a new [`HttpReader`] from explicit source URL templates, timeout, retries, and size limit.
    ///
    /// # Errors
    ///
    /// Returns [`TrishulError::InvalidConfig`], [`TrishulError::InvalidUrl`], or [`TrishulError::Network`]
    /// if configuration validation or HTTP client construction fails.
    pub fn new(
        sources: Vec<String>,
        timeout: Duration,
        retries: u32,
        max_size: usize,
    ) -> Result<Self, TrishulError> {
        if timeout.is_zero() {
            return Err(TrishulError::InvalidConfig {
                field: "http_timeout".to_owned(),
                reason: "must be greater than zero".to_owned(),
            });
        }
        if max_size == 0 {
            return Err(TrishulError::InvalidConfig {
                field: "max_mib_size".to_owned(),
                reason: "must be greater than zero".to_owned(),
            });
        }
        for src in &sources {
            validate_source_url(src)?;
        }

        let client = Client::builder()
            .timeout(timeout)
            .no_proxy()
            .redirect(Policy::none())
            .dns_resolver(Arc::new(SsrfSafeResolver))
            .build()
            .map_err(|err| TrishulError::Network {
                url: String::new(),
                status: None,
                message: format!("failed to build HTTP client: {err}"),
            })?;

        let source_label = if sources.is_empty() {
            "http:none".to_owned()
        } else {
            format!("http:{}", sources.join(","))
        };

        Ok(Self {
            sources,
            client,
            retries,
            max_size,
            source_label,
            #[cfg(test)]
            allow_first_hop_loopback: false,
        })
    }

    /// Creates a new [`HttpReader`] from a [`CompilerConfig`].
    ///
    /// # Errors
    ///
    /// Propagates any validation or client initialization error from [`HttpReader::new`].
    pub fn from_config(config: &CompilerConfig) -> Result<Self, TrishulError> {
        Self::new(
            config.sources.clone(),
            config.http_timeout,
            config.http_retries,
            config.max_mib_size,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_for_test(
        sources: Vec<String>,
        timeout: Duration,
        retries: u32,
        max_size: usize,
        allow_first_hop_loopback: bool,
    ) -> Result<Self, TrishulError> {
        for src in &sources {
            validate_source_url(src)?;
        }
        let mut builder = Client::builder()
            .timeout(timeout)
            .no_proxy()
            .redirect(Policy::none());
        if !allow_first_hop_loopback {
            builder = builder.dns_resolver(Arc::new(SsrfSafeResolver));
        }
        let client = builder.build().map_err(|err| TrishulError::Network {
            url: String::new(),
            status: None,
            message: format!("failed to build test HTTP client: {err}"),
        })?;

        Ok(Self {
            sources,
            client,
            retries,
            max_size,
            source_label: "http:test".to_owned(),
            allow_first_hop_loopback,
        })
    }

    #[allow(clippy::unused_self)]
    fn validate_hop_url(
        &self,
        url: &str,
        #[cfg_attr(not(test), allow(unused_variables))] hop: usize,
    ) -> Result<(), TrishulError> {
        validate_url(url)?;
        let parsed = reqwest::Url::parse(url).map_err(|err| TrishulError::InvalidUrl {
            url: url.to_owned(),
            reason: err.to_string(),
        })?;
        if let Some(host_str) = parsed.host_str() {
            let trimmed = host_str.trim_start_matches('[').trim_end_matches(']');
            if let Ok(ip) = trimmed.parse::<IpAddr>() {
                #[cfg(test)]
                if self.allow_first_hop_loopback && hop == 0 && ip.is_loopback() {
                    return Ok(());
                }
                if is_blocked_ip(ip) {
                    return Err(TrishulError::Network {
                        url: url.to_owned(),
                        status: None,
                        message: format!("SSRF protection blocked non-global IP address '{ip}'"),
                    });
                }
            }
        }
        Ok(())
    }

    /// Fetches a single expanded URL, following up to `MAX_REDIRECTS` manually with SSRF checks.
    /// Returns `Ok(None)` on 404/410 so caller can try the next source template.
    fn fetch_url_with_redirects(
        &self,
        initial_url: &str,
        mib_name: &str,
    ) -> Result<Option<FetchedMib>, (TrishulError, bool)> {
        let mut current_url = initial_url.to_owned();

        for hop in 0..=MAX_REDIRECTS {
            self.validate_hop_url(&current_url, hop)
                .map_err(|err| (err, false))?;

            let response = self.client.get(&current_url).send().map_err(|err| {
                let full_msg = format_error_chain(&err);
                let is_ssrf = full_msg.contains("SSRF protection blocked");
                (
                    TrishulError::Network {
                        url: current_url.clone(),
                        status: err.status().map(|s| s.as_u16()),
                        message: full_msg,
                    },
                    !is_ssrf,
                )
            })?;

            let status = response.status();
            if status.is_redirection() {
                current_url = resolve_redirect_target(&current_url, &response, hop, status)?;
                continue;
            }

            if status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
                return Ok(None);
            }

            if status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS {
                return Err((
                    TrishulError::Network {
                        url: current_url,
                        status: Some(status.as_u16()),
                        message: format!("HTTP server error {status}"),
                    },
                    true,
                ));
            }

            if !status.is_success() {
                return Err((
                    TrishulError::Network {
                        url: current_url,
                        status: Some(status.as_u16()),
                        message: format!("unexpected HTTP status {status}"),
                    },
                    false,
                ));
            }

            return self
                .read_success_body(response, &current_url, mib_name)
                .map(Some);
        }

        Ok(None)
    }

    fn read_success_body(
        &self,
        response: Response,
        current_url: &str,
        mib_name: &str,
    ) -> Result<FetchedMib, (TrishulError, bool)> {
        if let Some(content_len) = response.content_length()
            && content_len > self.max_size as u64
        {
            return Err((
                TrishulError::MibSizeLimit {
                    name: mib_name.to_owned(),
                    limit_bytes: self.max_size as u64,
                    actual_bytes: Some(content_len),
                },
                false,
            ));
        }

        let Some(bytes) = read_bounded_bytes(response, self.max_size).map_err(|err| {
            (
                TrishulError::Network {
                    url: current_url.to_owned(),
                    status: None,
                    message: format!("failed reading HTTP response body: {err}"),
                },
                true,
            )
        })?
        else {
            return Err((
                TrishulError::MibSizeLimit {
                    name: mib_name.to_owned(),
                    limit_bytes: self.max_size as u64,
                    actual_bytes: None,
                },
                false,
            ));
        };

        let content = decode_bytes_lossy(&bytes).into_owned();
        let declared_name = extract_declared_module_name(&content);
        let fingerprint = sha256_hex(content.as_bytes());
        Ok(FetchedMib {
            content,
            source_path: None,
            origin: current_url.to_owned(),
            declared_name,
            fingerprint,
            is_local_file: false,
        })
    }

    fn fetch_with_retries(
        &self,
        url: &str,
        mib_name: &str,
    ) -> Result<Option<FetchedMib>, TrishulError> {
        let mut attempt = 0u32;
        loop {
            match self.fetch_url_with_redirects(url, mib_name) {
                Ok(found) => return Ok(found),
                Err((err, retryable)) => {
                    if !retryable || attempt >= self.retries {
                        return Err(err);
                    }
                    let shift = attempt.min(5);
                    let delay = Duration::from_millis(100u64.saturating_mul(1u64 << shift));
                    std::thread::sleep(delay);
                    attempt = attempt.saturating_add(1);
                }
            }
        }
    }
}

fn format_error_chain(err: &dyn std::error::Error) -> String {
    use std::fmt::Write as _;
    let mut out = err.to_string();
    let mut current = err.source();
    while let Some(src) = current {
        let _ = write!(out, ": {src}");
        current = src.source();
    }
    out
}

fn resolve_redirect_target(
    current_url: &str,
    response: &Response,
    hop: usize,
    status: StatusCode,
) -> Result<String, (TrishulError, bool)> {
    if hop == MAX_REDIRECTS {
        return Err((
            TrishulError::Network {
                url: current_url.to_owned(),
                status: Some(status.as_u16()),
                message: format!("exceeded maximum redirect limit of {MAX_REDIRECTS}"),
            },
            false,
        ));
    }

    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| {
            (
                TrishulError::Network {
                    url: current_url.to_owned(),
                    status: Some(status.as_u16()),
                    message: "redirect response missing valid Location header".to_owned(),
                },
                false,
            )
        })?;

    let base = reqwest::Url::parse(current_url).map_err(|err| {
        (
            TrishulError::InvalidUrl {
                url: current_url.to_owned(),
                reason: err.to_string(),
            },
            false,
        )
    })?;
    let next_url = base.join(location).map_err(|err| {
        (
            TrishulError::InvalidUrl {
                url: location.to_owned(),
                reason: err.to_string(),
            },
            false,
        )
    })?;

    Ok(next_url.to_string())
}

impl MibReader for HttpReader {
    fn fetch(&self, mib_name: &str) -> Result<FetchedMib, TrishulError> {
        validate_mib_name(mib_name)?;

        let mut searched = Vec::with_capacity(self.sources.len());
        for template in &self.sources {
            let expanded = template.replace("@mib@", mib_name);
            searched.push(expanded.clone());
            if let Some(mib) = self.fetch_with_retries(&expanded, mib_name)? {
                return Ok(mib);
            }
        }

        Err(TrishulError::MibNotFound {
            name: mib_name.to_owned(),
            searched,
        })
    }

    fn source_name(&self) -> &str {
        &self.source_label
    }
}

/// Custom `reqwest::dns::Resolve` that pins DNS resolution per hop and rejects any
/// non-global / SSRF-unsafe IP addresses.
struct SsrfSafeResolver;

impl Resolve for SsrfSafeResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let resolved: Vec<SocketAddr> = (host.as_str(), 0)
                .to_socket_addrs()
                .map_err(|err| -> Box<dyn std::error::Error + Send + Sync> { Box::new(err) })?
                .collect();

            if resolved.is_empty() {
                let err: Box<dyn std::error::Error + Send + Sync> = Box::new(std::io::Error::new(
                    ErrorKind::NotFound,
                    format!("DNS resolution returned no addresses for '{host}'"),
                ));
                return Err(err);
            }

            for addr in &resolved {
                if is_blocked_ip(addr.ip()) {
                    let err: Box<dyn std::error::Error + Send + Sync> =
                        Box::new(std::io::Error::new(
                            ErrorKind::PermissionDenied,
                            format!(
                                "SSRF protection blocked resolved IP '{}' for host '{host}'",
                                addr.ip()
                            ),
                        ));
                    return Err(err);
                }
            }

            let iter: Addrs = Box::new(resolved.into_iter());
            Ok(iter)
        })
    }
}

/// Returns `true` if `ip` belongs to any non-global, private, loopback, link-local,
/// CGNAT, multicast, unspecified, documentation, or IPv6 transition/translation range
/// blocked by SSRF policy.
#[must_use]
pub const fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_ipv4(v4),
        IpAddr::V6(v6) => is_blocked_ipv6(v6),
    }
}

const fn is_blocked_ipv4(v4: Ipv4Addr) -> bool {
    let [a, b, c, _] = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_broadcast()
        || v4.is_unspecified()
        || v4.is_documentation()
        || a == 0
        // CGNAT: 100.64.0.0/10
        || (a == 100 && (b & 0b1100_0000) == 64)
        // IETF protocol assignments: 192.0.0.0/24
        || (a == 192 && b == 0 && c == 0)
        // Benchmarking: 198.18.0.0/15
        || (a == 198 && (b & 0xfe) == 18)
        // Reserved / future use: 240.0.0.0/4
        || a >= 240
}

const fn is_blocked_ipv6(v6: Ipv6Addr) -> bool {
    let seg = v6.segments();
    v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        // ULA: fc00::/7
        || (seg[0] & 0xfe00) == 0xfc00
        // Link-local unicast: fe80::/10
        || (seg[0] & 0xffc0) == 0xfe80
        // Deprecated site-local: fec0::/10
        || (seg[0] & 0xffc0) == 0xfec0
        // Documentation: 2001:db8::/32
        || (seg[0] == 0x2001 && seg[1] == 0x0db8)
        // Discard-Only Address Block (RFC 6666): 100::/64
        || (seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0)
        // IPv4-mapped IPv6: ::ffff:0:0/96
        || (seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0xffff)
        // IPv4-translated IPv6 (RFC 2765): ::ffff:0:0:0/96
        || (seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0xffff && seg[5] == 0)
        // IPv4-compatible IPv6: ::/96
        || (seg[0] == 0 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0)
        // 6to4: 2002::/16
        || seg[0] == 0x2002
        // Teredo: 2001::/32
        || (seg[0] == 0x2001 && seg[1] == 0x0000)
        // NAT64 well-known: 64:ff9b::/96
        || (seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] == 0 && seg[3] == 0 && seg[4] == 0 && seg[5] == 0)
        // NAT64 local-use: 64:ff9b:1::/48
        || (seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] == 0x0001)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn spawn_single_response_server(status_line: &str, headers: &str, body: &str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let response = format!(
            "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\n{headers}Connection: close\r\n\r\n{body}",
            body.len()
        );
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    #[test]
    fn redirect_to_loopback_is_blocked_on_second_hop() {
        let secret_port = spawn_single_response_server("200 OK", "", "SECRET");
        let redirect_headers = format!("Location: http://127.0.0.1:{secret_port}/secret\r\n");
        let redirect_port = spawn_single_response_server("302 Found", &redirect_headers, "");

        let reader = HttpReader::new_for_test(
            vec![format!("http://127.0.0.1:{redirect_port}/@mib@")],
            Duration::from_secs(5),
            0,
            1024,
            true,
        )
        .unwrap();

        let err = reader.fetch("IF-MIB").unwrap_err();
        assert!(
            matches!(err, TrishulError::Network { ref message, .. } if message.contains("SSRF protection blocked")),
            "expected SSRF block on redirect hop, got: {err:?}"
        );
    }

    #[test]
    fn maps_404_to_mib_not_found_and_500_to_network() {
        let port_404 = spawn_single_response_server("404 Not Found", "", "not found");
        let reader_404 = HttpReader::new_for_test(
            vec![format!("http://127.0.0.1:{port_404}/@mib@")],
            Duration::from_secs(5),
            0,
            1024,
            true,
        )
        .unwrap();
        assert!(matches!(
            reader_404.fetch("MISSING-MIB"),
            Err(TrishulError::MibNotFound { .. })
        ));

        let port_500 = spawn_single_response_server("500 Internal Server Error", "", "boom");
        let reader_500 = HttpReader::new_for_test(
            vec![format!("http://127.0.0.1:{port_500}/@mib@")],
            Duration::from_secs(5),
            0,
            1024,
            true,
        )
        .unwrap();
        assert!(matches!(
            reader_500.fetch("ERR-MIB"),
            Err(TrishulError::Network {
                status: Some(500),
                ..
            })
        ));
    }

    #[test]
    fn enforces_max_size_on_http_body() {
        let body = "A".repeat(200);
        let port = spawn_single_response_server("200 OK", "", &body);
        let reader = HttpReader::new_for_test(
            vec![format!("http://127.0.0.1:{port}/@mib@")],
            Duration::from_secs(5),
            0,
            100,
            true,
        )
        .unwrap();

        assert!(matches!(
            reader.fetch("BIG-MIB"),
            Err(TrishulError::MibSizeLimit {
                limit_bytes: 100,
                ..
            })
        ));
    }

    #[test]
    fn fetches_valid_mib_and_extracts_declared_name() {
        let mib = "TEST-HTTP-MIB DEFINITIONS ::= BEGIN\nEND\n";
        let port = spawn_single_response_server("200 OK", "", mib);
        let reader = HttpReader::new_for_test(
            vec![format!("http://127.0.0.1:{port}/@mib@.mib")],
            Duration::from_secs(5),
            0,
            1024,
            true,
        )
        .unwrap();

        let fetched = reader.fetch("TEST-HTTP-MIB").unwrap();
        assert_eq!(fetched.content, mib);
        assert_eq!(fetched.declared_name.as_deref(), Some("TEST-HTTP-MIB"));
        assert!(!fetched.is_local_file);
        assert!(fetched.source_path.is_none());
    }
}
