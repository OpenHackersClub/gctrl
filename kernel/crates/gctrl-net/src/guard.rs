//! Outbound request limits for URLs that come from a caller.
//!
//! `/api/net/fetch`, `/api/rss/poll` and the render backends fetch URLs that
//! an HTTP caller supplies. Without limits the kernel would act as a proxy
//! into the operator's LAN, loopback services and cloud metadata endpoints.
//!
//! - Only `http` and `https` URLs are fetched.
//! - [`public_client`] resolves every host name through [`PublicOnlyResolver`],
//!   which drops private, loopback, link-local, shared-address, multicast
//!   and reserved addresses. The client connects only to the addresses the
//!   resolver returns, so a DNS answer cannot change between check and use.
//! - Every redirect target is checked again: scheme, and the host when it is
//!   an IP literal (host names go through the resolver).
//! - The client ignores proxy environment variables, which would bypass the
//!   resolver.
//! - [`read_body_capped`] stops reading a response body at a byte cap.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::Client;
use url::{Host, Url};

use crate::NetError;

/// Default cap for a fetched page or feed body.
pub const DEFAULT_BODY_CAP_BYTES: usize = 10 * 1024 * 1024;

/// Redirects followed before the request fails.
const MAX_REDIRECTS: usize = 10;

/// True for addresses on the public internet. Private (RFC 1918, ULA),
/// loopback, link-local (which holds cloud metadata at 169.254.169.254),
/// shared (100.64/10), unspecified, broadcast, multicast, documentation,
/// benchmarking and reserved ranges are not public. IPv4-mapped, NAT64 and
/// 6to4 IPv6 addresses are judged by the IPv4 address they carry.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240)
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let seg = ip.segments();
    // NAT64 (64:ff9b::/96) carries an IPv4 address in the low 32 bits.
    if seg[0] == 0x64 && seg[1] == 0xff9b && seg[2..6].iter().all(|s| *s == 0) {
        let v4 = Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        );
        return is_public_v4(v4);
    }
    // 6to4 (2002::/16) carries an IPv4 address in segments 1-2.
    if seg[0] == 0x2002 {
        let v4 = Ipv4Addr::new(
            (seg[1] >> 8) as u8,
            seg[1] as u8,
            (seg[2] >> 8) as u8,
            seg[2] as u8,
        );
        return is_public_v4(v4);
    }
    !(ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (seg[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
        || (seg[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
        || (seg[0] & 0xffc0) == 0xfec0 // site-local fec0::/10
        || (seg[0] == 0x2001 && seg[1] == 0x0db8) // documentation
        || (seg[0] == 0x2001 && seg[1] == 0) // Teredo
        || seg[..6].iter().all(|s| *s == 0)) // IPv4-compatible ::/96
}

fn blocked(reason: String) -> NetError {
    NetError::Blocked { reason }
}

/// Refuse a URL whose scheme is not `http`/`https`, that has no host, or
/// whose host is an IP literal outside the public internet. Host names are
/// checked at connection time by [`PublicOnlyResolver`].
pub fn check_url(url: &Url) -> Result<(), NetError> {
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(blocked(format!(
                "scheme {other:?} is not allowed; use http or https"
            )))
        }
    }
    match url.host() {
        None => Err(blocked("URL has no host".into())),
        Some(Host::Ipv4(ip)) if !is_public_v4(ip) => {
            Err(blocked(format!("{ip} is not a public address")))
        }
        Some(Host::Ipv6(ip)) if !is_public_v6(ip) => {
            Err(blocked(format!("{ip} is not a public address")))
        }
        Some(_) => Ok(()),
    }
}

/// [`check_url`], then resolve a host name and require every address to be
/// public. For backends that fetch through a browser rather than through
/// [`public_client`].
pub async fn check_url_resolved(url: &Url) -> Result<(), NetError> {
    check_url(url)?;
    if let Some(Host::Domain(domain)) = url.host() {
        let port = url.port_or_known_default().unwrap_or(443);
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((domain, port)).await?.collect();
        if addrs.is_empty() {
            return Err(blocked(format!("{domain} did not resolve")));
        }
        if let Some(a) = addrs.iter().find(|a| !is_public_ip(a.ip())) {
            return Err(blocked(format!(
                "{domain} resolves to {}, which is not public",
                a.ip()
            )));
        }
    }
    Ok(())
}

/// DNS resolver that returns only public addresses (see [`is_public_ip`]).
#[derive(Debug, Default, Clone)]
pub struct PublicOnlyResolver;

impl Resolve for PublicOnlyResolver {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let host = name.as_str().to_string();
            let resolved = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let public: Vec<SocketAddr> = resolved.filter(|a| is_public_ip(a.ip())).collect();
            if public.is_empty() {
                let err: Box<dyn std::error::Error + Send + Sync> =
                    format!("{host} resolves only to private, loopback or reserved addresses")
                        .into();
                return Err(err);
            }
            let addrs: Addrs = Box::new(public.into_iter());
            Ok(addrs)
        })
    }
}

