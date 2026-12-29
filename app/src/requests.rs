//! Questions to a server's page, which answers over its own connection.

use crate::pages;
use crate::views::SHELL;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::oneshot;

const TIMEOUT: Duration = Duration::from_secs(15);

type Answer = Result<Value, String>;

struct Pending {
    server_id: String,
    answer: oneshot::Sender<Answer>,
}

#[derive(Default)]
pub struct Requests {
    last_id: AtomicU64,
    pending: Mutex<HashMap<u64, Pending>>,
}

#[derive(Serialize)]
struct Question<'a> {
    id: u64,
    kind: &'a str,
    args: Value,
}

impl Requests {
    fn pending(&self) -> MutexGuard<'_, HashMap<u64, Pending>> {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn open(&self, server_id: &str) -> (u64, oneshot::Receiver<Answer>) {
        let id = self.last_id.fetch_add(1, Ordering::Relaxed) + 1;
        let (answer, receiver) = oneshot::channel();

        self.pending().insert(
            id,
            Pending {
                server_id: server_id.to_string(),
                answer,
            },
        );

        (id, receiver)
    }

    /// Only the server that was asked can answer.
    pub fn answer(&self, server_id: &str, id: u64, answer: Answer) {
        let mut pending = self.pending();

        if pending
            .get(&id)
            .is_some_and(|question| question.server_id == server_id)
        {
            if let Some(question) = pending.remove(&id) {
                let _ = question.answer.send(answer);
            }
        }
    }
}

pub async fn ask(app: &AppHandle, server_id: &str, kind: &str, args: Value) -> Answer {
    ask_as(app, server_id, "request", kind, args).await
}

/// For the scripts that listen to an event of their own.
pub async fn ask_as(app: &AppHandle, server_id: &str, event: &str, kind: &str, args: Value) -> Answer {
    wait_for(app, server_id, |id| {
        pages::send(app, server_id, event, &Question { id, kind, args })
    })
    .await
}

/// What a button of a notification asks of a plugin, see `ui/src/notices.js`.
/// Without a text it was the one that only marks as read.
pub async fn ask_plugin(app: &AppHandle, plugin: &str, text: Option<&str>, target: &Value) -> Answer {
    let kind = if text.is_some() { "send" } else { "read" };

    wait_for(app, plugin, |id| {
        let _ = app.emit_to(
            SHELL,
            "notice-action",
            serde_json::json!({ "id": id, "plugin": plugin, "kind": kind, "text": text, "target": target }),
        );
    })
    .await
}

async fn wait_for(app: &AppHandle, server_id: &str, send: impl FnOnce(u64)) -> Answer {
    let state = app.state::<crate::state::AppState>();
    let (id, answer) = state.requests.open(server_id);

    send(id);

    let result = tokio::time::timeout(TIMEOUT, answer).await;

    state.requests.pending().remove(&id);

    match result {
        Ok(Ok(answer)) => answer,
        _ => Err("the server does not answer".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_server_asked_can_answer() {
        let requests = Requests::default();
        let (id, mut answer) = requests.open("a");

        requests.answer("b", id, Ok(1.into()));
        assert!(answer.try_recv().is_err());
        requests.answer("a", id, Ok(2.into()));
        assert_eq!(answer.try_recv().unwrap(), Ok(2.into()));
    }
}
