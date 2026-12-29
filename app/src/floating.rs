//! Small windows that lie on the main one: the menus and the picker.
//!
//! Tiling window managers such as GlazeWM and komorebi arrange every window
//! that looks like one of a program. These have no title bar, belong to the
//! main window and are tool windows, which is how menus are told apart.

use crate::engine;
use crate::language;
use crate::paths;
use crate::state::AppState;
use crate::window::MAIN;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// Hidden until it is shown. It is kept for the next time, not from the main thread.
pub fn window(
    app: &AppHandle,
    label: &str,
    // another window was clicked, only Windows tells
    on_leave: Option<fn(&AppHandle)>,
) -> tauri::Result<WebviewWindow> {
    build(app, label, on_leave, false)
}

/// One that lies on all windows, also while the main one is away, and leaves the keyboard
/// to whoever has it.
pub fn free_window(app: &AppHandle, label: &str) -> tauri::Result<WebviewWindow> {
    build(app, label, None, true)
}

fn build(
    app: &AppHandle,
    label: &str,
    on_leave: Option<fn(&AppHandle)>,
    is_free: bool,
) -> tauri::Result<WebviewWindow> {
    if let Some(window) = app.get_webview_window(label) {
        return Ok(window);
    }

    let chosen = app.state::<AppState>().store().saved().settings.language.clone();
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .initialization_script(language::script(chosen.as_deref()))
        // a title would only be seen where it should not
        .title("")
        .transparent(true)
        .decorations(false)
        .shadow(false)
        .resizable(false)
        .skip_taskbar(true)
        .visible(false)
        .focused(false)
        .focusable(!is_free)
        .always_on_top(is_free)
        .inner_size(200.0, 100.0);

    let builder = engine::window_profile(builder, paths::local());

    // stays above it and goes away with it when it is minimized
    #[cfg(windows)]
    let builder = match app.get_window(MAIN).filter(|_| !is_free) {
        Some(main) => builder.owner_raw(main.hwnd()?),
        None => builder,
    };
    #[cfg(not(windows))]
    let _ = MAIN;

    let window = builder.build()?;

    #[cfg(windows)]
    {
        let handle = window.hwnd()?.0 as isize;
        let app = app.clone();

        window.run_on_main_thread(move || {
            let left = on_leave.map(|on_leave| {
                Box::new(move || {
                    let app = app.clone();

                    // not from inside the message
                    tauri::async_runtime::spawn(async move { on_leave(&app) });
                }) as Box<dyn Fn()>
            });

            style::keep(handle, left);
        })?;
    }
    #[cfg(not(windows))]
    let _ = on_leave;
    #[cfg(target_os = "linux")]
    {
        let menu = window.clone();

        window.run_on_main_thread(move || {
            if let Err(error) = keep_from_manager(&menu) {
                log::warn!("a menu is left to the window manager: {error}");
            }
        })?;
    }

    Ok(window)
}

/// Who had the keyboard before [`take_keyboard`].
static BEFORE: std::sync::Mutex<Option<usize>> = std::sync::Mutex::new(None);

fn before() -> std::sync::MutexGuard<'static, Option<usize>> {
    BEFORE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// For a [`free_window`], until [`return_keyboard`].
#[cfg(windows)]
pub fn take_keyboard(window: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    *before() = Some(unsafe { GetForegroundWindow() }.0 as usize);

    let _ = window.set_focusable(true);
    let _ = window.set_focus();
}

#[cfg(windows)]
pub fn return_keyboard(window: &WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, SetForegroundWindow};

    let previous = before().take();

    // the user may have gone somewhere else meanwhile
    if let (Some(previous), Ok(own)) = (previous, window.hwnd()) {
        unsafe {
            if GetForegroundWindow() == own {
                let _ = SetForegroundWindow(HWND(previous as _));
            }
        }
    }

    let _ = window.set_focusable(false);
}

#[cfg(target_os = "linux")]
pub fn take_keyboard(window: &WebviewWindow) {
    if let Err(error) = focus_page(window) {
        log::warn!("no keyboard for the notifications: {error}");
    }
}

/// The page is a window two levels below, and nobody else hands it the keyboard.
#[cfg(target_os = "linux")]
fn focus_page(window: &WebviewWindow) -> Result<(), Box<dyn std::error::Error>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, InputFocus};

    let (connection, _) = x11rb::connect(None)?;
    let mut page = id_of(window)?;

    *before() = Some(connection.get_input_focus()?.reply()?.focus as usize);

    for _ in 0..2 {
        let mut largest = None;

        for child in connection.query_tree(page)?.reply()?.children {
            let area = connection.get_geometry(child)?.reply()?;
            let area = u32::from(area.width) * u32::from(area.height);

            largest = largest.max(Some((area, child)));
        }

        page = largest.map_or(page, |(_, child)| child);
    }

    connection
        .set_input_focus(InputFocus::PARENT, page, x11rb::CURRENT_TIME)?
        .check()?;

    Ok(connection.flush()?)
}

#[cfg(target_os = "linux")]
pub fn return_keyboard(_: &WebviewWindow) {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, InputFocus};

    let Some(previous) = before().take() else {
        return;
    };

    // it may be gone, there is nothing to be done about that
    if let Ok((connection, _)) = x11rb::connect(None) {
        let _ = connection.set_input_focus(InputFocus::PARENT, previous as u32, x11rb::CURRENT_TIME);
        let _ = connection.flush();
    }
}

