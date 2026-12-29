//! From what the user typed to the origin of a server.

use std::net::IpAddr;
use url::{Host, Url};

/// Reachable without the internet, where servers rarely have a certificate.
fn is_local(url: &Url) -> bool {
    let ip: IpAddr = match url.host() {
        Some(Host::Domain(name)) => return name == "localhost" || name.ends_with(".local"),
        Some(Host::Ipv4(ip)) => return ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Some(Host::Ipv6(ip)) => ip.into(),
        None => return false,
    };

    ip.is_loopback()
}

pub fn parse(input: &str) -> Option<String> {
    let input = input.trim();
    let url = if input.contains("://") {
        Url::parse(input).ok()?
    } else {
        let secure = Url::parse(&format!("https://{input}")).ok()?;

        if is_local(&secure) {
            Url::parse(&format!("http://{input}")).ok()?
        } else {
            secure
        }
    };

    let is_web = matches!(url.scheme(), "http" | "https") && url.host().is_some();

    is_web.then(|| url.origin().ascii_serialization())
}

/// The server in a `sharkord://add-server?url=…` link.
pub fn from_link(link: &Url) -> Option<String> {
    if link.scheme() != "sharkord" || link.host_str() != Some("add-server") {
        return None;
    }

    let (_, address) = link.query_pairs().find(|(name, _)| name == "url")?;

    parse(&address)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_addresses() {
        let cases = [
            ("chat.example.com", "https://chat.example.com"),
            ("  chat.example.com/some/path?x=1 ", "https://chat.example.com"),
            ("http://chat.example.com:8080", "http://chat.example.com:8080"),
            ("localhost:4991", "http://localhost:4991"),
            ("192.168.1.5:4991", "http://192.168.1.5:4991"),
            ("[::1]:4991", "http://[::1]:4991"),
            ("8.8.8.8", "https://8.8.8.8"),
        ];

        for (input, expected) in cases {
            assert_eq!(parse(input).as_deref(), Some(expected), "{input}");
        }
    }

    #[test]
    fn refuses_everything_else() {
        for input in [
            "",
            "   ",
            "ftp://x.dev",
            "javascript:alert(1)",
            "file:///etc/passwd",
        ] {
            assert_eq!(parse(input), None, "{input}");
        }
    }

    #[test]
    fn reads_links() {
        let link = |text: &str| from_link(&Url::parse(text).unwrap());

        assert_eq!(
            link("sharkord://add-server?url=https%3A%2F%2Fchat.example.com").as_deref(),
            Some("https://chat.example.com")
        );
        assert_eq!(link("sharkord://other?url=https%3A%2F%2Fx.dev"), None);
        assert_eq!(link("sharkord://add-server"), None);
    }
}
