//! Adding, opening, reloading and removing servers.

use crate::address;
use crate::letters;
use crate::pages;
use crate::proxy::{Proxy, Relay};
use crate::requests;
use crate::server_info::{self, InfoError};
use crate::state::{publish, update_page, AppState, Page, Status};
use crate::store::{Mute, Server};
use crate::views::{Screen, SHELL};
use crate::window;
use serde_json::json;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use url::Url;

const RETRY_EVERY: Duration = Duration::from_secs(10);
const LEAVE_TIMEOUT: Duration = Duration::from_millis(500);

/// Loads the open server first, then the others, and keeps trying the ones
/// that do not answer.
pub async fn run(app: AppHandle) {
    let state = app.state::<AppState>();
    let selected = state.store().saved().selected_id.clone();

    state.views().select(selected.clone());
    publish(&app);

    if let Some(id) = &selected {
        load(&app, id).await;
    }

    if state.store().saved().settings.connect_all {
        load_all(&app).await;
    }

    loop {
        tokio::time::sleep(RETRY_EVERY).await;
        end_mutes(&app);

        let unreachable: Vec<String> = state
            .pages()
            .iter()
            .filter(|(_, page)| page.status == Status::Unreachable)
            .map(|(id, _)| id.clone())
            .collect();

        for id in unreachable {
            load(&app, &id).await;
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_millis() as u64)
        .unwrap_or_default()
}

fn end_mutes(app: &AppHandle) {
    let now = now();
    let over: Vec<String> = app
        .state::<AppState>()
        .store()
        .saved()
        .servers
        .iter()
        .filter(|server| server.muted.is_some_and(|mute| mute.is_over(now)))
        .map(|server| server.id.clone())
        .collect();

    for id in over {
        set_muted(app, &id, None);
    }
}

pub fn is_muted(app: &AppHandle, id: &str) -> bool {
    app.state::<AppState>()
        .server(id)
        .and_then(|server| server.muted)
        .is_some_and(|mute| !mute.is_over(now()))
}

/// For some minutes, or until it is turned off again.
pub fn mute(app: &AppHandle, id: &str, minutes: Option<u32>) {
    let until = minutes.map(|minutes| now() + u64::from(minutes) * 60_000);

    set_muted(app, id, Some(Mute { until }));
}

pub fn set_muted(app: &AppHandle, id: &str, muted: Option<Mute>) {
    app.state::<AppState>().store().update(|saved| {
        if let Some(server) = saved.servers.iter_mut().find(|server| server.id == id) {
            server.muted = muted;
        }
    });
    pages::send(app, id, "muted", &muted.is_some());
    publish(app);
}

pub async fn load_all(app: &AppHandle) {
    let ids: Vec<String> = {
        let state = app.state::<AppState>();
        let store = state.store();

        store
            .saved()
            .servers
            .iter()
            .map(|server| server.id.clone())
            .collect()
    };

    for id in ids {
        load(app, &id).await;
    }
}

/// Loads a server's page unless it is there already.
async fn load(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    let Some(server) = state.server(id) else {
        return;
    };

    {
        let mut pages = state.pages();
        let page = pages.entry(id.to_string()).or_default();

        if matches!(page.status, Status::Connecting | Status::Ready) {
            return;
        }

        page.status = Status::Connecting;
    }

    publish(app);

    // a webview would show the browser's error page for a server that is down
    let info = match relay(app, &server).await {
        Ok(port) => server_info::fetch(&server.url, port).await,
        Err(error) => {
            log::error!("could not start the relay to the proxy: {error}");

            Err(InfoError::Unreachable)
        }
    };
    let status = match info {
        Ok(info) => {
            state.store().update(|saved| {
                if let Some(server) = saved.servers.iter_mut().find(|server| server.id == id) {
                    server.name = info.name;
                    server.icon_url = info.icon_url;
                }
            });

            show_page(app, id)
        }
        Err(_) => Status::Unreachable,
    };

    // removed while it was loading
    if state.server(id).is_none() {
        state.pages().remove(id);
        state.views().remove(id);
    } else {
        update_page(app, id, |page| page.status = status);
    }

    publish(app);
}

/// The port to reach a server through its proxy, none without a proxy.
pub async fn relay(app: &AppHandle, server: &Server) -> std::io::Result<Option<u16>> {
    let Some(proxy) = &server.proxy else {
        return Ok(None);
    };
    let state = app.state::<AppState>();
    let running = state.relays().get(&server.id).map(Relay::port);

    if running.is_some() {
        return Ok(running);
    }

    let relay = Relay::start(&server.id, proxy.clone()).await?;
    let port = state.relays().entry(server.id.clone()).or_insert(relay).port();

    Ok(Some(port))
}

fn show_page(app: &AppHandle, id: &str) -> Status {
    let state = app.state::<AppState>();
    let window = state.views().window();
    let Some(server) = state.server(id) else {
        return Status::Idle;
    };

    let relay_port = state.relays().get(id).map(Relay::port);

    if server.proxy.is_some() != relay_port.is_some() {
        return Status::Unreachable;
    }

    match pages::create(&window, &server, relay_port) {
        Ok(webview) => {
            state.views().insert(id, webview);

            Status::Ready
        }
        Err(error) => {
            log::error!("could not open {}: {error}", server.url);

            Status::Unreachable
        }
    }
}

pub async fn select(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();

    if state.server(id).is_none() {
        return;
    }

    state.picker.cancel();
    leave_conversation(app).await;
    state
        .store()
        .update(|saved| saved.selected_id = Some(id.to_string()));

    {
        let mut views = state.views();

        views.set_screen(Screen::None);
        views.select(Some(id.to_string()));
    }

    publish(app);
    load(app, id).await;
}

/// The error is a name the add screen has a text for.
pub async fn add(app: &AppHandle, input: &str, proxy: Option<Proxy>) -> Result<(), &'static str> {
    let origin = address::parse(input).ok_or("invalid")?;
    let proxy = parse_proxy(proxy)?;
    let server = Server {
        proxy: proxy.clone(),
        ..ask(&origin, proxy).await?
    };
    let id = server.id.clone();

    if !app.state::<AppState>().store().update(|saved| saved.add(server)) {
        return Err("already-added");
    }

    // not waited for, the add screen closes right away
    let app = app.clone();

    tauri::async_runtime::spawn(async move { select(&app, &id).await });

    Ok(())
}