#[cfg(target_os = "linux")]
fn id_of(window: &WebviewWindow) -> Result<u32, Box<dyn std::error::Error>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    match window.window_handle()?.as_raw() {
        RawWindowHandle::Xlib(handle) => Ok(u32::try_from(handle.window)?),
        _ => Err("not a window of X11".into()),
    }
}

/// Window managers place and size what they manage as they see fit, tiling ones
/// above all. Menus are not managed.
#[cfg(target_os = "linux")]
fn keep_from_manager(window: &WebviewWindow) -> Result<(), Box<dyn std::error::Error>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt};

    let (connection, _) = x11rb::connect(None)?;
    let unmanaged = ChangeWindowAttributesAux::new().override_redirect(1);

    connection
        .change_window_attributes(id_of(window)?, &unmanaged)?
        .check()?;
    connection.flush()?;

    Ok(())
}

#[cfg(windows)]
mod style {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, GWL_STYLE, STYLESTRUCT, WA_INACTIVE, WM_ACTIVATE,
        WM_NCACTIVATE, WM_NCDESTROY, WM_NCPAINT, WM_STYLECHANGING, WS_CAPTION, WS_EX_APPWINDOW,
        WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
        WS_THICKFRAME,
    };

    const ID: usize = 1;
    /// WM_NCUAHDRAWCAPTION and WM_NCUAHDRAWFRAME, which no header has.
    const DRAW_CAPTION: u32 = 0xae;
    const DRAW_FRAME: u32 = 0xaf;

    /// The window library writes the style of a usual window each time it
    /// shows one, so it is corrected on the way.
    unsafe extern "system" fn correct(
        window: HWND,
        message: u32,
        wide: WPARAM,
        long: LPARAM,
        _: usize,
        left: usize,
    ) -> LRESULT {
        let left = left as *mut Box<dyn Fn()>;

        match message {
            // the focus inside the page is not told reliably, this is
            WM_ACTIVATE if wide.0 as u16 == WA_INACTIVE as u16 && !left.is_null() => (*left)(),
            WM_NCDESTROY if !left.is_null() => drop(Box::from_raw(left)),
            // the whole window is the page. without a title bar Windows draws
            // an old one over it, the last two are how themes ask for that
            WM_NCPAINT | DRAW_CAPTION | DRAW_FRAME => return LRESULT(0),
            // the library learns of the focus here, -1 is not to draw anything
            WM_NCACTIVATE => return DefSubclassProc(window, message, wide, LPARAM(-1)),
            _ => {}
        }

        if message == WM_STYLECHANGING {
            let change = &mut *(long.0 as *mut STYLESTRUCT);

            // the index is negative, it comes in the lower half only
            if wide.0 as i32 == GWL_STYLE.0 {
                change.styleNew &=
                    !(WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0;
                change.styleNew |= WS_POPUP.0;
            } else if wide.0 as i32 == GWL_EXSTYLE.0 {
                change.styleNew &= !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE).0;
                change.styleNew |= WS_EX_TOOLWINDOW.0;
            }
        }

        DefSubclassProc(window, message, wide, long)
    }

    /// On the thread of the window, before it is shown.
    pub fn keep(window: isize, left: Option<Box<dyn Fn()>>) {
        let window = HWND(window as _);
        let left = left.map_or(0, |left| Box::into_raw(Box::new(left)) as usize);

        unsafe {
            if !SetWindowSubclass(window, Some(correct), ID, left).as_bool() {
                log::warn!("a menu keeps the style of a usual window");

                return;
            }

            // written as they are, to be corrected
            for index in [GWL_STYLE, GWL_EXSTYLE] {
                SetWindowLongPtrW(window, index, GetWindowLongPtrW(window, index));
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, SendMessageW, SetWindowLongW, WINDOW_EX_STYLE, WINDOW_STYLE, WS_EX_TOPMOST,
            WS_OVERLAPPEDWINDOW,
        };

        #[test]
        fn never_looks_like_a_usual_window() {
            let window = unsafe {
                CreateWindowExW(
                    WS_EX_APPWINDOW,
                    w!("STATIC"),
                    w!("x"),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    10,
                    10,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .unwrap();
            let check = || unsafe {
                let style = WINDOW_STYLE(GetWindowLongPtrW(window, GWL_STYLE) as u32);
                let extended = WINDOW_EX_STYLE(GetWindowLongPtrW(window, GWL_EXSTYLE) as u32);

                assert_eq!((style & WS_CAPTION).0, 0);
                assert!(style.contains(WS_POPUP));
                assert!(extended.contains(WS_EX_TOOLWINDOW));
                assert!(!extended.contains(WS_EX_APPWINDOW));
                assert!(!extended.contains(WS_EX_WINDOWEDGE));

                extended
            };

            let left = std::rc::Rc::new(std::cell::Cell::new(0));
            let count = left.clone();

            keep(
                window.0 as isize,
                Some(Box::new(move || count.set(count.get() + 1))),
            );
            check();

            unsafe {
                SendMessageW(window, WM_ACTIVATE, Some(WPARAM(1)), None);
                SendMessageW(window, WM_ACTIVATE, Some(WPARAM(WA_INACTIVE as usize)), None);
            }
            assert_eq!(left.get(), 1);

            // what the library does when it shows one
            unsafe {
                SetWindowLongW(window, GWL_STYLE, WS_OVERLAPPEDWINDOW.0 as i32);
                SetWindowLongW(
                    window,
                    GWL_EXSTYLE,
                    (WS_EX_WINDOWEDGE | WS_EX_TOPMOST | WS_EX_APPWINDOW).0 as i32,
                );
            }
            check();
        }
    }
}
