//! Outbound HTTP with an SSRF guard, shared by ingest (crawling doc sources) and
//! the query side (the live `fetch` op). The blocklist is enforced at DNS resolution
//! via a custom resolver on the client, so the address reqwest connects to is the one
//! that was checked — there is no separate validate-time lookup to rebind against. A
//! redirect policy re-checks every hop on top.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

const HTTP_TIMEOUT: Duration = Duration::from_secs(30);

/// Ceiling on any single HTTP body we buffer. reqwest only enforces timeouts, not a
/// size limit — so without this an accidental or hostile multi-GB response would be
/// read fully into memory.
const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;

/// Cap redirect hops, re-validating each one so a public URL can't bounce us to an
/// internal address.
const MAX_REDIRECTS: usize = 10;

static HTTP_CLIENT: LazyLock<reqwest::blocking::Client> = LazyLock::new(|| {
    reqwest::blocking::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .connect_timeout(Duration::from_secs(10))
        .dns_resolver(Arc::new(GuardedResolver))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                return attempt.error("too many redirects");
            }
            match url_is_safe(attempt.url()) {
                Ok(()) => attempt.follow(),
                Err(e) => attempt.error(e),
            }
        }))
        .build()
        .expect("failed to build HTTP client")
});

pub fn http_client() -> &'static reqwest::blocking::Client {
    &HTTP_CLIENT
}

/// True for any address an outbound doc fetch must never reach: loopback, private
/// (RFC1918 / ULA), link-local, and unspecified ranges — the SSRF blocklist.
fn ip_is_blocked(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || oct[0] == 0
                || (oct[0] == 100 && (oct[1] & 0xc0) == 64) // 100.64.0.0/10 CGNAT (cloud pod nets)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return ip_is_blocked(IpAddr::V4(mapped));
            }
            let seg0 = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || (seg0 & 0xfe00) == 0xfc00 // fc00::/7 unique-local
                || (seg0 & 0xffc0) == 0xfe80 // fe80::/10 link-local
        }
    }
}

/// Resolve a host to its allowed addresses, dropping every blocked one.
fn resolve_allowed(host: &str) -> std::io::Result<Vec<SocketAddr>> {
    Ok((host, 0u16)
        .to_socket_addrs()?
        .filter(|addr| !ip_is_blocked(addr.ip()))
        .collect())
}

/// DNS resolver installed on [`HTTP_CLIENT`] so the address reqwest *connects* to is
/// the one the blocklist checked — there is no second, unchecked lookup at connect
/// time for a rebinding attack to exploit. Returns only allowed addresses; a host that
/// resolves entirely to blocked space yields none, so the connection fails.
struct GuardedResolver;

impl reqwest::dns::Resolve for GuardedResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        Box::pin(async move {
            let host = name.as_str().to_owned();
            match resolve_allowed(&host) {
                Ok(addrs) if !addrs.is_empty() => {
                    Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
                }
                Ok(_) => Err(format!("no allowed (non-internal) address for {host}").into()),
                Err(e) => Err(Box::new(e) as Box<dyn std::error::Error + Send + Sync>),
            }
        })
    }
}

/// Reject a non-http(s) scheme or a host that resolves to any blocked address.
/// Runs on the initial URL and on every redirect hop, so neither can target an
/// internal service.
fn url_is_safe(url: &reqwest::Url) -> Result<(), String> {
    match url.scheme() {
        "http" | "https" => {}
        other => return Err(format!("disallowed URL scheme '{other}': {url}")),
    }
    let host = url.host_str().ok_or_else(|| format!("URL has no host: {url}"))?;
    let port = url.port_or_known_default().unwrap_or(443);
    let mut resolved = false;
    for addr in (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("cannot resolve {host}: {e}"))?
    {
        resolved = true;
        if ip_is_blocked(addr.ip()) {
            return Err(format!("blocked non-public address for {host}: {}", addr.ip()));
        }
    }
    if !resolved {
        return Err(format!("no address for {host}"));
    }
    Ok(())
}

