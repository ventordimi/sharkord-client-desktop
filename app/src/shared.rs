//! Settings that are the same on every server. They are kept under the names
//! the client stores them by, see `app/inject/shared-settings.js`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A combo per action, for the hotkeys.
pub const HOTKEYS: &str = "sharkord-hotkey-bindings";

const NAMES: [&str; 6] = [
    HOTKEYS,
    "sharkord-mic-mode",
    "sharkord-devices-settings",
    "themes-plugin:theme",
    "themes-plugin:custom",
    "themes-plugin:anim",
];
const MAX_LENGTH: usize = 64 * 1024;

pub type Values = BTreeMap<String, String>;

/// The chosen theme, worked out by the settings screen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Theme {
    pub colors: String,
    pub motion: String,
    pub animates_popups: bool,
}

/// One person with accounts on several servers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub id: String,
    pub members: Vec<Member>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub server_id: String,
    pub user_id: i64,
}

const THEME: &str = "themes-plugin:theme";
const CUSTOM: &str = "themes-plugin:custom";
const ANIMATION: &str = "themes-plugin:anim";
const COLORS: [&str; 6] = ["bg", "card", "surface", "fg", "primary", "danger"];

fn is_color(value: &str) -> bool {
    value
        .strip_prefix('#')
        .is_some_and(|hex| hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
}

/// A theme of the user's own, rebuilt from what is known. Its values become CSS
/// in the app and on every server.
fn custom_themes(text: &str) -> String {
    let themes: Vec<serde_json::Value> = serde_json::from_str(text).unwrap_or_default();
    let themes: Vec<serde_json::Value> = themes
        .iter()
        .filter_map(|theme| {
            let mut tidy = serde_json::Map::new();

            for field in ["id", "name"] {
                tidy.insert(field.into(), theme.get(field)?.as_str()?.into());
            }

            for field in COLORS {
                let color = theme.get(field)?.as_str().filter(|color| is_color(color))?;

                tidy.insert(field.into(), color.into());
            }

            Some(tidy.into())
        })
        .collect();

    serde_json::Value::from(themes).to_string()
}

/// The names of the choices go to look things up in the themes' own lists,
/// where `constructor` finds what every object has.
fn animation(text: &str) -> String {
    let value: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let mut tidy = serde_json::Map::new();

    for field in ["on", "custom"] {
        if let Some(flag) = value.get(field).and_then(serde_json::Value::as_bool) {
            tidy.insert(field.into(), flag.into());
        }
    }

    for field in ["level", "preset"] {
        let name = value.get(field).and_then(serde_json::Value::as_str);
        let name = name.filter(|name| {
            *name != "constructor" && name.chars().all(|c| c.is_ascii_lowercase() || c == '-')
        });

        if let Some(name) = name {
            tidy.insert(field.into(), name.into());
        }
    }

    serde_json::Value::from(tidy).to_string()
}

/// What any source sends, checked for what the themes would choke on.
pub fn tidy(mut values: Values) -> Values {
    if let Some(value) = values.get_mut(CUSTOM) {
        *value = custom_themes(value);
    }

    if let Some(value) = values.get_mut(ANIMATION) {
        *value = animation(value);
    }

    values.retain(|name, value| {
        name != THEME
            || value
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
    });

    values
}

/// What a server's page sends, see `hotkeys::from_page`.
pub fn from_page(mut values: Values, current: &Values) -> Values {
    if let Some(value) = values.get_mut(HOTKEYS) {
        *value = crate::hotkeys::from_page(value, current.get(HOTKEYS).map(String::as_str));
    }

    values
}

pub fn leave_devices(values: &mut Values) {
    values.remove("sharkord-mic-mode");
    values.remove("sharkord-devices-settings");
}

/// Takes over what is new and returns it. `only_missing` keeps what is there.
pub fn merge(values: &mut Values, changes: Values, only_missing: bool) -> Values {
    let changed: Values = changes
        .into_iter()
        .filter(|(name, value)| NAMES.contains(&name.as_str()) && value.len() <= MAX_LENGTH)
        .filter(|(name, value)| match values.get(name) {
            Some(current) => !only_missing && current != value,
            None => true,
        })
        .collect();

    values.extend(changed.clone());

    changed
}

/// Nobody can be two people, and a link of one is none.
pub fn tidy_links(mut links: Vec<Link>) -> Vec<Link> {
    let mut seen: Vec<Member> = Vec::new();

    for link in &mut links {
        link.members.retain(|member| {
            let is_new = !seen.contains(member);

            if is_new {
                seen.push(member.clone());
            }

            is_new
        });
    }

    links.retain(|link| link.members.len() > 1);

    links
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(list: &[(&str, &str)]) -> Values {
        list.iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn takes_only_known_and_new_values() {
        let mut current = values(&[(HOTKEYS, "[]")]);
        let changes = values(&[(HOTKEYS, "[1]"), ("sharkord-auto-login-token", "secret")]);

        assert!(merge(&mut current, changes.clone(), true).is_empty());
        assert_eq!(
            merge(&mut current, changes.clone(), false),
            values(&[(HOTKEYS, "[1]")])
        );
        assert!(merge(&mut current, changes, false).is_empty());
        assert_eq!(current, values(&[(HOTKEYS, "[1]")]));
    }

    #[test]
    fn keeps_themes_to_colors() {
        let colors = r##""bg":"#000000","card":"#000000","surface":"#000000","fg":"#ffffff","primary":"#ffffff","danger":"#ff0000""##;
        let sent = values(&[
            (
                CUSTOM,
                &format!(r#"[{{"id":"a","name":"A",{colors},"sub":"red}} body {{"}}]"#),
            ),
            (ANIMATION, r#"{"on":true,"preset":"constructor","level":"soft"}"#),
            (THEME, "a}b"),
        ]);
        let tidied = tidy(sent);

        assert!(!tidied[CUSTOM].contains("body"));
        assert!(tidied[CUSTOM].contains("#ff0000"));
        assert_eq!(tidied[ANIMATION], r#"{"level":"soft","on":true}"#);
        assert!(!tidied.contains_key(THEME));
    }

    #[test]
    fn keeps_links_sensible() {
        let member = |server: &str, user_id| Member {
            server_id: server.into(),
            user_id,
        };
        let link = |id: &str, members| Link {
            id: id.into(),
            members,
        };
        let links = tidy_links(vec![
            link("1", vec![member("a", 1), member("b", 2), member("a", 1)]),
            link("2", vec![member("b", 2), member("c", 3)]),
        ]);

        assert_eq!(links, [link("1", vec![member("a", 1), member("b", 2)])]);
    }
}
