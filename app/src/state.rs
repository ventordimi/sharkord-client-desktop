//! What the app knows while it runs, and the part of it the screens show.

use crate::clipboard::Pictures;
use crate::companion::Companions;
use crate::downloads::Downloads;
use crate::hotkeys::Hotkeys;
use crate::menu::Menus;
use crate::overlay::PICKER;
use crate::picker::Picker;
use crate::proxy::Relay;
use crate::requests::Requests;
use crate::shared::{Link, Values};
use crate::store::{Server, Settings, ShareSettings, Store};
use crate::transfer::Transfers;
use crate::views::{Screen, Views, SHELL};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sharkord_capture::Shares;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_autostart::ManagerExt;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    #[default]
    Idle,
    Connecting,
    Ready,
    Unreachable,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unread {
    pub count: u32,
    pub mentioned: bool,
}

/// What a server's page last said about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page {
    pub status: Status,
    pub unread: Unread,
    pub connection: Option<String>,
    pub in_voice: bool,
    pub mismatch: Option<String>,
}

pub struct AppState {
    store: Mutex<Store>,
    views: Mutex<Views>,
    pages: Mutex<HashMap<String, Page>>,
    pub shares: Arc<Shares>,
    pub picker: Picker,
    pub menus: Menus,
    pub downloads: Downloads,
    pub pictures: Pictures,
    pub companions: Companions,
    /// Whether there is a call in the app's own screens, of a plugin.
    pub in_app_call: AtomicBool,
    relays: Mutex<HashMap<String, Relay>>,
    pub transfers: Transfers,
    /// Tokens that came from another device, until their page has them.
    logins: Mutex<HashMap<String, String>>,
    pub requests: Requests,
    direct_messages: Mutex<HashMap<String, Value>>,
    pub hotkeys: Hotkeys,
    /// A copy of the setting the main thread can read without a lock.
    pub close_to_tray: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Each lock is held on its own, never two at a time.
impl AppState {
    pub fn new(store: Store, views: Views, shares: Arc<Shares>, hotkeys: Hotkeys) -> Self {
        AppState {
            store: store.into(),
            views: views.into(),
            pages: Default::default(),
            shares,
            picker: Picker::default(),
            menus: Menus::default(),
            downloads: Downloads::default(),
            pictures: Pictures::default(),
            companions: Companions::default(),
            in_app_call: AtomicBool::new(false),
            relays: Default::default(),
            transfers: Transfers::default(),
            logins: Default::default(),
            requests: Requests::default(),
            direct_messages: Default::default(),
            hotkeys,
            close_to_tray: AtomicBool::new(true),
        }
    }

    pub fn store(&self) -> MutexGuard<'_, Store> {
        lock(&self.store)
    }

    pub fn views(&self) -> MutexGuard<'_, Views> {
        lock(&self.views)
    }

    /// For the thread of the windows. It must not wait, who holds the lock may
    /// be waiting for that thread.
    pub fn views_now(&self) -> Option<MutexGuard<'_, Views>> {
        self.views.try_lock().ok()
    }

    /// The conversations of each server, as its page reports them.
    pub fn direct_messages(&self) -> MutexGuard<'_, HashMap<String, Value>> {
        lock(&self.direct_messages)
    }

    /// The ways through the proxies, by server.
    pub fn relays(&self) -> MutexGuard<'_, HashMap<String, Relay>> {
        lock(&self.relays)
    }

    pub fn logins(&self) -> MutexGuard<'_, HashMap<String, String>> {
        lock(&self.logins)
    }

    pub fn pages(&self) -> MutexGuard<'_, HashMap<String, Page>> {
        lock(&self.pages)
    }

    pub fn server(&self, id: &str) -> Option<Server> {
        self.store().saved().server(id).cloned()
    }

    /// Hotkeys go to the call, otherwise to the open server.
    pub fn hotkey_server(&self) -> Option<String> {
        if self.in_app_call.load(Ordering::Relaxed) {
            return Some(SHELL.into());
        }

        let in_voice = self
            .pages()
            .iter()
            .find(|(_, page)| page.in_voice)
            .map(|(id, _)| id.clone());

        in_voice.or_else(|| self.views().open_server().cloned())
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ServerEntry {
    #[serde(flatten)]
    server: Server,
    #[serde(flatten)]
    page: Page,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    servers: Vec<ServerEntry>,
    selected_id: Option<String>,
    rail_hidden: bool,
    screen: Screen,
    settings: Settings,
    share: ShareSettings,
    shared: Values,
    links: Vec<Link>,
    auto_start: bool,
    is_portable: bool,
    /// Only Windows has the app's picker, Linux asks through the system.
    has_picker: bool,
    version: String,
    /// What the app's screens are in, `settings` has what was chosen.
    language: &'static str,
}

pub fn snapshot(app: &AppHandle) -> Snapshot {
    let state = app.state::<AppState>();
    let saved = state.store().saved().clone();
    let pages = state.pages().clone();
    let screen = state.views().screen();

    Snapshot {
        servers: saved
            .servers
            .into_iter()
            .map(|server| ServerEntry {
                page: pages.get(&server.id).cloned().unwrap_or_default(),
                server,
            })
            .collect(),
        language: crate::language::of_app(saved.settings.language.as_deref()),
        selected_id: saved.selected_id,
        rail_hidden: saved.rail_hidden,
        screen,
        settings: saved.settings,
        share: saved.share,
        shared: saved.shared,
        links: saved.links,
        is_portable: crate::paths::is_portable(),
        has_picker: cfg!(windows),
        auto_start: app.autostart().is_enabled().unwrap_or(false),
        version: app.package_info().version.to_string(),
    }
}

/// Tells the app's own screens that something changed.
pub fn publish(app: &AppHandle) {
    let state = snapshot(app);

    for target in [SHELL, PICKER] {
        if let Err(error) = app.emit_to(target, "state", &state) {
            log::warn!("could not update the screens: {error}");
        }
    }
}

/// Changes what is known about a page and shows it.
pub fn update_page(app: &AppHandle, id: &str, change: impl FnOnce(&mut Page)) {
    let is_changed = {
        let state = app.state::<AppState>();
        let mut pages = state.pages();
        let page = pages.entry(id.to_string()).or_default();
        let before = page.clone();

        change(page);

        *page != before
    };

    if is_changed {
        publish(app);
    }
}
