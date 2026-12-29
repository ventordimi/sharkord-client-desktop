//! The server list and the settings, one JSON file.

use crate::proxy::Proxy;
use crate::shared::{Link, Theme, Values};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::{fs, io};

/// An account of a plugin stands in a link like a server. The plugin names it
/// `<something>:<account>`, which no server is called.
const PLUGIN_ACCOUNT: char = ':';

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    /// Given by the server itself, the same under every address.
    pub id: String,
    pub name: String,
    /// The origin its client is loaded from.
    pub url: String,
    pub icon_url: Option<String>,
    /// The only way to this server, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<Proxy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<Mute>,
}

/// No notifications from a server for some time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mute {
    /// Milliseconds since 1970, none until the user ends it.
    pub until: Option<u64>,
}

impl Mute {
    pub fn is_over(&self, now: u64) -> bool {
        self.until.is_some_and(|until| until <= now)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub close_to_tray: bool,
    /// Load every server at the start, not only once it is opened.
    pub connect_all: bool,
    /// Only when Windows starts the app.
    pub start_hidden: bool,
    /// None is the one of the system.
    pub language: Option<String>,
    /// Notifications of messages look like those of the system, not like the client.
    pub system_letters: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            close_to_tray: true,
            connect_all: true,
            start_hidden: true,
            language: None,
            system_letters: false,
        }
    }
}

/// What was last chosen below the sources to share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShareSettings {
    /// Lines of the picture, zero for as many as the source has.
    pub height: u32,
    pub has_sound: bool,
}

impl Default for ShareSettings {
    fn default() -> Self {
        ShareSettings {
            height: 1080,
            has_sound: true,
        }
    }
}

// the names of the first version of this client, so its list is taken over
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Saved {
    pub servers: Vec<Server>,
    pub selected_id: Option<String>,
    pub rail_hidden: bool,
    pub settings: Settings,
    pub share: ShareSettings,
    /// The same on every server, by the names the client uses.
    pub shared: Values,
    pub theme: Theme,
    pub links: Vec<Link>,
    /// The enabled ones, by id.
    pub plugins: Vec<String>,
}

impl Saved {
    pub fn server(&self, id: &str) -> Option<&Server> {
        self.servers.iter().find(|server| server.id == id)
    }

    /// False when the server is in the list already.
    pub fn add(&mut self, server: Server) -> bool {
        // the id names a folder, where the case of letters does not count
        let is_known = self
            .servers
            .iter()
            .any(|known| known.id.eq_ignore_ascii_case(&server.id));

        if is_known {
            return false;
        }

        self.servers.push(server);

        true
    }

    /// People on servers that are gone. Whoever was linked to them would stay
    /// linked to nobody, and could not be linked again.
    fn drop_lost_links(&mut self) {
        let Saved { servers, links, .. } = self;

        for link in links.iter_mut() {
            link.members.retain(|member| {
                member.server_id.contains(PLUGIN_ACCOUNT)
                    || servers.iter().any(|server| server.id == member.server_id)
            });
        }

        links.retain(|link| link.members.len() > 1);
    }

    /// Another server takes the place of an open one.
    pub fn remove(&mut self, id: &str) {
        self.servers.retain(|server| server.id != id);
        self.drop_lost_links();

        if self.selected_id.as_deref() == Some(id) {
            self.selected_id = self.servers.first().map(|server| server.id.clone());
        }
    }

    pub fn move_to(&mut self, id: &str, index: usize) {
        let Some(from) = self.servers.iter().position(|server| server.id == id) else {
            return;
        };
        let server = self.servers.remove(from);

        self.servers.insert(index.min(self.servers.len()), server);
    }
}

pub struct Store {
    path: PathBuf,
    saved: Saved,
}