fn parse_proxy(proxy: Option<Proxy>) -> Result<Option<Proxy>, &'static str> {
    proxy
        .map(|proxy| proxy.parse().ok_or("invalid-proxy"))
        .transpose()
}

/// Whether there is a server, reached the way it is going to be.
async fn ask(origin: &str, proxy: Option<Proxy>) -> Result<Server, &'static str> {
    let is_proxied = proxy.is_some();
    let relay = match proxy {
        Some(proxy) => Some(Relay::start("", proxy).await.map_err(|_| "unreachable-proxy")?),
        None => None,
    };

    server_info::fetch(origin, relay.as_ref().map(Relay::port))
        .await
        .map_err(|error| match error {
            InfoError::Unreachable if is_proxied => "unreachable-proxy",
            InfoError::Unreachable => "unreachable",
            InfoError::NotSharkord => "not-sharkord",
        })
}

/// Another proxy for a server that is in the list, or none.
pub async fn set_proxy(app: &AppHandle, id: &str, proxy: Option<Proxy>) -> Result<(), &'static str> {
    let state = app.state::<AppState>();
    let server = state.server(id).ok_or("unreachable")?;
    let proxy = parse_proxy(proxy)?;

    if server.proxy != proxy {
        ask(&server.url, proxy.clone()).await?;
        state.store().update(|saved| {
            if let Some(server) = saved.servers.iter_mut().find(|server| server.id == id) {
                server.proxy = proxy.clone();
            }
        });
        // the page starts over, its browser keeps the way it was started with
        close_page(app, id);

        match proxy {
            Some(proxy) => {
                if let Some(relay) = state.relays().get(id) {
                    relay.set(proxy);
                }
            }
            None => drop(state.relays().remove(id)),
        }
    }

    let app = app.clone();
    let id = id.to_string();

    tauri::async_runtime::spawn(async move { select(&app, &id).await });

    Ok(())
}