/// Validate a URL string before an outbound request (the entry-point guard that
/// pairs with the redirect-policy re-check on each hop).
pub fn validate_outbound_url(raw: &str) -> Result<(), String> {
    let url = reqwest::Url::parse(raw).map_err(|e| format!("invalid URL {raw}: {e}"))?;
    url_is_safe(&url)
}

/// Read a response body to a String, refusing anything past `MAX_RESPONSE_BYTES` so a
/// runaway response can't OOM the process. Reads one byte past the limit to detect
/// overflow. Lossy UTF-8 — doc sources are UTF-8 and a stray byte shouldn't abort the read.
pub fn read_capped(resp: reqwest::blocking::Response) -> Result<String, String> {
    use std::io::Read;
    let mut buf = Vec::new();
    resp.take(MAX_RESPONSE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Body read error: {e}"))?;
    if buf.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(format!(
            "response exceeds {MAX_RESPONSE_BYTES}-byte cap — refusing to buffer"
        ));
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// Cheap structural sniff for an HTML payload served without a usable content-type.
fn looks_like_html(body: &str) -> bool {
    let head = body.trim_start();
    let head = head.get(..head.len().min(256)).unwrap_or(head).to_ascii_lowercase();
    head.contains("<!doctype html") || head.contains("<html")
}

/// Fetch a single page and return it as readable text: HTML is run through
/// [`crate::html::html_to_text`] (the same cleaner ingest uses), other content
/// types are returned as-is. The SSRF guard runs on the URL and every redirect hop.
pub fn fetch_clean(url: &str) -> Result<String, String> {
    validate_outbound_url(url)?;
    let resp = http_client()
        .get(url)
        .send()
        .map_err(|e| format!("HTTP error: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("HTTP {status}: {url}"));
    }
    let is_html = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.contains("html"))
        .unwrap_or(false);
    let body = read_capped(resp)?;
    if is_html || looks_like_html(&body) {
        Ok(crate::html::html_to_text(&body))
    } else {
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_loopback_and_private_v4() {
        assert!(ip_is_blocked("127.0.0.1".parse().unwrap()));
        assert!(ip_is_blocked("10.0.0.1".parse().unwrap()));
        assert!(ip_is_blocked("192.168.1.1".parse().unwrap()));
        assert!(ip_is_blocked("169.254.169.254".parse().unwrap())); // cloud metadata
        assert!(ip_is_blocked("100.64.0.1".parse().unwrap())); // CGNAT lower edge
        assert!(ip_is_blocked("100.127.255.255".parse().unwrap())); // CGNAT upper edge
        assert!(!ip_is_blocked("100.63.255.255".parse().unwrap())); // just below CGNAT — public
        assert!(!ip_is_blocked("100.128.0.0".parse().unwrap())); // just above CGNAT — public
        assert!(!ip_is_blocked("8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn blocks_v6_loopback_and_ula() {
        assert!(ip_is_blocked("::1".parse().unwrap()));
        assert!(ip_is_blocked("fc00::1".parse().unwrap()));
        assert!(ip_is_blocked("fe80::1".parse().unwrap()));
    }

    #[test]
    fn resolver_drops_blocked_host() {
        // localhost resolves only to loopback, which is blocked → no allowed address,
        // so GuardedResolver yields nothing and the connection can never be made.
        assert!(resolve_allowed("localhost").unwrap().is_empty());
    }

    #[test]
    fn rejects_non_http_scheme() {
        assert!(validate_outbound_url("file:///etc/passwd").is_err());
        assert!(validate_outbound_url("ftp://example.com").is_err());
    }

    #[test]
    fn sniffs_html_without_content_type() {
        assert!(looks_like_html("<!DOCTYPE html><html><body>x"));
        assert!(looks_like_html("\n  <HTML>"));
        assert!(!looks_like_html("# Markdown heading\n\ntext"));
    }
}
