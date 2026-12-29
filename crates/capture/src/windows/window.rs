//! Everything asked about other programs' windows.

use super::canvas::Canvas;
use super::Area;
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::{
    GetCurrentObject, GetMonitorInfoW, GetObjectW, GetWindowDC, MonitorFromWindow, ReleaseDC, BITMAP,
    HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST, OBJ_BITMAP,
};
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsHungAppWindow, IsIconic, IsWindow, IsWindowVisible, WindowFromPoint, GA_ROOT, GWL_EXSTYLE,
    WS_EX_LAYERED, WS_EX_TRANSPARENT,
};

/// Asks for windows drawn by the graphics card as well, since Windows 8.1.
const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

pub fn exists(window: HWND) -> bool {
    unsafe { IsWindow(Some(window)).as_bool() }
}

/// Such as one that went to the tray. The screen shows others in its place.
pub fn is_hidden(window: HWND) -> bool {
    !unsafe { IsWindowVisible(window) }.as_bool()
}

pub fn is_minimized(window: HWND) -> bool {
    unsafe { IsIconic(window).as_bool() }
}

/// Windows waits for a window to draw itself, a frozen one would hold us up.
pub fn is_hung(window: HWND) -> bool {
    unsafe { IsHungAppWindow(window).as_bool() }
}

/// Hidden by the system, such as on another virtual desktop.
pub fn is_cloaked(window: HWND) -> bool {
    let mut cloaked = 0u32;

    unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
    }
}

pub fn title(window: HWND) -> String {
    let mut buffer = [0u16; 256];
    let length = unsafe { GetWindowTextW(window, &mut buffer) };

    String::from_utf16_lossy(&buffer[..length.max(0) as usize])
}

pub fn process_id(window: HWND) -> u32 {
    let mut id = 0;

    unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };

    id
}

/// With the invisible border Windows 10 keeps around for resizing.
fn full_area(window: HWND) -> Option<Area> {
    let mut rect = RECT::default();

    unsafe { GetWindowRect(window, &mut rect) }.ok()?;

    Some(rect.into())
}

/// What the user sees as the window.
pub fn visible_area(window: HWND) -> Option<Area> {
    let mut rect = RECT::default();
    let result = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut rect as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
    };
    let area = Area::from(rect);

    if result.is_ok() && !area.is_empty() {
        return Some(area);
    }

    full_area(window).filter(|area| !area.is_empty())
}

pub fn monitor_of(window: HWND) -> HMONITOR {
    unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }
}

pub fn monitor_area(monitor: HMONITOR) -> Option<Area> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };

    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then(|| info.rcMonitor.into())
}

/// All top level windows, the topmost first.
pub fn all() -> Vec<HWND> {
    unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> BOOL {
        let list = &mut *(list.0 as *mut Vec<HWND>);

        list.push(window);

        true.into()
    }

    let mut list: Vec<HWND> = Vec::new();

    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut Vec<HWND> as isize));
    }

    list
}

/// Whether the screen shows nothing else where this window is. Its own menus
/// and dialogs count as something else, so nothing slips into the share.
pub fn is_uncovered(window: HWND, area: &Area) -> bool {
    for other in all() {
        if other == window {
            // behind a window that is see-through the others show
            let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32;

            return style & WS_EX_LAYERED.0 == 0;
        }

        let is_shown =
            unsafe { IsWindowVisible(other).as_bool() } && !is_minimized(other) && !is_cloaked(other);

        if !is_shown {
            continue;
        }

        let style = unsafe { GetWindowLongPtrW(other, GWL_EXSTYLE) } as u32;
        let click_through = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;

        // overlays such as those of graphics drivers span the screen all the time and are
        // see-through, treating them as covers would rule the fast way out for good
        let is_overlay = style & click_through == click_through;

        if !is_overlay && visible_area(other).is_some_and(|other_area| other_area.overlaps(area)) {
            return false;
        }
    }

    false
}

pub fn is_under(window: HWND, position: POINT) -> bool {
    unsafe { GetAncestor(WindowFromPoint(position), GA_ROOT) == window }
}

/// The size the window draws itself in. Programs that know nothing of display
/// scaling draw smaller than they appear, the system enlarges them.
fn drawn_size(window: HWND) -> Option<(i32, i32)> {
    unsafe {
        let dc = GetWindowDC(Some(window));
        let mut bitmap = BITMAP::default();
        let size = GetObjectW(
            GetCurrentObject(dc, OBJ_BITMAP),
            size_of::<BITMAP>() as i32,
            Some((&mut bitmap as *mut BITMAP).cast()),
        );

        ReleaseDC(Some(window), dc);

        (size != 0 && bitmap.bmWidth > 1 && bitmap.bmHeight > 1).then_some((bitmap.bmWidth, bitmap.bmHeight))
    }
}

/// Where the visible part sits in the picture the window drew.
fn drawn_part(full: &Area, visible: &Area, drawn: (i32, i32)) -> Area {
    let across = drawn.0 as f64 / full.width as f64;
    let down = drawn.1 as f64 / full.height as f64;
    let scale = |length: i32, by: f64| (length as f64 * by).round() as i32;

    Area {
        left: scale(visible.left - full.left, across),
        top: scale(visible.top - full.top, down),
        width: scale(visible.width, across).max(1),
        height: scale(visible.height, down).max(1),
    }
}

/// Has the window draw itself, also while it is covered. `scratch` holds the
/// window with its invisible border.
pub fn print(window: HWND, visible: &Area, scratch: &mut Canvas, canvas: &mut Canvas) -> Result<(), String> {
    let full = full_area(window)
        .filter(|area| !area.is_empty())
        .ok_or("the window has no area")?;
    // the system never shrinks a window, anything larger is the bitmap of the whole desktop
    let drawn = drawn_size(window)
        .filter(|(width, height)| *width < full.width && *height < full.height)
        .unwrap_or((full.width, full.height));

    scratch.resize(drawn.0, drawn.1)?;

    if !unsafe { PrintWindow(window, scratch.dc(), PW_RENDERFULLCONTENT) }.as_bool() {
        return Err("the window did not draw itself".into());
    }

    canvas.stretch_part(
        scratch,
        &drawn_part(&full, visible, drawn),
        visible.width,
        visible.height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_visible_part_of_a_window_drawn_smaller() {
        // 150 % scaling, 9 pixels of invisible border left, right and below
        let full = Area {
            left: 91,
            top: 100,
            width: 1218,
            height: 909,
        };
        let visible = Area {
            left: 100,
            top: 100,
            width: 1200,
            height: 900,
        };

        assert_eq!(
            drawn_part(&full, &visible, (812, 606)),
            Area {
                left: 6,
                top: 0,
                width: 800,
                height: 600
            }
        );
        assert_eq!(
            drawn_part(&full, &visible, (1218, 909)),
            Area {
                left: 9,
                top: 0,
                width: 1200,
                height: 900
            }
        );
    }
}
