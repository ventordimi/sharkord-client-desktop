//! Global hotkeys, with press and release for push to talk. The keys are only
//! watched: whatever program is in front still gets them.

mod keys;
mod matcher;
#[cfg(windows)]
mod raw_input;
#[cfg(target_os = "linux")]
mod x11;

pub use matcher::{from_page, is_supported};

use crate::pages;
use crate::state::AppState;
use crate::views::SHELL;
use matcher::{Key, Matcher};
use serde::Serialize;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Default)]
pub struct Hotkeys {
    matcher: Arc<Mutex<Matcher>>,
}

impl Hotkeys {
    fn matcher(&self) -> MutexGuard<'_, Matcher> {
        self.matcher
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `bindings` as the client stores them. They hold for every server.
    pub fn set(&self, bindings: &str) {
        let bindings = matcher::parse_bindings(bindings);

        log::info!("{} hotkeys are set", bindings.len());
        self.matcher().set(bindings);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    action_id: String,
    phase: &'static str,
}

/// Pages are asked on a thread of their own, no key waits for them.
pub fn start(app: AppHandle) -> Hotkeys {
    let hotkeys = Hotkeys::default();
    let (sender, receiver) = mpsc::channel::<Key>();
    let worker = hotkeys.clone();

    std::thread::spawn(move || {
        for key in receiver {
            let Some(state) = app.try_state::<AppState>() else {
                continue;
            };
            let target = if key.is_down { state.hotkey_server() } else { None };
            let fired = worker.matcher().press(&key, target.as_deref());

            for hit in fired {
                if key.is_down {
                    log::info!("the hotkey of {:?}", hit.action_id);
                }

                let event = Event {
                    action_id: hit.action_id,
                    phase: if key.is_down { "down" } else { "up" },
                };

                if hit.server_id == SHELL {
                    let _ = app.emit_to(SHELL, "hotkey", &event);
                } else {
                    pages::send(&app, &hit.server_id, "hotkey", &event);
                }
            }
        }
    });

    #[cfg(windows)]
    raw_input::start(sender);
    #[cfg(target_os = "linux")]
    x11::start(sender);

    hotkeys
}
