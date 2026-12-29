//! Answers the page's requests for frames and sound:
//! `/<key>/video?after=<number>` and `/<key>/audio`.
//!
//! The key is random and only told to the page that started the share, so
//! no other server's page and no frame inside a page can watch along.

use crate::mailbox::Pull;
use crate::share::Share;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

const KEY_BYTES: usize = 16;

pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Reply {
    fn empty(status: u16) -> Self {
        Reply {
            status,
            body: Vec::new(),
        }
    }
}

struct Entry {
    owner: String,
    share: Arc<Share>,
    /// Whether a request for video, and one for audio, is waiting.
    waiting: Arc<[AtomicBool; 2]>,
}

#[derive(Default)]
pub struct Shares {
    entries: Mutex<HashMap<String, Entry>>,
}

impl Shares {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Returns the key. An owner has one share, a new one replaces it.
    pub fn add(&self, owner: &str, share: Share) -> Result<String, String> {
        let mut bytes = [0u8; KEY_BYTES];

        getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;

        let key: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut entries = self.lock();

        entries.retain(|_, entry| entry.owner != owner && !entry.share.is_ended());
        entries.insert(
            key.clone(),
            Entry {
                owner: owner.to_string(),
                share: Arc::new(share),
                waiting: Arc::default(),
            },
        );

        Ok(key)
    }

    pub fn end_all_of(&self, owner: &str) {
        self.lock().retain(|_, entry| entry.owner != owner);
    }

    /// Only the owner may end its share.
    pub fn end(&self, owner: &str, key: &str) {
        self.lock()
            .retain(|entry_key, entry| entry_key != key || entry.owner != owner);
    }

    /// Blocks until there is something to answer, for up to a second.
    pub fn answer(&self, path: &str, query: &str) -> Reply {
        let mut parts = path.trim_start_matches('/').split('/');
        let (Some(key), Some(kind), None) = (parts.next(), parts.next(), parts.next()) else {
            return Reply::empty(404);
        };

        let found = self
            .lock()
            .get(key)
            .map(|entry| (entry.share.clone(), entry.waiting.clone()));
        let Some((share, waiting)) = found else {
            return Reply::empty(410);
        };
        // a page has one request of each kind open, more would only hold threads
        let Some(waiting) = waiting.get(usize::from(kind == "audio")) else {
            return Reply::empty(404);
        };

        if matches!(kind, "video" | "audio") && waiting.swap(true, Ordering::Acquire) {
            return Reply::empty(204);
        }

        let pull = match kind {
            "video" => {
                let after = query
                    .strip_prefix("after=")
                    .and_then(|number| number.parse().ok())
                    .unwrap_or(0);

                share.next_frame(after)
            }
            "audio" => share.next_audio(),
            _ => return Reply::empty(404),
        };

        waiting.store(false, Ordering::Release);

        match pull {
            Pull::Data(data) => Reply {
                status: 200,
                body: Arc::try_unwrap(data).unwrap_or_else(|shared| shared.to_vec()),
            },
            Pull::Nothing => Reply::empty(204),
            Pull::Ended => Reply::empty(410),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keys_and_paths_get_nothing() {
        let shares = Shares::default();

        assert_eq!(shares.answer("/nope/video", "after=0").status, 410);
        assert_eq!(shares.answer("/", "").status, 404);
        assert_eq!(shares.answer("/a/video/more", "").status, 404);
    }
}
