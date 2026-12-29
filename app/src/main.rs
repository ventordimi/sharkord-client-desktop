#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Sharkord: one window for every Sharkord server.
//!
//! Each server brings its own client, so the app shows that in a webview and
//! does natively what a web page can not do well: screen sharing, global
//! hotkeys, notifications, the tray.
//!
//! No lock is taken on the main thread once the app runs. Some webview calls
//! wait for the main thread, so events there hand their work to a task.

mod address;
mod bundle;
mod clipboard;
mod commands;
mod companion;
mod downloads;
mod engine;
mod files;
mod floating;
mod hotkeys;
#[cfg(target_os = "linux")]
mod idle_loop;
#[cfg(target_os = "linux")]
mod keyboard_focus;
mod language;
mod letters;
mod logging;
mod media;
mod menu;
mod navigation;
mod notifications;
mod overlay;
mod pages;
mod paths;
mod picker;
mod plugins;
mod popups;
mod proxy;
mod reported;
mod requests;
mod server_info;
mod servers;
mod shared;
#[cfg(target_os = "linux")]
mod sharing_bar;
mod state;
mod store;
mod transfer;
mod tray;
mod views;
mod window;

use sharkord_capture::Shares;
use state::AppState;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{App, DeviceEventFilter, Manager};
use tauri_plugin_deep_link::DeepLinkExt;

// Chromium starts this program again for its helper processes, which this sorts out
#[cfg_attr(target_os = "linux", tauri_runtime_cef::cef_entry_point)]
fn main() {
    // before anything that plays sound is started
    #[cfg(target_os = "linux")]
    sharkord_capture::mark_as_own();
    logging::start();

    let shares = Arc::new(Shares::default());

    // the engine has to know it before it starts
    let language = store::Store::load(paths::config().join("servers.json"))
        .saved()
        .settings
        .language
        .clone();

    engine::configure(tauri::Builder::default(), language.as_deref())
        // the hotkeys need what this library would take, see hotkeys/raw_input.rs
        .device_event_filter(DeviceEventFilter::Always)
        .plugin(tauri_plugin_single_instance::init(|app, _, _| window::show(app)))
        .plugin(tauri_plugin_deep_link::init())
        // it would take every click on a link, and a page may not call it: the
        // webviews tell of new windows themselves, see pages.rs and window.rs
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .arg(window::HIDDEN_ARGUMENT)
                .build(),
        )
        .register_asynchronous_uri_scheme_protocol(pages::CAPTURE_SCHEME, {
            let shares = shares.clone();

            move |_, request, responder| pages::answer_capture(shares.clone(), request, responder)
        })
        .register_asynchronous_uri_scheme_protocol(files::SCHEME, files::answer)
        .register_asynchronous_uri_scheme_protocol(media::SCHEME, media::answer)
        .register_asynchronous_uri_scheme_protocol(companion::SCHEME, companion::answer)
        .invoke_handler(commands::handler())
        .setup(move |app| setup(app, shares))
        .on_menu_event(tray::on_menu)
        .on_window_event(window::on_event)
        .run(tauri::generate_context!())
        .expect("Sharkord could not start");
}

fn setup(app: &mut App, shares: Arc<Shares>) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    idle_loop::allow();

    let store = store::Store::load(paths::config().join("servers.json"));
    let settings = store.saved().settings.clone();
    let views = window::create(app, store.saved().rail_hidden, &settings)?;
    let hotkeys = hotkeys::start(app.handle().clone());

    if let Some(bindings) = store.saved().shared.get(shared::HOTKEYS) {
        hotkeys.set(bindings);
    }

    let state = AppState::new(store, views, shares, hotkeys);

    state
        .close_to_tray
        .store(settings.close_to_tray, Ordering::Relaxed);
    app.manage(state);
    #[cfg(target_os = "linux")]
    sharing_bar::keep_away(app.handle().clone());

    notifications::register();
    tray::create(app, settings.language.as_deref())?;

    let handle = app.handle().clone();

    app.deep_link().on_open_url(move |event| {
        for link in event.urls() {
            servers::open_link(&handle, &link);
        }
    });

    tauri::async_runtime::spawn(servers::run(app.handle().clone()));

    Ok(())
}
