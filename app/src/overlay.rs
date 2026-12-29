//! The choice of what to share, over the page of the server.
//!
//! The app's screens can not draw over a page, a webview covers what is below
//! it. So this is a transparent window that lies on the main one.

#[cfg(not(target_os = "linux"))]
use crate::floating;
use crate::state::AppState;
use crate::views::SHELL;
use crate::window::MAIN;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow, Window};

/// Who shows the offers. On Linux it is a screen of the app: window managers
/// there do as they like with a window over another one.
const HOST: &str = if cfg!(target_os = "linux") { SHELL } else { PICKER };
pub const PICKER: &str = "picker";

fn place(window: &WebviewWindow, main: &Window) -> tauri::Result<()> {
    window.set_position(main.inner_position()?)?;
    window.set_size(main.inner_size()?)
}

fn publish(app: &AppHandle) -> tauri::Result<()> {
    app.emit_to(HOST, "offers", app.state::<AppState>().picker.offers())
}

/// The window shows once it has something to show. Not from the main thread.
pub fn open(app: &AppHandle) -> tauri::Result<()> {
    #[cfg(target_os = "linux")]
    app.state::<AppState>().views().set_asking(true);
    #[cfg(not(target_os = "linux"))]
    floating::window(app, PICKER, None)?;

    // a new window asks for them instead
    publish(app)
}

pub fn show(app: &AppHandle) -> tauri::Result<()> {
    let (Some(main), Some(window)) = (app.get_window(MAIN), app.get_webview_window(PICKER)) else {
        return Ok(());
    };

    if !app.state::<AppState>().picker.is_open() {
        return Ok(());
    }

    place(&window, &main)?;
    window.show()?;
    // the first size of a hidden window does not always reach the page
    place(&window, &main)?;
    window.set_focus()
}

pub fn close(app: &AppHandle) {
    let _ = publish(app);

    #[cfg(target_os = "linux")]
    app.state::<AppState>().views().set_asking(false);

    if let Some(window) = app.get_webview_window(PICKER) {
        let _ = window.hide();
    }
}

/// The main window was moved or got another size.
pub fn follow(main: &Window) {
    if let Some(window) = main.app_handle().get_webview_window(PICKER) {
        if window.is_visible().unwrap_or(false) {
            let _ = place(&window, main);
        }
    }
}
