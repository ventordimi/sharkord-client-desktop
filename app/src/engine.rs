//! What differs between the two web engines: WebView2, which Windows has, and
//! Chromium, which the Linux version brings along since WebKitGTK has no calls.

use std::path::PathBuf;
use tauri::webview::{WebviewBuilder, WebviewWindowBuilder};
use tauri::{Builder, Manager, Webview};

/// WebView2 takes one set of these for each of its browser processes.
#[cfg(windows)]
const BROWSER_ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI \
     --autoplay-policy=no-user-gesture-required \
     --disable-background-timer-throttling \
     --disable-renderer-backgrounding";

#[cfg(windows)]
pub fn configure(builder: Builder, _language: Option<&str>) -> Builder {
    // it goes by the system itself
    builder.runtime(tauri_runtime_wry::Wry::default())
}

#[cfg(target_os = "linux")]
pub fn configure(builder: Builder, language: Option<&str>) -> Builder {
    // English otherwise, whatever the system says
    let locale = language.map_or_else(crate::language::of_system, str::to_string);
    let primary = locale.split('-').next().unwrap_or("en").to_string();
    let cef = tauri_runtime_cef::Cef::default()
        // its own windows, such as the one to choose a screen
        .locale(crate::language::of_pages(language))
        .accept_language_list(format!("{locale},{primary},en"))
        // the profiles of the webviews have to be below this one
        .root_cache_path(crate::paths::local().join("chromium"))
        .command_line_arg("autoplay-policy", Some("no-user-gesture-required"))
        .command_line_arg("disable-background-timer-throttling", None::<&str>)
        .command_line_arg("disable-renderer-backgrounding", None::<&str>);

    builder.runtime(cef)
}

/// A webview with a profile of its own, or the shared one, and the local
/// SOCKS5 port it goes through.
pub fn profile<M: Manager<tauri::DynRuntime>>(
    builder: WebviewBuilder<tauri::DynRuntime>,
    folder: PathBuf,
    relay_port: Option<u16>,
    _manager: &M,
) -> WebviewBuilder<tauri::DynRuntime> {
    #[cfg(windows)]
    {
        let builder = builder.data_directory(folder);
        let arguments = match relay_port {
            // calls would go around the proxy by UDP
            Some(port) => format!(
                "{BROWSER_ARGUMENTS} --proxy-server=socks5://127.0.0.1:{port} \
                 --force-webrtc-ip-handling-policy=disable_non_proxied_udp"
            ),
            None => BROWSER_ARGUMENTS.to_string(),
        };

        builder.additional_browser_args(&arguments)
    }

    // only a proxy needs a profile of its own here. the shared one is where
    // Chromium keeps the app's own files, a folder naming it breaks those
    #[cfg(not(windows))]
    match relay_port.and_then(|port| format!("socks5://127.0.0.1:{port}").parse().ok()) {
        Some(proxy) => builder.data_directory(folder).proxy_url(proxy),
        None => builder,
    }
}

/// The same for the small windows of the app, which have no proxy.
pub fn window_profile<'a, M: Manager<tauri::DynRuntime>>(
    builder: WebviewWindowBuilder<'a, tauri::DynRuntime, M>,
    folder: PathBuf,
) -> WebviewWindowBuilder<'a, tauri::DynRuntime, M> {
    #[cfg(windows)]
    let builder = builder
        .data_directory(folder)
        .additional_browser_args(BROWSER_ARGUMENTS);
    #[cfg(not(windows))]
    let _ = folder;

    builder
}

#[cfg(windows)]
fn with_core(
    webview: &Webview,
    what: &'static str,
    use_it: impl FnOnce(webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2) -> windows::core::Result<()>
        + Send
        + 'static,
) {
    let result = webview.with_webview(move |webview| {
        let Some(webview) = webview.downcast_ref::<tauri_runtime_wry::Webview>() else {
            return;
        };

        if let Err(error) = unsafe { webview.controller().CoreWebView2() }.and_then(use_it) {
            log::error!("{what}: {error}");
        }
    });

    if let Err(error) = result {
        log::error!("{what}: {error}");
    }
}

