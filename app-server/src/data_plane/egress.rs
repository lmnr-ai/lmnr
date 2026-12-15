//! Outbound HTTP to a user-supplied URL: a workspace's data plane, or a trace
//! import source's self-hosted endpoint.
//!
//! The URL must never let a workspace reach loopback, the VPC, or the cloud metadata
//! endpoint through us. Hostnames are vetted by [`PublicOnlyResolver`], so a socket only
//! opens to an address that passed the check (no DNS-rebinding window); IP literals skip
//! DNS, so [`check_url`] vets them on the first request and on every redirect hop.
//! The frontend twin is `frontend/lib/net/public-https.ts`; keep the ranges in sync.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, LazyLock},
};

use anyhow::{Result, anyhow, bail};
use reqwest::{
    Url,
    dns::{Addrs, Name, Resolve, Resolving},
    redirect::{Action, Attempt, Policy},
};
use url::Host;

const MAX_REDIRECTS: usize = 5;

/// The egress client, following public redirects. Only for credentials in
/// `Authorization`, which reqwest drops on a cross-host hop.
pub(crate) static HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .https_only(true)
        .dns_resolver(Arc::new(PublicOnlyResolver))
        .redirect(Policy::custom(follow_public_redirect))
        // A proxy would resolve the host itself, bypassing the resolver.
        .no_proxy()
        .build()
        .expect("Failed to build data plane HTTP client")
});

/// The egress client without redirects, for requests that carry a credential
/// in a custom header: reqwest strips only `Authorization`, `Cookie` and
/// `Proxy-Authorization` on a cross-host hop, so a redirect would forward it.
pub(crate) static NO_REDIRECT_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .https_only(true)
        .dns_resolver(Arc::new(PublicOnlyResolver))
        .redirect(Policy::none())
        .no_proxy()
        .build()
        .expect("Failed to build no-redirect HTTP client")
});

/// Rejects a URL that is not HTTPS or whose host is a non-public IP literal.
pub(crate) fn check_url(url: &Url) -> Result<()> {
    if url.scheme() != "https" {
        bail!("Data plane URL must use HTTPS");
    }
    let ip = match url.host() {
        Some(Host::Domain(_)) => return Ok(()),
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip),
        None => bail!("Data plane URL has no host"),
    };
    if !is_public_ip(ip) {
        bail!("Data plane URL must point to a public address");
    }
    Ok(())
}

fn follow_public_redirect(attempt: Attempt) -> Action {
    if attempt.previous().len() > MAX_REDIRECTS {
        return attempt.error(anyhow!("Data plane redirected too many times"));
    }
    match check_url(attempt.url()) {
        Ok(()) => attempt.follow(),
        Err(e) => attempt.error(e),
    }
}

struct PublicOnlyResolver;

impl Resolve for PublicOnlyResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await?
                .filter(|addr| is_public_ip(addr.ip()))
                .collect();
            if addrs.is_empty() {
                return Err(anyhow!("{host} does not resolve to a public address").into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_ipv4(ip),
        IpAddr::V6(ip) => is_public_ipv6(ip),
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0 // "this network"
        || ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local() // includes cloud metadata 169.254.169.254
        || (a == 100 && (b & 0xc0) == 64) // carrier-grade NAT 100.64.0.0/10
        || (a == 192 && b == 0 && c == 0) // IETF protocol assignments
        || ip.is_documentation()
        || (a == 198 && (b & 0xfe) == 18) // benchmarking 198.18.0.0/15
        || a >= 224) // multicast, reserved, broadcast
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_ipv4(v4);
    }
    let [s0, s1, ..] = ip.segments();
    // Only global unicast 2000::/3 is public. That alone excludes `::`, `::1`, NAT64
    // `64:ff9b::/96`, ULA `fc00::/7` (incl. AWS metadata `fd00:ec2::254`), link-local
    // and multicast.
    (s0 & 0xe000) == 0x2000
        && !(s0 == 0x2001 && s1 < 0x0200) // IETF protocol assignments (Teredo, benchmarking, …)
        && !(s0 == 0x2001 && s1 == 0x0db8) // documentation
        && s0 != 0x2002 // 6to4, embeds an arbitrary IPv4
        && !(s0 == 0x3fff && s1 < 0x1000) // documentation
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn non_public_ips_are_rejected() {
        for ip in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.0.0.192",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::7f00:1",
            "fd00:ec2::254",
            "fe80::1",
            "ff02::1",
            "2001::1",
            "2001:db8::1",
            "2002:7f00:1::1",
        ] {
            assert!(
                !is_public_ip(ip.parse().unwrap()),
                "{ip} must not be public"
            );
        }
    }

    #[test]
    fn public_ips_are_allowed() {
        for ip in [
            "1.1.1.1",
            "8.8.8.8",
            "52.94.236.248",
            "::ffff:8.8.8.8",
            "2606:4700:4700::1111",
            "2a00:1450:4001:80b::200e",
        ] {
            assert!(is_public_ip(ip.parse().unwrap()), "{ip} must be public");
        }
    }

    #[test]
    fn check_url_requires_https_and_public_ip_literals() {
        assert!(check_url(&url("https://dp.example.com/base")).is_ok());
        assert!(check_url(&url("https://8.8.8.8/v1/query")).is_ok());
        assert!(check_url(&url("http://dp.example.com")).is_err());
        assert!(check_url(&url("https://127.0.0.1:3000/api")).is_err());
        // WHATWG parsing normalizes alternate IPv4 spellings into `Host::Ipv4`.
        assert!(check_url(&url("https://2130706433/")).is_err());
        assert!(check_url(&url("https://0x7f.1/")).is_err());
        assert!(check_url(&url("https://[::ffff:169.254.169.254]/")).is_err());
    }

    #[tokio::test]
    async fn resolver_drops_non_public_addresses() {
        let err = PublicOnlyResolver
            .resolve("localhost".parse().unwrap())
            .await
            .err()
            .expect("localhost must not resolve");
        assert!(err.to_string().contains("public address"));
    }

    #[tokio::test]
    async fn client_refuses_hostnames_resolving_to_loopback() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let err = HTTP_CLIENT
            .post(format!("https://localhost:{port}/v1/query"))
            .send()
            .await
            .unwrap_err();
        assert!(format!("{err:?}").contains("public address"), "{err:?}");
    }
}
