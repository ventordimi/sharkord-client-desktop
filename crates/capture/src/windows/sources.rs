//! What the user can pick: every monitor and every ordinary window.

use super::canvas::Canvas;
use super::{window, Area};
use crate::share::{Source, SourceKind, Subject};
use jpeg_encoder::{ColorType, Encoder};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindow, GetWindowLongPtrW, IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

const THUMBNAIL_WIDTH: usize = 320;
const THUMBNAIL_HEIGHT: usize = 180;
const JPEG_QUALITY: u8 = 75;

fn monitors() -> Vec<HMONITOR> {
    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        let list = &mut *(list.0 as *mut Vec<HMONITOR>);

        list.push(monitor);

        true.into()
    }

    let mut list: Vec<HMONITOR> = Vec::new();

    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut list as *mut Vec<HMONITOR> as isize),
        );
    }

    list
}

/// The windows the taskbar shows, without the ones of this app.
fn is_ordinary(candidate: HWND) -> bool {
    let style = unsafe { GetWindowLongPtrW(candidate, GWL_EXSTYLE) } as u32;
    let is_owned = unsafe { GetWindow(candidate, GW_OWNER) }.is_ok_and(|owner| !owner.is_invalid());

    let is_visible = unsafe { IsWindowVisible(candidate) }.as_bool();

    is_visible
        && !window::is_minimized(candidate)
        && !window::is_cloaked(candidate)
        && style & WS_EX_TOOLWINDOW.0 == 0
        && (!is_owned || style & WS_EX_APPWINDOW.0 != 0)
        && window::process_id(candidate) != std::process::id()
}

fn encode(canvas: &Canvas) -> Result<Vec<u8>, String> {
    let small = canvas.shrink(THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT)?;
    let mut jpeg = Vec::new();

    Encoder::new(&mut jpeg, JPEG_QUALITY)
        .encode(
            small.pixels(),
            small.width() as u16,
            small.height() as u16,
            ColorType::Bgra,
        )
        .map_err(|error| error.to_string())?;

    Ok(jpeg)
}

fn screen_thumbnail(area: &Area) -> Result<Vec<u8>, String> {
    let mut canvas = Canvas::new(2, 2)?;

    canvas.copy_desktop(area)?;

    encode(&canvas)
}

fn window_thumbnail(target: HWND) -> Result<Vec<u8>, String> {
    if window::is_hung(target) {
        return Err("the window does not respond".into());
    }

    let area = window::visible_area(target).ok_or("the window has no area")?;
    let mut scratch = Canvas::new(2, 2)?;
    let mut canvas = Canvas::new(2, 2)?;

    window::print(target, &area, &mut scratch, &mut canvas)?;

    encode(&canvas)
}

/// Screens first. Their title is left empty, the picker numbers them.
pub fn list() -> Vec<Source> {
    let previous = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

    let screens = monitors().into_iter().filter_map(|monitor| {
        let area = window::monitor_area(monitor)?;

        Some(Source {
            subject: Subject {
                kind: SourceKind::Screen,
                handle: monitor.0 as isize,
            },
            title: String::new(),
            thumbnail: screen_thumbnail(&area).unwrap_or_default(),
        })
    });

    let windows = window::all()
        .into_iter()
        .filter(|candidate| is_ordinary(*candidate))
        .filter_map(|candidate| {
            let title = window::title(candidate);

            if title.is_empty() {
                return None;
            }

            Some(Source {
                subject: Subject {
                    kind: SourceKind::Window,
                    handle: candidate.0 as isize,
                },
                title,
                thumbnail: window_thumbnail(candidate).unwrap_or_default(),
            })
        });

    let sources = screens.chain(windows).collect();

    unsafe { SetThreadDpiAwarenessContext(previous) };

    sources
}