/// Sharkord has menus of its own. The scripts do the same for a page, this
/// covers the frames in it.
pub fn hide_browser_menu(webview: &Webview) {
    #[cfg(windows)]
    with_core(webview, "the browser's menu stays", |core| unsafe {
        core.Settings()?.SetAreDefaultContextMenusEnabled(false)
    });
    #[cfg(not(windows))]
    let _ = webview;
}

/// Tells the capture which browser process plays the sound of the pages.
pub fn keep_out_of_shares(webview: &Webview) {
    #[cfg(windows)]
    with_core(webview, "the browser process is unknown", |core| unsafe {
        let mut id = 0;

        core.BrowserProcessId(&mut id)?;
        sharkord_capture::add_own_process(id);

        Ok(())
    });
    #[cfg(not(windows))]
    let _ = webview;
}

/// Keeps the calls of a page behind a proxy from going around it by UDP. On
/// Windows the browser's arguments do that.
pub fn keep_behind_proxy(webview: &Webview) {
    #[cfg(target_os = "linux")]
    {
        use cef::{ImplBrowser, ImplBrowserHost, ImplPreferenceManager, ImplValue};

        let result = webview.with_webview(|webview| {
            let Some(webview) = webview.downcast_ref::<tauri_runtime_cef::Webview>() else {
                return;
            };
            let context = webview.browser().host().and_then(|host| host.request_context());
            let (Some(context), Some(mut value)) = (context, cef::value_create()) else {
                return log::error!("calls can go around the proxy");
            };

            value.set_string(Some(&"disable_non_proxied_udp".into()));

            let name = "webrtc.ip_handling_policy".into();

            if context.set_preference(Some(&name), Some(&mut value), None) == 0 {
                log::error!("calls can go around the proxy");
            }
        });

        if let Err(error) = result {
            log::error!("calls can go around the proxy: {error}");
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = webview;
}

/// What the items of the menu for text do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Cut,
    Copy,
    Paste,
    SelectAll,
}

/// As if the user had pressed the keys for it: the page gets what it always
/// does, pictures from the clipboard too, and no right to read it by itself.
pub fn edit(webview: &Webview, edit: Edit) {
    #[cfg(windows)]
    with_core(webview, "could not edit the text", move |core| unsafe {
        use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
        use windows::core::{w, HSTRING};

        let command = match edit {
            Edit::Cut => "cut",
            Edit::Copy => "copy",
            Edit::Paste => "paste",
            Edit::SelectAll => "selectAll",
        };
        let input = serde_json::json!({ "type": "rawKeyDown", "commands": [command] });

        core.CallDevToolsProtocolMethod(
            w!("Input.dispatchKeyEvent"),
            &HSTRING::from(input.to_string()),
            &CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|result, _| {
                if let Err(error) = result {
                    log::error!("could not edit the text: {error}");
                }

                Ok(())
            })),
        )
    });
    #[cfg(target_os = "linux")]
    {
        use cef::{ImplBrowser, ImplFrame};

        let result = webview.with_webview(move |webview| {
            let frame = webview
                .downcast_ref::<tauri_runtime_cef::Webview>()
                .and_then(|webview| webview.browser().focused_frame());

            if let Some(frame) = frame {
                match edit {
                    Edit::Cut => frame.cut(),
                    Edit::Copy => frame.copy(),
                    Edit::Paste => frame.paste(),
                    Edit::SelectAll => frame.select_all(),
                }
            }
        });

        if let Err(error) = result {
            log::error!("could not edit the text: {error}");
        }
    }
}

/// Pages in the background give back what memory they can.
pub fn set_seen(webview: &Webview, is_seen: bool) {
    #[cfg(windows)]
    with_core(
        webview,
        "the memory of a page stays as it is",
        move |core| unsafe {
            use webview2_com::Microsoft::Web::WebView2::Win32::{
                ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
            };
            use windows::core::Interface;

            // older versions of WebView2 do without
            if let Ok(core) = core.cast::<ICoreWebView2_19>() {
                core.SetMemoryUsageTargetLevel(if is_seen {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                })?;
            }

            Ok(())
        },
    );
    #[cfg(not(windows))]
    let _ = (webview, is_seen);
}
