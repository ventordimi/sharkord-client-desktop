//! Notifications the app draws itself, in the colours of the client and the way Telegram
//! Desktop does: a card for each message in the corner of the screen, and an answer once the
//! mouse is on it. All cards are one small window, see `ui/src/letters.jsx`.
//!
//! They wait until the user is back at the computer, and only go after that.

use crate::floating;
use crate::letters::{Act, OnAct};
use crate::state::AppState;
use crate::window::MAIN;
use base64::prelude::{Engine, BASE64_STANDARD};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition};

pub const LETTERS: &str = "letters";

const SEEN: usize = 3;
const MOST: usize = 30;
const STEP: Duration = Duration::from_millis(400);
/// Once the user is there.
const STAYS: Duration = Duration::from_secs(6);
/// After the mouse left.
const STAYS_ON: Duration = Duration::from_secs(3);
/// To the edge of the screen. The shadow on Windows is part of the window.
const EDGE: f64 = if cfg!(windows) { 0.0 } else { 12.0 };

pub struct Message {
    pub from: String,
    pub chat: String,
    pub title: String,
    pub source: String,
    pub text: String,
    pub picture: Option<PathBuf>,
    pub can_answer: bool,
    pub on_act: OnAct,
}

struct Card {
    id: u64,
    message: Message,
    picture: Option<String>,
    /// Where the mouse was when the card came up.
    mouse: Option<PhysicalPosition<f64>>,
    is_up: bool,
    goes_at: Option<Instant>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Seen<'a> {
    id: u64,
    title: &'a str,
    source: &'a str,
    text: &'a str,
    picture: Option<&'a str>,
    can_answer: bool,
}

#[derive(Default)]
struct Popups {
    /// The oldest first, that one is in the corner.
    cards: Vec<Card>,
    last: u64,
    is_watched: bool,
    /// The mouse is on them, or an answer is being typed.
    is_held: bool,
    is_typing: bool,
}

static POPUPS: LazyLock<Mutex<Popups>> = LazyLock::new(Default::default);

fn popups() -> MutexGuard<'static, Popups> {
    POPUPS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Popups {
    fn seen(&self) -> serde_json::Value {
        let cards: Vec<Seen> = self
            .cards
            .iter()
            .take(SEEN)
            .map(|card| Seen {
                id: card.id,
                title: &card.message.title,
                source: &card.message.source,
                text: &card.message.text,
                picture: card.picture.as_deref(),
                can_answer: card.message.can_answer,
            })
            .collect();

        serde_json::json!({ "cards": cards, "count": self.cards.len() })
    }

    /// Lets go of those whose time is over. Tells whether any did.
    fn step(&mut self, mouse: Option<PhysicalPosition<f64>>, is_here: bool, now: Instant) -> bool {
        let is_held = self.is_held || self.is_typing;

        for card in self.cards.iter_mut().take(SEEN) {
            if !card.is_up {
                card.is_up = true;
                card.mouse = mouse;
            }

            if card.goes_at.is_none() && (is_here || card.mouse != mouse) {
                card.goes_at = Some(now + STAYS);
            }

            if is_held {
                card.goes_at = card.goes_at.map(|at| at.max(now + STAYS_ON));
            }
        }

        let before = self.cards.len();

        self.cards.retain(|card| card.goes_at.is_none_or(|at| at > now));

        before != self.cards.len()
    }
}

/// A game or a presentation fills the screen. Windows keeps its own notifications back then.
pub fn is_busy() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{
            SHQueryUserNotificationState, QUNS_ACCEPTS_NOTIFICATIONS, QUNS_NOT_PRESENT,
        };

        return unsafe { SHQueryUserNotificationState() }
            .is_ok_and(|state| state != QUNS_ACCEPTS_NOTIFICATIONS && state != QUNS_NOT_PRESENT);
    }

    #[cfg(not(windows))]
    false
}

pub fn current() -> serde_json::Value {
    popups().seen()
}

/// Not from the main thread, the window may have to be made.
pub fn show(app: &AppHandle, message: Message) {
    let picture = message
        .picture
        .as_ref()
        .and_then(|path| std::fs::read(path).ok())
        .map(|bytes| format!("data:image/png;base64,{}", BASE64_STANDARD.encode(bytes)));
    let has_watcher = {
        let mut popups = popups();

        popups.last += 1;

        let id = popups.last;

        popups.cards.push(Card {
            id,
            message,
            picture,
            mouse: None,
            is_up: false,
            goes_at: None,
        });

        if popups.cards.len() > MOST {
            // those on screen may be in use
            popups.cards.remove(SEEN);
        }

        std::mem::replace(&mut popups.is_watched, true)
    };

    if let Err(error) = floating::free_window(app, LETTERS) {
        log::error!("could not make the window of the notifications: {error}");
    }

    tell(app);

    if !has_watcher {
        watch(app.clone());
    }
}

fn watch(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(STEP).await;

            let mouse = app.cursor_position().ok();
            let is_here = app
                .get_window(MAIN)
                .is_some_and(|window| window.is_focused().unwrap_or(false));
            let (has_changed, is_over) = {
                let mut popups = popups();
                let has_changed = popups.step(mouse, is_here, Instant::now());
                let is_over = popups.cards.is_empty();

                popups.is_watched = !is_over;

                (has_changed, is_over)
            };

            if has_changed {
                tell(&app);
            }

            if is_over {
                break;
            }
        }
    });
}

