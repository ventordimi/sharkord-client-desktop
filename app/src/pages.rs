//! The webviews the servers' clients run in.

use crate::downloads;
use crate::engine;
use crate::files;
use crate::language;
use crate::media;
use crate::navigation::Navigation;
use crate::paths;
use crate::plugins::{self, Manifest};
use crate::servers;
use crate::shared::{Theme, Values};
use crate::state::AppState;
use crate::store::Server;
use crate::window::BACKGROUND;
use serde::Serialize;
use sharkord_capture::Shares;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::http::{Request, Response};
use tauri::ipc::CapabilityBuilder;
use tauri::webview::{NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse};
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, UriSchemeResponder, Webview, WebviewBuilder,
    WebviewUrl, Window,
};
use tauri_plugin_opener::OpenerExt;
use url::Url;

pub const CAPTURE_SCHEME: &str = "capture";

const SCRIPTS: &[&str] = &[
    include_str!("../inject/host.js"),
    include_str!("../inject/unseen.js"),
    #[cfg(target_os = "linux")]
    include_str!("../inject/steady-focus.js"),
    include_str!("../inject/page-menu.js"),
    include_str!("../inject/text-menu.js"),
    include_str!("../inject/proxied-calls.js"),
    include_str!("../inject/microphone-rate.js"),
    include_str!("../inject/noise-filter.js"),
    include_str!("../inject/theme.js"),
    include_str!("../inject/client.js"),
    include_str!("../inject/keep-login.js"),
    include_str!("../inject/erase-conversation.js"),
    include_str!("../inject/language.js"),
    include_str!("../inject/mute.js"),
    include_str!("../inject/shared-settings.js"),
    include_str!("../inject/direct-messages.js"),
    include_str!("../inject/notices.js"),
    include_str!("../inject/plugins.js"),
    include_str!("../inject/screen-share.js"),
    // Chromium on Linux has a picker of its own, without the client's settings
    #[cfg(windows)]
    include_str!("../inject/skip-share-options.js"),
    include_str!("../inject/desktop-api.js"),
];

/// Labels allow few characters. The address of a server never gets in here.
fn label(server_id: &str) -> String {
    let id: String = server_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();

    format!("server-{id}")
}

/// A folder has one browser process, which has one proxy.
fn data_folder(label: &str, relay_port: Option<u16>) -> PathBuf {
    match relay_port {
        Some(_) => paths::local().join("proxied").join(label),
        None => paths::local(),
    }
}

/// What the scripts in a page know from the start.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Config<'a> {
    origin: &'a str,
    shared: &'a Values,
    theme: &'a Theme,
    plugins: Vec<Manifest>,
    is_muted: bool,
    language: &'a str,
    // how WebView2 sees a custom scheme
    capture_url: String,
    /// The app captures the picture too, and not just the sound.
    captures_picture: bool,
    files_url: String,
    /// Where the app's screens get pictures from that are behind a proxy.
    picture_url: Option<String>,
    /// A login from another device, see `transfer.rs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    login: Option<String>,
}

fn scheme_url(scheme: &str) -> String {
    format!("http://{scheme}.localhost")
}

/// Where the screens get pictures of a server from that is behind a proxy.
pub fn picture_url(server_id: &str) -> String {
    format!("{}/{server_id}?url=", scheme_url(media::SCHEME))
}

/// Runs before the client's own code, on the server's own origin only.
fn initialization_script(config: &Config) -> String {
    let config = serde_json::json!(config);
    // a block each, their names must not clash
    let scripts: String = SCRIPTS
        .iter()
        .map(|script| format!("{{\n{script}\n}}\n"))
        .collect();

    format!(
        "(() => {{\nconst config = {config};\n\
         if (window.top !== window || location.origin !== config.origin) return;\n{scripts}}})();"
    )
}

