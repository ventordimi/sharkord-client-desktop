//! What a server's page tells the app's screens. A page can send anything, so
//! only what has the right shape goes on, and nothing that would make the
//! screens load a picture around the server's proxy.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const PEOPLE: usize = 5000;
const NAME_LENGTH: usize = 200;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Person {
    user_id: i64,
    name: String,
    #[serde(default)]
    emojis: BTreeMap<String, String>,
    avatar_url: Option<String>,
    #[serde(default)]
    is_online: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    channel_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_message_at: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unread: Option<u32>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    is_connected: bool,
    is_enabled: bool,
    own_user_id: Option<i64>,
    conversations: Vec<Person>,
}

/// `prefix` is set for a server behind a proxy.
fn tidy(mut person: Person, prefix: Option<&str>) -> Person {
    let is_fine = |url: &String| {
        let starts = |start: &str| url.starts_with(start);

        starts("data:")
            || match prefix {
                Some(prefix) => starts(prefix),
                None => starts("https://") || starts("http://"),
            }
    };

    person.name = person.name.chars().take(NAME_LENGTH).collect();
    person.avatar_url = person.avatar_url.filter(is_fine);
    person.emojis.retain(|_, url| is_fine(url));
    person.last_message_at = person
        .last_message_at
        .filter(|time| time.is_number() || time.is_string());

    person
}

fn people(list: Vec<Person>, prefix: Option<&str>) -> Vec<Person> {
    list.into_iter()
        .take(PEOPLE)
        .map(|person| tidy(person, prefix))
        .collect()
}

pub fn direct_messages(value: Value, prefix: Option<&str>) -> Option<Value> {
    let mut report: Report = serde_json::from_value(value).ok()?;

    report.conversations = people(report.conversations, prefix);

    serde_json::to_value(report).ok()
}

/// The answer to a question of the app. The list of people is the one with
/// pictures, the other answers are short.
pub fn answer(value: Value, prefix: Option<&str>) -> Value {
    if value.is_boolean() || value.is_number() {
        return value;
    }

    // its login, which only `transfer.rs` asks for
    if value.as_str().is_some_and(|text| text.len() <= 8192) {
        return value;
    }

    if !value.is_array() {
        return Value::Null;
    }

    serde_json::from_value::<Vec<Person>>(value)
        .ok()
        .and_then(|list| serde_json::to_value(people(list, prefix)).ok())
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_the_shape_and_the_proxy() {
        let report = |conversations: Value| json!({ "isConnected": true, "isEnabled": true, "ownUserId": 1, "conversations": conversations });
        let person = json!({
            "userId": 2, "name": "B", "avatarUrl": "https://elsewhere/a.png",
            "emojis": { "ok": "data:x", "no": "http://elsewhere/e.png" }, "channelId": 3
        });

        let tidied = direct_messages(report(json!([person])), Some("http://media.localhost/a?url=")).unwrap();

        assert_eq!(tidied["conversations"][0]["avatarUrl"], Value::Null);
        assert_eq!(tidied["conversations"][0]["emojis"], json!({ "ok": "data:x" }));
        assert_eq!(answer(json!(true), None), json!(true));
        assert_eq!(answer(json!(12), None), json!(12));
        assert_eq!(answer(json!({ "a": 1 }), None), Value::Null);
        assert!(direct_messages(json!({}), None).is_none());
        assert!(direct_messages(report(json!([null])), None).is_none());
    }
}