/// The window shows them and says how large it has to be, or goes away.
fn tell(app: &AppHandle) {
    let (seen, is_empty) = {
        let popups = popups();

        (popups.seen(), popups.cards.is_empty())
    };

    if is_empty {
        hold(false);
        set_typing(app, false);

        if let Some(window) = app.get_webview_window(LETTERS) {
            let _ = window.hide();
        }
    }

    let _ = app.emit_to(LETTERS, "letters", seen);
}

/// In the corner of the screen the app is on.
pub fn place(app: &AppHandle, width: f64, height: f64) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window(LETTERS) else {
        return Ok(());
    };

    if popups().cards.is_empty() {
        return Ok(());
    }

    let monitor = match app.get_window(MAIN).map(|main| main.current_monitor()) {
        Some(Ok(Some(monitor))) => Some(monitor),
        _ => app.primary_monitor()?,
    };
    let Some(monitor) = monitor else {
        return Ok(());
    };
    let (scale, area) = (monitor.scale_factor(), monitor.work_area());
    let size = LogicalSize::new(width, height).to_physical::<f64>(scale);
    let right = f64::from(area.position.x) + f64::from(area.size.width) - EDGE * scale;
    let bottom = f64::from(area.position.y) + f64::from(area.size.height) - EDGE * scale;

    window.set_position(PhysicalPosition::new(right - size.width, bottom - size.height))?;
    window.set_size(size)?;

    if !window.is_visible()? {
        window.show()?;
    }

    Ok(())
}

pub fn hold(is_held: bool) {
    popups().is_held = is_held;
}

/// The window only has the keyboard while an answer is typed. Whoever had it gets it back.
pub fn set_typing(app: &AppHandle, is_typing: bool) {
    if std::mem::replace(&mut popups().is_typing, is_typing) == is_typing {
        return;
    }

    let Some(window) = app.get_webview_window(LETTERS) else {
        return;
    };

    if is_typing {
        floating::take_keyboard(&window);
    } else {
        floating::return_keyboard(&window);
    }
}

fn take(id: u64, with_chat: bool) -> Option<Card> {
    let mut popups = popups();
    let index = popups.cards.iter().position(|card| card.id == id)?;
    let card = popups.cards.remove(index);

    if with_chat {
        popups.cards.retain(|other| {
            other.message.from != card.message.from || other.message.chat != card.message.chat
        });
    }

    Some(card)
}

/// Whoever opens a chat or answers has seen the others of it too.
pub fn act(app: &AppHandle, id: u64, act: Act) {
    set_typing(app, false);

    if let Some(card) = take(id, true) {
        tell(app);
        (card.message.on_act)(act);
    }
}

pub fn dismiss(app: &AppHandle, id: u64) {
    set_typing(app, false);
    take(id, false);
    tell(app);
}

pub fn dismiss_all(app: &AppHandle) {
    popups().cards.clear();
    tell(app);
}

/// The chat was read, here or on another device. `None` are all of a server.
pub fn clear(app: &AppHandle, from: &str, chat: Option<&str>) {
    let has_changed = {
        let mut popups = popups();
        let before = popups.cards.len();

        popups
            .cards
            .retain(|card| card.message.from != from || chat.is_some_and(|chat| card.message.chat != chat));

        before != popups.cards.len()
    };

    if has_changed {
        tell(app);
    }
}

/// The user wants those of the system instead, or the other language.
pub fn close(app: &AppHandle) {
    dismiss_all(app);

    if let Some(window) = app.get_webview_window(LETTERS) {
        let _ = window.destroy();
    }
}

pub fn are_wanted(app: &AppHandle) -> bool {
    !app.state::<AppState>().store().saved().settings.system_letters && !is_busy()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn card(id: u64) -> Card {
        Card {
            id,
            message: Message {
                from: "s".into(),
                chat: "1".into(),
                title: String::new(),
                source: String::new(),
                text: String::new(),
                picture: None,
                can_answer: true,
                on_act: Arc::new(|_| {}),
            },
            picture: None,
            mouse: None,
            is_up: false,
            goes_at: None,
        }
    }

    #[test]
    fn they_wait_for_the_user_and_for_each_other() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let at = |x| Some(PhysicalPosition::new(x, 0.0));
        let mut popups = Popups {
            cards: (1..=4).map(card).collect(),
            ..Default::default()
        };

        // nobody is there
        assert!(!popups.step(at(1.0), false, start));
        assert!(!popups.step(at(1.0), false, after(600)));

        // the mouse moves, and then lies on one of them
        assert!(!popups.step(at(2.0), false, after(601)));
        popups.is_held = true;
        assert!(!popups.step(at(2.0), false, after(606)));
        assert!(!popups.step(at(2.0), false, after(608)));
        popups.is_held = false;
        assert!(popups.step(at(3.0), false, after(612)));

        // the one that waited comes up now, and has its own time
        assert_eq!(popups.cards.len(), 1);
        assert!(!popups.step(at(3.0), false, after(613)));
        assert!(popups.cards[0].goes_at.is_none());
        assert!(!popups.step(at(3.0), true, after(614)));
        assert!(popups.step(at(3.0), true, after(621)));
    }
}