/// Its pages are remote content, which Tauri lets call nothing by itself.
fn grant(app: &AppHandle, label: &str, origin: &str) {
    let capability = CapabilityBuilder::new(format!("{label}@{origin}"))
        .remote(origin.to_string())
        .local(false)
        .webview(label)
        .permission("page");

    if let Err(error) = app.add_capability(capability) {
        log::error!("could not connect {origin} to the app: {error}");
    }
}

/// What the client is made of, for a page of the server itself: not for the
/// sites it goes through to sign in. Anything else is asked for as usual, the
/// clipboard too.
pub fn answer_permission(kind: PermissionKind, is_home: bool) -> PermissionResponse {
    match kind {
        PermissionKind::Microphone
        | PermissionKind::Camera
        | PermissionKind::Notifications
        | PermissionKind::Autoplay
            if is_home =>
        {
            PermissionResponse::Allow
        }
        // on Windows the app has a picker of its own, the engine's is not needed
        PermissionKind::DisplayCapture if is_home && !cfg!(windows) => PermissionResponse::Allow,
        _ => PermissionResponse::Default,
    }
}

/// A page opens the browser only while it is on screen, and not in a burst.
/// The browser goes around the proxy of a server.
fn open_from_page(app: &AppHandle, server_id: &str, url: &Url) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);

    if app.state::<AppState>().views().open_server().map(String::as_str) != Some(server_id) {
        return;
    }

    // a mail program takes what follows a quote or a space for its own options
    if url.as_str().contains(['"', ' ']) {
        return;
    }

    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    if last.is_some_and(|last| last.elapsed() < Duration::from_secs(1)) {
        return;
    }

    *last = Some(Instant::now());
    open_in_browser(app, url);
}

pub fn open_in_browser(app: &AppHandle, url: &Url) {
    if !matches!(url.scheme(), "http" | "https" | "mailto") {
        log::warn!("refused to open a {} link", url.scheme());

        return;
    }

    if let Err(error) = app.opener().open_url(url.as_str(), None::<&str>) {
        log::warn!("could not open a link: {error}");
    }
}

/// Not from the main thread, creating a webview waits for that.
pub fn create(window: &Window, server: &Server, relay_port: Option<u16>) -> Result<Webview, String> {
    let app = window.app_handle();
    let label = label(&server.id);
    let folder_label = label.clone();
    let url: Url = server
        .url
        .parse()
        .map_err(|_| "the address is broken".to_string())?;
    let navigation = Arc::new(Mutex::new(Navigation::new(&server.url)));
    let asking = navigation.clone();
    let popup_id = server.id.clone();
    let leaving_id = server.id.clone();
    let navigation_app = app.clone();
    let popup_app = app.clone();
    let saving_id = server.id.clone();
    let server_id = server.id.clone();

    let plugins = plugins::enabled(app);
    let picture_url = relay_port.map(|_| picture_url(&server.id));
    let login = app.state::<AppState>().logins().remove(&server.id);
    let script = {
        let state = app.state::<AppState>();
        let store = state.store();
        let saved = store.saved();

        initialization_script(&Config {
            origin: &server.url,
            shared: &saved.shared,
            theme: &saved.theme,
            plugins,
            is_muted: server.muted.is_some(),
            language: language::of_pages(saved.settings.language.as_deref()),
            capture_url: scheme_url(CAPTURE_SCHEME),
            captures_picture: cfg!(windows),
            files_url: scheme_url(files::SCHEME),
            picture_url,
            login,
        })
    };

    grant(app, &label, &server.url);

    let builder = WebviewBuilder::new(label, WebviewUrl::External(url))
        .initialization_script(script)
        .background_color(BACKGROUND)
        // the client takes dropped files itself
        .disable_drag_drop_handler()
        .on_permission_request(move |_, kind| {
            let is_home = asking.lock().is_ok_and(|navigation| navigation.is_home());

            answer_permission(kind, is_home)
        })
        .on_navigation(move |url| {
            let is_allowed = navigation
                .lock()
                .map(|mut navigation| navigation.is_allowed(url, Instant::now()))
                .unwrap_or(false);

            if !is_allowed {
                open_from_page(&navigation_app, &leaving_id, url);
            }

            is_allowed
        })
        .on_new_window(move |url, _| {
            open_from_page(&popup_app, &popup_id, &url);

            NewWindowResponse::Deny
        })
        .on_download(move |webview, event| downloads::answer(webview.app_handle(), &saving_id, event))
        .on_page_load(move |webview, payload| {
            if payload.event() == PageLoadEvent::Started {
                let app = webview.app_handle().clone();
                let label = webview.label().to_string();
                let id = server_id.clone();

                tauri::async_runtime::spawn(async move { servers::page_restarted(&app, &id, &label) });
            }
        });

    let folder = data_folder(&folder_label, relay_port);
    let builder = engine::profile(builder, folder, relay_port, app)
        // hidden until the views place it
        .position(LogicalPosition::new(0.0, 0.0))
        .size(LogicalSize::new(0.0, 0.0));
    let webview = window.add_child(builder).map_err(|error| error.to_string())?;

    if relay_port.is_some() {
        engine::keep_behind_proxy(&webview);
    }
    engine::keep_out_of_shares(&webview);
    engine::hide_browser_menu(&webview);

    Ok(webview)
}

