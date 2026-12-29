//! Notifications that lead back to the message when clicked.

use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

#[cfg(windows)]
pub const APP_ID: &str = "com.sharkord.clientdesktop";

/// Windows only shows notifications of programs it knows by name.
pub fn register() {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

        let result = windows_registry::CURRENT_USER
            .create(format!("Software\\Classes\\AppUserModelId\\{APP_ID}"))
            .and_then(|key| key.set_string("DisplayName", "Sharkord"));

        if let Err(error) = result {
            log::warn!("could not register for notifications: {error}");
        }

        let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(&windows::core::HSTRING::from(APP_ID)) };
    }
}

/// The notification of a message was clicked.
pub fn open(app: AppHandle, server_id: String, target: Value) {
    tauri::async_runtime::spawn(async move {
        crate::window::show(&app);
        crate::servers::select(&app, &server_id).await;

        if !target.is_null() {
            crate::pages::send(&app, &server_id, "notification-click", &target);
        }
    });
}

/// The same for one of a plugin.
pub async fn open_in_app(app: &AppHandle, plugin: &str, target: &Value) {
    crate::window::show(app);
    crate::servers::show_screen(app, crate::views::Screen::Messages).await;
    let _ = app.emit_to(
        crate::views::SHELL,
        "plugin-open",
        serde_json::json!({ "plugin": plugin, "target": target }),
    );
}

/// A server can not flood the desktop, five in ten seconds are enough.
pub fn may_show(server_id: &str) -> bool {
    static SHOWN: Mutex<Vec<(String, Instant)>> = Mutex::new(Vec::new());
    let mut shown = SHOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    shown.retain(|(_, at)| at.elapsed() < Duration::from_secs(10));

    if shown.iter().filter(|(id, _)| id == server_id).count() >= 5 {
        return false;
    }

    shown.push((server_id.to_string(), Instant::now()));

    true
}

#[cfg(windows)]
pub fn show(title: &str, body: &str, on_click: impl FnOnce() + Send + 'static) {
    use tauri_winrt_notification::Toast;

    // it may come more than once
    let on_click = Mutex::new(Some(on_click));
    let result = Toast::new(APP_ID)
        .title(title)
        .text1(body)
        // the client plays its own sound
        .sound(None)
        .on_activated(move |_| {
            let on_click = on_click
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();

            if let Some(on_click) = on_click {
                on_click();
            }

            Ok(())
        })
        .show();

    if let Err(error) = result {
        log::warn!("could not show a notification: {error}");
    }
}

#[cfg(target_os = "linux")]
pub fn show(title: &str, body: &str, on_click: impl FnOnce() + Send + 'static) {
    use notify_rust::{Hint, Notification};

    // desktops read markup in the text, what people wrote is none
    let body = body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let shown = Notification::new()
        .appname("Sharkord")
        .summary(title)
        .body(&body)
        .icon("sharkord")
        // the click on the notification itself
        .action("default", "Sharkord")
        .hint(Hint::SuppressSound(true))
        .show();

    match shown {
        // waits until it is clicked or gone
        Ok(handle) => {
            std::thread::spawn(move || {
                handle.wait_for_action(|action| {
                    if action == "default" {
                        on_click();
                    }
                });
            });
        }
        Err(error) => log::warn!("could not show a notification: {error}"),
    }
}
