//! Decides which hotkeys a key press belongs to.

use super::keys;
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl Modifiers {
    /// More may be held: push to talk has to work while running in a game.
    fn cover(&self, needed: &Modifiers) -> bool {
        (self.ctrl || !needed.ctrl)
            && (self.alt || !needed.alt)
            && (self.shift || !needed.shift)
            && (self.meta || !needed.meta)
    }

    fn count(&self) -> usize {
        [self.ctrl, self.alt, self.shift, self.meta]
            .iter()
            .filter(|held| **held)
            .count()
    }

    /// Of a modifier key on its own, which counts as held while it goes down.
    fn with_key(mut self, name: &str) -> Self {
        match name {
            "ControlLeft" | "ControlRight" => self.ctrl = true,
            "AltLeft" | "AltRight" => self.alt = true,
            "ShiftLeft" | "ShiftRight" => self.shift = true,
            "MetaLeft" | "MetaRight" => self.meta = true,
            _ => {}
        }

        self
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Key {
    pub position: u32,
    pub modifiers: Modifiers,
    pub is_down: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    action_id: String,
    modifiers: Modifiers,
    key: String,
}

impl Binding {
    /// The client writes `ctrl+alt+shift+meta+KeyM`.
    fn parse(action_id: &str, combo: &str) -> Option<Binding> {
        let mut parts = combo.split('+');
        let key = parts.next_back().filter(|key| keys::is_known(key))?;
        let mut modifiers = Modifiers::default();

        for part in parts {
            match part {
                "ctrl" => modifiers.ctrl = true,
                "alt" => modifiers.alt = true,
                "shift" => modifiers.shift = true,
                "meta" => modifiers.meta = true,
                _ => return None,
            }
        }

        Some(Binding {
            action_id: action_id.to_string(),
            modifiers,
            key: key.to_string(),
        })
    }
}

const PAGE_BINDINGS: usize = 32;
const ACTION_LENGTH: usize = 64;

/// The keys are heard whatever program is in front, so a server's page must
/// not learn what is typed there: what it binds needs Ctrl, Alt or Meta, or a
/// key that writes nothing. Other bindings stay only as the user made them in
/// the app's own settings, which `current` holds.
pub fn from_page(text: &str, current: Option<&str>) -> String {
    #[derive(Deserialize, serde::Serialize, PartialEq)]
    #[serde(rename_all = "camelCase")]
    struct Entry {
        action_id: String,
        combo: String,
    }

    let read = |text: &str| serde_json::from_str::<Vec<Entry>>(text).unwrap_or_default();
    let kept = current.map(read).unwrap_or_default();
    let is_name = |id: &str| {
        !id.is_empty()
            && id.len() <= ACTION_LENGTH
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ":_-.".contains(c))
    };
    let mut entries: Vec<Entry> = Vec::new();

    for entry in read(text) {
        let Some(binding) = Binding::parse(&entry.action_id, &entry.combo) else {
            continue;
        };
        let modifiers = binding.modifiers;
        let is_safe = modifiers.ctrl || modifiers.alt || modifiers.meta || keys::writes_nothing(&binding.key);
        let is_new = entries.iter().all(|other| other.action_id != entry.action_id);

        if is_name(&entry.action_id) && is_new && (is_safe || kept.contains(&entry)) {
            entries.push(entry);
        }

        if entries.len() == PAGE_BINDINGS {
            break;
        }
    }

    serde_json::to_string(&entries).unwrap_or_else(|_| "[]".into())
}

pub fn is_supported(combo: &str) -> bool {
    Binding::parse("", combo).is_some()
}

/// The client's list, `[{"actionId":"…","combo":"…"}]`. What can not be read is left out.
pub fn parse_bindings(text: &str) -> Vec<Binding> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Entry {
        action_id: String,
        combo: String,
    }

    serde_json::from_str::<Vec<Entry>>(text)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| Binding::parse(&entry.action_id, &entry.combo))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub server_id: String,
    pub action_id: String,
}

#[derive(Default)]
pub struct Matcher {
    bindings: Vec<Binding>,
    /// What went down and has to come up again, by key.
    held: HashMap<&'static str, Vec<Hit>>,
}

impl Matcher {
    pub fn set(&mut self, bindings: Vec<Binding>) {
        self.bindings = bindings;
    }