/// The same to all pages but one, which has it already.
pub fn send_to_others(app: &AppHandle, except: Option<&str>, event: &str, payload: &impl Serialize) {
    let webviews = app.state::<AppState>().views().pages_without(except);

    for webview in webviews {
        send_to(&webview, event, payload);
    }
}

/// Hands an event to the scripts in a page.
pub fn send(app: &AppHandle, server_id: &str, event: &str, payload: &impl Serialize) {
    let webview = app.state::<AppState>().views().page(server_id);

    if let Some(webview) = webview {
        send_to(&webview, event, payload);
    }
}

pub fn send_to(webview: &Webview, event: &str, payload: &impl Serialize) {
    let Ok(payload) = serde_json::to_string(payload) else {
        return;
    };
    // a page to sign in at could stand in the server's place, nothing is for it
    let state = webview.state::<AppState>();
    let id = state.views().server_of(webview.label());
    let guard = id
        .and_then(|id| state.server(&id))
        .and_then(|server| serde_json::to_string(&server.url).ok())
        .map(|url| format!("location.origin === new URL({url}).origin && "))
        .unwrap_or_default();
    let result = webview.eval(format!(
        "{guard}window.__sharkordHost?.receive('{event}', {payload})"
    ));

    if let Err(error) = result {
        log::warn!("could not reach a page: {error}");
    }
}

/// The frames and the sound of a share. Every request waits for its data, so
/// it gets a thread; a page has two of them open at most.
pub fn answer_capture(shares: Arc<Shares>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    tauri::async_runtime::spawn_blocking(move || {
        let uri = request.uri();
        let reply = shares.answer(uri.path(), uri.query().unwrap_or_default());
        let response = Response::builder()
            .status(reply.status)
            // any page may ask, only the one that knows the key gets something
            .header("Access-Control-Allow-Origin", "*")
            .header("Cache-Control", "no-store")
            .header("Content-Type", "application/octet-stream")
            .body(reply.body);

        if let Ok(response) = response {
            responder.respond(response);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_safe() {
        assert_eq!(label("0192-ab.c/d"), "server-0192-ab_c_d");
    }

    #[test]
    fn the_script_only_runs_on_its_origin() {
        let script = initialization_script(&Config {
            origin: "https://x.dev",
            shared: &Values::new(),
            theme: &Theme::default(),
            plugins: Vec::new(),
            is_muted: false,
            language: "en",
            capture_url: scheme_url(CAPTURE_SCHEME),
            captures_picture: true,
            files_url: scheme_url(files::SCHEME),
            picture_url: None,
            login: None,
        });

        assert!(script.contains(r#""origin":"https://x.dev""#));
        assert!(script.contains("location.origin !== config.origin"));
        assert!(script.contains(r#""captureUrl":"http://capture.localhost""#));
    }
}
