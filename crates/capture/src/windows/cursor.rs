//! Draws the mouse pointer, which no capture of the screen contains.

use super::canvas::Canvas;
use super::Area;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetCursorInfo, GetIconInfo, CURSORINFO, CURSOR_SHOWING, DI_NORMAL, HCURSOR, ICONINFO,
};

/// What the pointer looks like and where it is. Two equal ones draw the same.
#[derive(Clone, Copy, PartialEq)]
pub struct Cursor {
    shape: HCURSOR,
    pub position: POINT,
}

/// None while it is hidden, as in most games.
pub fn current() -> Option<Cursor> {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };

    unsafe { GetCursorInfo(&mut info) }.ok()?;

    if info.flags.0 & CURSOR_SHOWING.0 == 0 || info.hCursor.is_invalid() {
        return None;
    }

    Some(Cursor {
        shape: info.hCursor,
        position: info.ptScreenPos,
    })
}

impl Cursor {
    pub fn is_over(&self, area: &Area) -> bool {
        area.contains(&Area {
            left: self.position.x,
            top: self.position.y,
            width: 1,
            height: 1,
        })
    }

    /// `area` is the part of the desktop the canvas shows.
    pub fn draw(&self, canvas: &Canvas, area: &Area) {
        unsafe {
            let mut icon = ICONINFO::default();
            let mut hotspot = (0, 0);

            if GetIconInfo(self.shape.into(), &mut icon).is_ok() {
                hotspot = (icon.xHotspot as i32, icon.yHotspot as i32);

                // both are copies made for us
                let _ = DeleteObject(icon.hbmMask.into());

                if !icon.hbmColor.is_invalid() {
                    let _ = DeleteObject(icon.hbmColor.into());
                }
            }

            let _ = DrawIconEx(
                canvas.dc(),
                self.position.x - area.left - hotspot.0,
                self.position.y - area.top - hotspot.1,
                self.shape.into(),
                0,
                0,
                0,
                None,
                DI_NORMAL,
            );
        }
    }
}