    /// The release goes to whoever got the press, even when another server
    /// is open by then. Otherwise a microphone could stay on.
    pub fn press(&mut self, key: &Key, server_id: Option<&str>) -> Vec<Hit> {
        let Some(name) = keys::name(key.position) else {
            return Vec::new();
        };

        if !key.is_down {
            return self.held.remove(name).unwrap_or_default();
        }

        // a key held down repeats
        if self.held.contains_key(name) {
            return Vec::new();
        }

        let Some(server_id) = server_id else {
            return Vec::new();
        };
        let held = key.modifiers.with_key(name);
        let matching: Vec<&Binding> = self
            .bindings
            .iter()
            .filter(|binding| binding.key == name && held.cover(&binding.modifiers))
            .collect();
        // ctrl+M is not M as well
        let closest = matching.iter().map(|binding| binding.modifiers.count()).max();
        let hits: Vec<Hit> = matching
            .iter()
            .filter(|binding| Some(binding.modifiers.count()) == closest)
            .map(|binding| Hit {
                server_id: server_id.to_string(),
                action_id: binding.action_id.clone(),
            })
            .collect();

        if !hits.is_empty() {
            self.held.insert(name, hits.clone());
        }

        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_M: u32 = 0x32;

    #[test]
    fn a_page_can_not_listen_to_typing() {
        let entry = |id: &str, combo: &str| format!(r#"{{"actionId":"{id}","combo":"{combo}"}}"#);
        let list = |entries: &[String]| format!("[{}]", entries.join(","));
        let sent = list(&[
            entry("a", "KeyA"),
            entry("b", "shift+KeyB"),
            entry("c", "ctrl+KeyC"),
            entry("d", "F13"),
            entry("e", "KeyV"),
            entry("c", "alt+KeyC"),
            entry("x\\n", "ctrl+KeyX"),
        ]);
        let current = list(&[entry("e", "KeyV")]);

        assert_eq!(
            from_page(&sent, Some(&current)),
            list(&[entry("c", "ctrl+KeyC"), entry("d", "F13"), entry("e", "KeyV")])
        );
        assert_eq!(from_page(&list(&[entry("e", "KeyV")]), None), "[]");
    }
    const CONTROL: u32 = 0x1d;
    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        alt: false,
        shift: false,
        meta: false,
    };

    fn key(position: u32, modifiers: Modifiers, is_down: bool) -> Key {
        Key {
            position,
            modifiers,
            is_down,
        }
    }

    fn matcher(bindings: &[(&str, &str)]) -> Matcher {
        let mut matcher = Matcher::default();
        let bindings = bindings
            .iter()
            .map(|(action, combo)| Binding::parse(action, combo).unwrap())
            .collect();

        matcher.set(bindings);

        matcher
    }

    fn actions(hits: Vec<Hit>) -> Vec<String> {
        hits.into_iter().map(|hit| hit.action_id).collect()
    }

    #[test]
    fn parses_combos() {
        assert!(Binding::parse("x", "ctrl+shift+KeyM").is_some());
        assert!(Binding::parse("x", "F9").is_some());

        for combo in ["", "ctrl+", "ctrl+shift", "KeyA+KeyB", "MouseX"] {
            assert_eq!(Binding::parse("x", combo), None, "{combo}");
        }
    }

    #[test]
    fn presses_once_and_releases_once() {
        let mut matcher = matcher(&[("talk", "KeyM")]);
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };

        assert_eq!(
            actions(matcher.press(&key(KEY_M, shift, true), Some("a"))),
            ["talk"]
        );
        assert!(matcher.press(&key(KEY_M, shift, true), Some("a")).is_empty());
        // another server is open and the hotkey is gone by now
        matcher.set(Vec::new());
        assert_eq!(
            actions(matcher.press(&key(KEY_M, shift, false), Some("b"))),
            ["talk"]
        );
        assert!(matcher.press(&key(KEY_M, shift, false), Some("a")).is_empty());
    }

    #[test]
    fn the_closest_combo_wins() {
        let mut matcher = matcher(&[("mute", "KeyM"), ("deafen", "ctrl+KeyM")]);

        assert_eq!(
            actions(matcher.press(&key(KEY_M, CTRL, true), Some("a"))),
            ["deafen"]
        );
        matcher.press(&key(KEY_M, CTRL, false), None);
        assert_eq!(
            actions(matcher.press(&key(KEY_M, Modifiers::default(), true), Some("a"))),
            ["mute"]
        );
    }

    #[test]
    fn a_modifier_works_on_its_own() {
        for combo in ["ControlLeft", "ctrl+ControlLeft"] {
            let mut matcher = matcher(&[("talk", combo)]);

            assert_eq!(
                actions(matcher.press(&key(CONTROL, Modifiers::default(), true), Some("a"))),
                ["talk"]
            );
        }
    }

    #[test]
    fn the_same_hotkey_works_on_every_server_but_never_on_two() {
        let mut matcher = matcher(&[("talk", "KeyM")]);

        for server in ["a", "b"] {
            let hits = matcher.press(&key(KEY_M, CTRL, true), Some(server));

            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].server_id, server);
            matcher.press(&key(KEY_M, CTRL, false), None);
        }

        assert!(matcher.press(&key(KEY_M, CTRL, true), None).is_empty());
    }

    #[test]
    fn reads_what_the_client_stored() {
        let text =
            r#"[{"actionId":"core:toggle-mic","combo":"ctrl+KeyM"},{"actionId":"x","combo":"Mouse4"}]"#;

        assert_eq!(
            parse_bindings(text),
            [Binding::parse("core:toggle-mic", "ctrl+KeyM").unwrap()]
        );
        assert!(parse_bindings("{}").is_empty());
    }
}