/// Another screen. The page of a conversation is a whole page again.
pub async fn show_screen(app: &AppHandle, screen: Screen) {
    if screen != Screen::Messages {
        leave_conversation(app).await;
    }

    app.state::<AppState>().views().set_screen(screen);
    publish(app);
}

/// Shows a server's own conversation with someone next to the list of all.
pub async fn show_conversation(app: &AppHandle, id: &str, user_id: i64) -> Result<(), String> {
    let state = app.state::<AppState>();
    let result = requests::ask(app, id, "enter", json!({ "userId": user_id })).await;
    // the user may be somewhere else by now
    let is_wanted = state.views().screen() == Screen::Messages;

    if !is_wanted {
        leave(app, id).await;

        return Ok(());
    }

    let previous = state
        .views()
        .set_conversation(result.is_ok().then(|| id.to_string()));

    if let Some(previous) = previous.filter(|previous| previous != id) {
        leave(app, &previous).await;
    }

    result.map(drop)
}

pub async fn leave_conversation(app: &AppHandle) {
    let conversation = app.state::<AppState>().views().conversation().cloned();

    if let Some(id) = conversation {
        leave(app, &id).await;
        app.state::<AppState>().views().set_conversation(None);
    }
}

/// Waits a moment, or the page is seen while it changes.
async fn leave(app: &AppHandle, id: &str) {
    let _ = tokio::time::timeout(LEAVE_TIMEOUT, requests::ask(app, id, "leave", json!({}))).await;
}

/// Everything there is about a page, and the page.
fn close_page(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();

    forget_page(app, id);
    letters::clear_all_of(app, id);
    state.pages().remove(id);
    state.direct_messages().remove(id);
    let _ = app.emit_to(SHELL, "direct-messages", json!({ "serverId": id, "value": null }));
    state.views().remove(id);
}

pub async fn remove(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();
    let next = state.store().update(|saved| {
        saved.remove(id);

        saved.selected_id.clone()
    });

    state.views().select(next.clone());
    close_page(app, id);
    state.relays().remove(id);
    publish(app);

    if let Some(next) = next {
        load(app, &next).await;
    }
}

pub async fn reload(app: &AppHandle, id: &str) {
    let webview = app.state::<AppState>().views().page(id);

    match webview {
        Some(webview) => {
            if let Err(error) = webview.reload() {
                log::warn!("could not reload a page: {error}");
            }
        }
        None => load(app, id).await,
    }
}

/// Ends what the app does for a page.
fn forget_page(app: &AppHandle, id: &str) {
    let state = app.state::<AppState>();

    state.shares.end_all_of(id);
}

/// The page starts over, what it said before does not hold anymore.
pub fn page_restarted(app: &AppHandle, id: &str, label: &str) {
    if app.state::<AppState>().views().server_of(label).is_none() {
        return;
    }

    forget_page(app, id);
    update_page(app, id, |page| {
        *page = Page {
            status: page.status,
            ..Default::default()
        }
    });
}

/// `sharkord://add-server?url=…` fills in the add screen. Adding stays a
/// click, any web page can open such a link.
pub fn open_link(app: &AppHandle, link: &Url) {
    let Some(address) = address::from_link(link) else {
        return;
    };
    let app = app.clone();

    tauri::async_runtime::spawn(async move {
        window::show(&app);
        show_screen(&app, Screen::AddServer).await;
        let _ = app.emit_to(SHELL, "suggest-server", address);
    });
}
