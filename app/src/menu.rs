//! The menus on a right click.
//!
//! They are a small window of their own, the page of a server
//! covers what the app's screens draw.

use crate::clipboard;
use crate::engine::{self, Edit};
use crate::floating;
use crate::overlay::PICKER;
use crate::pages;
use crate::popups;
use crate::servers;
use crate::state::AppState;
use crate::tray;
use crate::views::{Screen, SHELL};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition};

pub const MENU: &str = "menu";
const FOCUS_WAIT: Duration = Duration::from_millis(60);

/// Around the menu, for its shadow. The same as in `ui/src/menu.jsx`, which
/// has none on Linux, windows there are not see-through.
const MARGIN: f64 = if cfg!(windows) { 12.0 } else { 0.0 };

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "id", rename_all = "kebab-case")]
pub enum Menu {
    Server(String),
    /// Someone in the list of conversations, by the key of the list.
    Contact(String),
    /// The same with accounts linked to it.
    MainAccount(String),
    /// An account that was linked to someone.
    Account(String),
    /// A conversation in that list, of a server or a plugin.
    Chat(Chat),
    /// Selected text, or a text field.
    Text(Text),
    /// What a screen or a page put together itself: for a message, a link, a file.
    Items(Items),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    pub key: String,
    /// What can be done with it, the list knows.
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Text {
    /// Where it is, by label.
    pub webview: String,
    pub can_copy: bool,
    pub can_edit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Items {
    /// Where it was asked for, by label. What is picked goes back there.
    #[serde(default)]
    pub webview: String,
    pub actions: Vec<Action>,
    /// For [`Action::CopyText`].
    #[serde(default, skip_serializing)]
    pub text: String,
    /// For [`Action::OpenLink`] and [`Action::CopyLink`].
    #[serde(default, skip_serializing)]
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    Reload,
    Connection,
    Remove,
    Mute,
    Unmute,
    Link,
    Unlink,
    UnlinkAll,
    Cut,
    Copy,
    Paste,
    SelectAll,
    MakeMain,
    Download,
    CopyPicture,
    OpenLink,
    CopyLink,
    CopyText,
    CopyName,
    Open,
    Reply,
    Thread,
    Edit,
    Forward,
    /// Into what the user saved for themselves.
    SaveText,
    Resend,
    Erase,
    PinMessage,
    UnpinMessage,
    AddServer,
    Settings,
    Pin,
    Unpin,
    Archive,
    Unarchive,
    Block,
    Leave,
    Close,
    Delete,
}

/// The menu that is open, and where.
#[derive(Default)]
pub struct Menus(Mutex<Option<(Menu, PhysicalPosition<f64>)>>);

impl Menus {
    fn set(&self, menu: Option<(Menu, PhysicalPosition<f64>)>) {
        *self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = menu;
    }

    fn get(&self) -> Option<(Menu, PhysicalPosition<f64>)> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn current(&self) -> Option<Menu> {
        self.get().map(|(menu, _)| menu)
    }
}

/// The windows of the menus and the picker come anew in the other language.
pub fn change_language(app: &AppHandle) {
    let chosen = app.state::<AppState>().store().saved().settings.language.clone();

    for label in [MENU, PICKER] {
        if let Some(window) = app.get_webview_window(label) {
            let _ = window.destroy();
        }
    }

    popups::close(app);
    tray::change_language(app, chosen.as_deref());
}

/// The open menu with what its items depend on.
pub fn current(app: &AppHandle) -> Option<Value> {
    let menu = app.state::<AppState>().menus.current()?;
    let muted = match &menu {
        Menu::Server(id) if servers::is_muted(app, id) => {
            app.state::<AppState>().server(id).and_then(|server| server.muted)
        }
        _ => None,
    };
    let mut value = json!(menu);

    value["muted"] = json!(muted);

    Some(value)
}

/// At the mouse. The window shows once it knows how large the menu is.
pub fn open(app: &AppHandle, menu: Menu) {
    let result = app.cursor_position().and_then(|position| {
        app.state::<AppState>().menus.set(Some((menu, position)));
        floating::window(app, MENU, Some(close))?;

        // a new window asks for it instead
        app.emit_to(MENU, "menu", current(app))
    });

    if let Err(error) = result {
        log::error!("could not open a menu: {error}");
    }
}

/// Below and right of the mouse, or on its other side at the edge.
fn place(mouse: f64, length: f64, start: f64, end: f64, margin: f64) -> f64 {
    if mouse + length - 2.0 * margin <= end {
        mouse - margin
    } else {
        (mouse - length + margin).max(start - margin)
    }
}

pub fn show(app: &AppHandle, width: f64, height: f64) -> tauri::Result<()> {
    let (Some((_, mouse)), Some(window)) =
        (app.state::<AppState>().menus.get(), app.get_webview_window(MENU))
    else {
        return Ok(());
    };
    let monitor = app.monitor_from_point(mouse.x, mouse.y)?;
    let scale = match &monitor {
        Some(monitor) => monitor.scale_factor(),
        None => window.scale_factor()?,
    };
    let size = LogicalSize::new(width, height).to_physical::<f64>(scale);
    let margin = MARGIN * scale;
    let position = match &monitor {
        Some(monitor) => {
            let area = monitor.work_area();
            let (left, top) = (f64::from(area.position.x), f64::from(area.position.y));

            PhysicalPosition::new(
                place(
                    mouse.x,
                    size.width,
                    left,
                    left + f64::from(area.size.width),
                    margin,
                ),
                place(
                    mouse.y,
                    size.height,
                    top,
                    top + f64::from(area.size.height),
                    margin,
                ),
            )
        }
        None => PhysicalPosition::new(mouse.x - margin, mouse.y - margin),
    };

    // moving to a screen with another scale changes the size
    window.set_position(position)?;
    window.set_size(size)?;
    window.show()?;
    window.set_focus()
}

pub fn close(app: &AppHandle) {
    let menus = &app.state::<AppState>().menus;

    // this is asked for with every step of a window that is dragged
    if menus.get().is_none() {
        return;
    }

    menus.set(None);

    if let Some(window) = app.get_webview_window(MENU) {
        let _ = window.hide();
    }
}

/// `minutes` is how long to mute for.
pub async fn choose(app: &AppHandle, action: Action, minutes: Option<u32>) {
    let Some(menu) = app.state::<AppState>().menus.current() else {
        return;
    };

    close(app);

    match (menu, action) {
        (Menu::Server(id), Action::Reload) => servers::reload(app, &id).await,
        (Menu::Server(id), Action::Connection) => {
            servers::select(app, &id).await;
            servers::show_screen(app, Screen::Connection).await;
        }
        (Menu::Server(id), Action::Mute) => servers::mute(app, &id, minutes),
        (Menu::Server(id), Action::Unmute) => servers::set_muted(app, &id, None),
        (Menu::Server(id), Action::Remove) => servers::remove(app, &id).await,
        (Menu::Chat(chat), action) if chat.actions.contains(&action) => {
            let _ = app.emit_to(
                SHELL,
                "contact-action",
                json!({ "key": chat.key, "action": action, "minutes": minutes }),
            );
        }
        // the list does this itself
        (
            Menu::Contact(key) | Menu::MainAccount(key) | Menu::Account(key),
            Action::Link | Action::Unlink | Action::MakeMain,
        ) => {
            let _ = app.emit_to(SHELL, "contact-action", json!({ "key": key, "action": action }));
        }
        (Menu::Text(text), Action::Cut) => edit(app, &text, Edit::Cut).await,
        (Menu::Text(text), Action::Copy) => edit(app, &text, Edit::Copy).await,
        (Menu::Text(text), Action::Paste) => edit(app, &text, Edit::Paste).await,
        (Menu::Text(text), Action::SelectAll) => edit(app, &text, Edit::SelectAll).await,
        (Menu::Items(items), action) if items.actions.contains(&action) => match action {
            Action::CopyText | Action::CopyName => clipboard::copy_text(&items.text),
            Action::SaveText => {
                let _ = app.emit_to(SHELL, "save-text", &items.text);
            }
            Action::CopyLink => clipboard::copy_text(&items.url),
            Action::OpenLink => {
                if let Ok(url) = items.url.parse() {
                    pages::open_in_browser(app, &url);
                }
            }
            _ => hand_back(app, &items, action),
        },
        _ => {}
    }
}

/// Whoever put the menu together does it, and has the file or the way to it.
fn hand_back(app: &AppHandle, items: &Items, action: Action) {
    let state = app.state::<AppState>();

    if items.webview == SHELL {
        if action == Action::CopyPicture {
            state.pictures.expect(SHELL);
        }

        let _ = app.emit_to(SHELL, "menu-action", action);

        return;
    }

    let server_id = state.views().server_of(&items.webview);
    let (Some(webview), Some(server_id)) = (app.get_webview(&items.webview), server_id) else {
        return;
    };

    match action {
        Action::Download => state.downloads.expect(&server_id),
        Action::CopyPicture => state.pictures.expect(&items.webview),
        _ => {}
    }

    pages::send_to(&webview, "menu-action", &action);
}

async fn edit(app: &AppHandle, text: &Text, edit: Edit) {
    let Some(webview) = app.get_webview(&text.webview) else {
        return;
    };

    // the menu had the keyboard, and the text field needs it
    let _ = webview.set_focus();
    tokio::time::sleep(FOCUS_WAIT).await;
    engine::edit(&webview, edit);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_on_the_screen() {
        // the menu itself is 100 long, 10 around it
        assert_eq!(place(50.0, 120.0, 0.0, 1000.0, 10.0), 40.0);
        assert_eq!(place(950.0, 120.0, 0.0, 1000.0, 10.0), 840.0);
        assert_eq!(place(900.0, 120.0, 0.0, 1000.0, 10.0), 890.0);
        assert_eq!(place(30.0, 120.0, 0.0, 60.0, 10.0), -10.0);
        assert_eq!(place(-20.0, 120.0, -500.0, 0.0, 10.0), -130.0);
    }
}
