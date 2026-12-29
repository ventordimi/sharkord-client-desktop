mod audio;
mod canvas;
mod cursor;
mod duplication;
mod grabber;
mod sources;
mod video;
mod window;

pub use audio::{add_own_process, program_of, start as start_audio};
pub use sources::list as list_sources;
pub use video::start as start_video;

use ::windows::Win32::Foundation::RECT;

/// A rectangle in physical pixels of the whole desktop.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    pub fn right(&self) -> i32 {
        self.left + self.width
    }

    pub fn bottom(&self) -> i32 {
        self.top + self.height
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub fn contains(&self, other: &Area) -> bool {
        other.left >= self.left
            && other.top >= self.top
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    pub fn overlaps(&self, other: &Area) -> bool {
        self.left < other.right()
            && other.left < self.right()
            && self.top < other.bottom()
            && other.top < self.bottom()
    }
}

impl From<RECT> for Area {
    fn from(rect: RECT) -> Self {
        Area {
            left: rect.left,
            top: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
        }
    }
}
