//! What a server tells everyone about itself at `/info`.

use crate::store::Server;
use serde::Deserialize;
use std::time::Duration;
use url::Url;

const TIMEOUT: Duration = Duration::from_secs(6);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoError {
    Unreachable,
    NotSharkord,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    server_id: String,
    name: String,
    logo: Option<Logo>,
}

#[derive(Deserialize)]
struct Logo {
    name: String,
    #[serde(rename = "_accessToken")]
    access_token: Option<String>,
}

fn icon_url(origin: &str, logo: &Logo) -> Option<String> {
    let mut url = Url::parse(origin).ok()?;

    url.path_segments_mut()
        .ok()?
        .clear()
        .push("public")
        .push(&logo.name);

    if let Some(token) = &logo.access_token {
        url.query_pairs_mut().append_pair("accessToken", token);
    }

    Some(url.into())
}

/// Goes through the relay when there is one, and never around it.
pub fn client(relay_port: Option<u16>, timeout: Duration) -> reqwest::Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder().timeout(timeout);

    if let Some(port) = relay_port {
        // with an h the proxy looks up the name, not this computer
        let proxy = reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}"))?;

        builder = builder.no_proxy().proxy(proxy);
    }

    builder.build()
}

const MAX_INFO: usize = 256 * 1024;

/// Reads a reply up to a size. None when it is longer or breaks off.
pub async fn body(mut response: reqwest::Response, limit: usize) -> Option<Vec<u8>> {
    let mut body = Vec::new();

    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > limit {
            return None;
        }

        body.extend_from_slice(&chunk);
    }

    Some(body)
}

pub async fn fetch(origin: &str, relay_port: Option<u16>) -> Result<Server, InfoError> {
    // a proxy adds its own way
    let timeout = if relay_port.is_some() {
        TIMEOUT * 2
    } else {
        TIMEOUT
    };
    let client = client(relay_port, timeout).map_err(|_| InfoError::Unreachable)?;
    let response = client
        .get(format!("{origin}/info"))
        .send()
        .await
        .map_err(|_| InfoError::Unreachable)?;

    // a proxy answers in place of a server that is down
    if response.status().is_server_error() {
        return Err(InfoError::Unreachable);
    }

    let info: Info = body(response, MAX_INFO)
        .await
        .and_then(|body| serde_json::from_slice(&body).ok())
        .filter(|info: &Info| info.server_id.len() <= 100 && info.name.len() <= 300)
        .ok_or(InfoError::NotSharkord)?;

    Ok(Server {
        id: info.server_id,
        name: info.name,
        url: origin.to_string(),
        icon_url: info.logo.as_ref().and_then(|logo| icon_url(origin, logo)),
        proxy: None,
        muted: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_icon_addresses() {
        let logo = |token: Option<&str>| Logo {
            name: "my logo.png".into(),
            access_token: token.map(str::to_string),
        };

        assert_eq!(
            icon_url("https://x.dev", &logo(None)).unwrap(),
            "https://x.dev/public/my%20logo.png"
        );
        assert_eq!(
            icon_url("https://x.dev", &logo(Some("a&b"))).unwrap(),
            "https://x.dev/public/my%20logo.png?accessToken=a%26b"
        );
    }
}