/// Redirect policy: at most [`MAX_REDIRECTS`] hops, each target passing
/// [`check_url`].
fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("too many redirects");
        }
        match check_url(attempt.url()) {
            Ok(()) => attempt.follow(),
            Err(e) => attempt.error(e.to_string()),
        }
    })
}

/// A client that reaches only public addresses (see the module docs).
/// Host names are filtered by the resolver and redirects by the redirect
/// policy; the caller checks the first URL with [`check_url`], because an IP
/// literal never reaches the resolver.
pub fn public_client(user_agent: &str, timeout: Duration) -> Result<Client, NetError> {
    Ok(Client::builder()
        .user_agent(user_agent)
        .timeout(timeout)
        .no_proxy()
        .dns_resolver(Arc::new(PublicOnlyResolver))
        .redirect(redirect_policy())
        .build()?)
}

/// Shared [`public_client`] for callers that need no custom user agent.
pub fn shared_public_client() -> Result<Client, NetError> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c.clone());
    }
    let c = public_client(
        "Mozilla/5.0 (compatible; gctrl-net/0.1)",
        Duration::from_secs(30),
    )?;
    Ok(CLIENT.get_or_init(|| c).clone())
}

/// Read a response body, failing once it exceeds `cap` bytes.
pub async fn read_body_capped(
    mut resp: reqwest::Response,
    cap: usize,
) -> Result<Vec<u8>, NetError> {
    if resp.content_length().is_some_and(|n| n > cap as u64) {
        return Err(NetError::BodyTooLarge { cap });
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(reqwest::Error::without_url)? {
        if buf.len() + chunk.len() > cap {
            return Err(NetError::BodyTooLarge { cap });
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// [`read_body_capped`], decoded as UTF-8 with invalid bytes replaced.
pub async fn read_text_capped(resp: reqwest::Response, cap: usize) -> Result<String, NetError> {
    let bytes = read_body_capped(resp, cap).await?;
    Ok(String::from_utf8(bytes)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn classifies_addresses() {
        for private in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.100.100.200",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "192.0.0.1",
            "198.18.0.1",
            "::1",
            "::",
            "fd00:ec2::254",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "2002:7f00:1::",
            "2001:db8::1",
        ] {
            assert!(!is_public_ip(ip(private)), "{private} should not be public");
        }
        for public in [
            "1.1.1.1",
            "93.184.216.34",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
        ] {
            assert!(is_public_ip(ip(public)), "{public} should be public");
        }
    }

    #[test]
    fn check_url_refuses_schemes_and_private_literals() {
        for bad in [
            "file:///etc/passwd",
            "ftp://example.com/x",
            "gopher://example.com",
            "http://127.0.0.1:4318/api/schedules",
            "http://[::1]/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/",
            "http://0x7f.1/",
        ] {
            let url = Url::parse(bad).unwrap();
            assert!(check_url(&url).is_err(), "{bad} should be refused");
        }
        assert!(check_url(&Url::parse("https://example.com/a").unwrap()).is_ok());
        assert!(check_url(&Url::parse("http://1.1.1.1/").unwrap()).is_ok());
    }

    #[tokio::test]
    async fn resolver_drops_loopback_names() {
        let r = PublicOnlyResolver;
        let res = r.resolve("localhost".parse().unwrap()).await;
        assert!(
            res.is_err(),
            "localhost must not resolve through the public-only resolver"
        );
        let url = Url::parse("http://localhost:4318/health").unwrap();
        assert!(check_url_resolved(&url).await.is_err());
    }

    #[tokio::test]
    async fn public_client_refuses_loopback_listener() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let client = public_client("t", Duration::from_secs(5)).unwrap();
        let res = client.get(format!("http://localhost:{port}/")).send().await;
        assert!(
            res.is_err(),
            "localhost must be unreachable through the public client"
        );
    }
}
