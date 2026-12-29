//! The one window of the app.

use crate::engine;
#[cfg(target_os = "linux")]
use crate::keyboard_focus;
use crate::language;
use crate::menu;
use crate::overlay;
use crate::pages;
use crate::paths;
use crate::popups;
use crate::state::AppState;
use crate::store::Settings;
use crate::tray;
use crate::views::{Views, SHELL};
use std::sync::atomic::Ordering;
use tauri::webview::{Color, NewWindowResponse};
use tauri::window::WindowBuilder;
use tauri::{
    App, AppHandle, LogicalPosition, LogicalSize, Manager, WebviewBuilder, WebviewUrl, Window, WindowEvent,
};

pub const MAIN: &str = "main";
const WIDTH: f64 = 1280.0;
const HEIGHT: f64 = 800.0;

/// Passed when Windows starts the app. It then waits in the tray, if the user wants that.
pub const HIDDEN_ARGUMENT: &str = "--hidden";

/// Shown until a page paints, instead of white.
pub const BACKGROUND: Color = Color(10, 10, 10, 255);

pub fn create(app: &App, rail_hidden: bool, settings: &Settings) -> tauri::Result<Views> {
    let is_autostart = std::env::args().any(|argument| argument == HIDDEN_ARGUMENT);
    let starts_hidden = is_autostart && settings.start_hidden;
    let window = WindowBuilder::new(app, MAIN)
        .title("Sharkord")
        .inner_size(WIDTH, HEIGHT)
        .min_inner_size(800.0, 500.0)
        .center()
        .visible(!starts_hidden)
        .background_color(BACKGROUND)
        .build()?;
    let opener = app.handle().clone();
    let shell = WebviewBuilder::new(SHELL, WebviewUrl::App("index.html".into()))
        .initialization_script(language::script(settings.language.as_deref()))
        // servers are sorted by dragging, which this handler would swallow
        .disable_drag_drop_handler()
        .background_color(BACKGROUND)
        // the microphone test and the camera preview in the settings
        .on_permission_request(|_, kind| pages::answer_permission(kind, true))
        // links in the chat
        .on_new_window(move |url, _| {
            pages::open_in_browser(&opener, &url);

            NewWindowResponse::Deny
        });
    let shell = engine::profile(shell, paths::local(), None, app)
        .position(LogicalPosition::new(0.0, 0.0))
        .size(LogicalSize::new(WIDTH, HEIGHT));
    let shell = window.add_child(shell)?;

    // it plays the calls of plugins
    engine::keep_out_of_shares(&shell);
    engine::hide_browser_menu(&shell);
    #[cfg(target_os = "linux")]
    keyboard_focus::hand_on(&window);

    Ok(Views::new(window, shell, rail_hidden, starts_hidden))
}

/// Neither in the tray nor minimized.
pub fn is_on_screen(app: &AppHandle) -> bool {
    app.get_window(MAIN)
        .is_some_and(|window| window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false))
}

pub fn show(app: &AppHandle) {
    if let Some(window) = app.get_window(MAIN) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        set_away(app, false);
    }
}

/// The pages rest while the window is in the tray. Not from here: this may be
/// the thread that the views wait for.
fn set_away(app: &AppHandle, is_away: bool) {
    let app = app.clone();

    tauri::async_runtime::spawn(async move { app.state::<AppState>().views().set_away(is_away) });
}

fn fit_later(app: AppHandle) {
    tauri::async_runtime::spawn(async move { app.state::<AppState>().views().apply() });
}

pub fn on_event(window: &Window, event: &WindowEvent) {
    if window.label() == menu::MENU {
        // a click next to it
        if let WindowEvent::Focused(false) = event {
            menu::close(window.app_handle());
        }

        return;
    }

    // it is made anew when it is needed
    if window.label() == popups::LETTERS {
        return;
    }

    if window.label() == overlay::PICKER {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            window.state::<AppState>().picker.cancel();
        }

        return;
    }

    match event {
        // the window of the menus would keep the app running
        WindowEvent::Destroyed => window.app_handle().exit(0),
        WindowEvent::Moved(_) => {
            menu::close(window.app_handle());
            overlay::follow(window);
        }
        // at once, the pages would trail behind the edge otherwise
        WindowEvent::Resized(size) => {
            menu::close(window.app_handle());
            overlay::follow(window);

            let scale = window.scale_factor().unwrap_or(1.0);
            let state = window.state::<AppState>();
            let views = state.views_now();

            match views {
                Some(views) => views.fit(size.to_logical(scale)),
                None => fit_later(window.app_handle().clone()),
            }
        }
        WindowEvent::ScaleFactorChanged { .. } => {
            let app = window.app_handle().clone();

            menu::close(&app);
            overlay::follow(window);
            tray::refresh(&app);
            fit_later(app);
        }
        // the colours of the taskbar may have changed, or its screen
        WindowEvent::ThemeChanged(_) | WindowEvent::Focused(true) => tray::refresh(window.app_handle()),
        WindowEvent::CloseRequested { api, .. }
            if window.state::<AppState>().close_to_tray.load(Ordering::Relaxed) =>
        {
            api.prevent_close();
            window.state::<AppState>().picker.cancel();
            let _ = window.hide();
            set_away(window.app_handle(), true);
        }
        _ => {}
    }
}