impl Store {
    pub fn load(path: PathBuf) -> Self {
        let mut saved = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|error| {
                log::error!("the server list is unreadable, a copy is kept: {error}");

                let _ = fs::copy(&path, path.with_extension("broken.json"));

                Saved::default()
            }),
            Err(_) => Saved::default(),
        };

        saved.drop_lost_links();

        Store { path, saved }
    }

    pub fn saved(&self) -> &Saved {
        &self.saved
    }

    pub fn update<R>(&mut self, change: impl FnOnce(&mut Saved) -> R) -> R {
        let before = self.saved.clone();
        let result = change(&mut self.saved);

        if self.saved != before {
            if let Err(error) = self.write() {
                log::error!("could not save the server list: {error}");
            }
        }

        result
    }

    /// Replaces the file in one step, a crash never leaves half of it.
    fn write(&self) -> io::Result<()> {
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }

        let new = self.path.with_extension("new.json");

        let mut options = fs::File::options();

        options.write(true).create(true).truncate(true);
        // the passwords of the proxies are in it
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        io::Write::write_all(&mut options.open(&new)?, &serde_json::to_vec_pretty(&self.saved)?)?;
        fs::rename(&new, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(id: &str) -> Server {
        Server {
            id: id.into(),
            name: id.to_uppercase(),
            url: format!("https://{id}.dev"),
            icon_url: None,
            proxy: None,
            muted: None,
        }
    }

    fn saved(ids: &[&str]) -> Saved {
        Saved {
            servers: ids.iter().map(|id| server(id)).collect(),
            ..Default::default()
        }
    }

    fn ids(saved: &Saved) -> Vec<&str> {
        saved.servers.iter().map(|server| server.id.as_str()).collect()
    }

    #[test]
    fn a_mute_ends_on_time_or_never() {
        let mute = Mute { until: Some(100) };

        assert!(!mute.is_over(99) && mute.is_over(100));
        assert!(!Mute { until: None }.is_over(u64::MAX));
    }

    #[test]
    fn links_go_with_their_server() {
        let mut saved = saved(&["a", "b", "c"]);
        let member = |server: &str| crate::shared::Member {
            server_id: server.into(),
            user_id: 1,
        };

        saved.links = vec![Link {
            id: "x".into(),
            members: vec![member("a"), member("b"), member("c")],
        }];
        saved.remove("a");
        assert_eq!(saved.links[0].members, [member("b"), member("c")]);
        saved.links[0].members.push(member("delta:1"));
        saved.remove("b");
        assert_eq!(saved.links[0].members, [member("c"), member("delta:1")]);
        saved.remove("c");
        assert!(saved.links.is_empty());
    }

    #[test]
    fn adds_a_server_once() {
        let mut saved = saved(&["a"]);

        assert!(!saved.add(server("a")));
        assert!(saved.add(server("b")));
        assert_eq!(ids(&saved), ["a", "b"]);
    }

    #[test]
    fn removing_the_open_server_opens_another() {
        let mut saved = saved(&["a", "b"]);

        saved.selected_id = Some("b".into());
        saved.remove("b");
        assert_eq!(saved.selected_id.as_deref(), Some("a"));
        saved.remove("a");
        assert_eq!(saved.selected_id, None);
    }

    #[test]
    fn moves_servers() {
        let mut saved = saved(&["a", "b", "c"]);

        saved.move_to("a", 2);
        assert_eq!(ids(&saved), ["b", "c", "a"]);
        saved.move_to("a", 0);
        assert_eq!(ids(&saved), ["a", "b", "c"]);
        saved.move_to("b", 99);
        assert_eq!(ids(&saved), ["a", "c", "b"]);
    }

    #[test]
    fn survives_a_restart_and_reads_the_old_file() {
        let folder = std::env::temp_dir().join(format!("sharkord-store-{}", std::process::id()));
        let path = folder.join("servers.json");

        fs::create_dir_all(&folder).unwrap();
        fs::write(
            &path,
            r#"{"servers":[{"id":"a","name":"A","url":"https://a.dev","iconUrl":null}],"selectedId":"a","railHidden":true}"#,
        )
        .unwrap();

        let mut store = Store::load(path.clone());

        assert_eq!(ids(store.saved()), ["a"]);
        assert!(store.saved().rail_hidden && store.saved().settings.close_to_tray);
        store.update(|saved| saved.add(server("b")));
        assert_eq!(ids(Store::load(path.clone()).saved()), ["a", "b"]);

        fs::write(&path, "{ broken").unwrap();
        assert!(Store::load(path).saved().servers.is_empty());
        assert!(folder.join("servers.broken.json").exists());
        let _ = fs::remove_dir_all(folder);
    }
}
