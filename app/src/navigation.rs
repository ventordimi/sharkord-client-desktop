//! Where a server's page may go: anywhere on its own origin. Other addresses
//! open in the browser, except while signing in through an identity provider,
//! which has to come back to the page.

use std::time::{Duration, Instant};
use url::Url;

const SIGN_IN_PATH: &str = "/oidc/login";
const SIGN_IN_TIME: Duration = Duration::from_secs(10 * 60);

pub struct Navigation {
    origin: String,
    signing_in_since: Option<Instant>,
    is_away: bool,
}

impl Navigation {
    pub fn new(origin: &str) -> Self {
        Navigation {
            origin: origin.to_string(),
            signing_in_since: None,
            is_away: false,
        }
    }

    /// Whether the page is one of the server.
    pub fn is_home(&self) -> bool {
        !self.is_away
    }

    pub fn is_allowed(&mut self, url: &Url, now: Instant) -> bool {
        if url.origin().ascii_serialization() == self.origin {
            self.signing_in_since = (url.path() == SIGN_IN_PATH).then_some(now);
            self.is_away = false;

            return true;
        }

        let is_signing_in = self
            .signing_in_since
            .is_some_and(|since| now.duration_since(since) < SIGN_IN_TIME);

        // the app's own screens and files are no place for a server's page
        let is_of_the_app = url.host_str().is_some_and(|host| host.ends_with(".localhost"));
        let is_sign_in_site = is_signing_in && matches!(url.scheme(), "http" | "https") && !is_of_the_app;

        self.is_away |= is_sign_in_site;

        // about:blank and the like are frames the client makes itself
        url.scheme() == "about" || url.scheme() == "blob" || is_sign_in_site
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_the_server_only_to_sign_in() {
        let mut navigation = Navigation::new("https://chat.example.com");
        let start = Instant::now();
        let mut go = |url: &str, now| navigation.is_allowed(&url.parse().unwrap(), now);

        assert!(go("https://chat.example.com/x", start));
        assert!(!go("https://id.example.org/authorize", start));

        assert!(go("https://chat.example.com/oidc/login", start));
        assert!(go("https://id.example.org/authorize", start));
        assert!(!go("https://id.example.org/authorize", start + SIGN_IN_TIME));

        assert!(go("https://chat.example.com/oidc/callback?code=1", start));
        assert!(!go("https://id.example.org/authorize", start));
    }
}
