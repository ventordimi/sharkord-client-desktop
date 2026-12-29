//! Takes the pictures of one share, the best way that currently works.
//!
//! - A screen comes from desktop duplication, or from GDI where the system
//!   does not offer that (remote sessions, turned monitors).
//! - A window is cut out of its screen while nothing covers it, which is fast
//!   and works for games. Covered, it draws itself through PrintWindow.

use super::canvas::Canvas;
use super::cursor::{self, Cursor};
use super::duplication::Duplication;
use super::{window, Area};
use crate::share::{SourceKind, Subject};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::HMONITOR;

/// How long to stay with GDI after desktop duplication failed.
const REOPEN_AFTER: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub enum Grab {
    Changed,
    Same,
    /// The window was closed or the monitor unplugged.
    Gone,
}

struct Screen {
    monitor: HMONITOR,
    duplication: Option<Duplication>,
    failed_at: Option<Instant>,
}

impl Screen {
    fn new(monitor: HMONITOR) -> Self {
        Screen {
            monitor,
            duplication: None,
            failed_at: None,
        }
    }

    /// Draws a part of the desktop. None says it did not change since the
    /// last call, for which only desktop duplication knows.
    fn draw(&mut self, area: &Area, canvas: &mut Canvas, is_needed: bool) -> Result<bool, String> {
        match self.duplicate(area, canvas, is_needed) {
            Ok(Some(is_drawn)) => return Ok(is_drawn),
            Ok(None) => {}
            Err(error) => {
                if self.failed_at.is_none() {
                    log::warn!("{error}, copying the screen through GDI for now");
                }

                self.duplication = None;
                self.failed_at = Some(Instant::now());
            }
        }

        canvas.copy_desktop(area).map(|()| true)
    }

    /// None when it can not tell yet.
    fn duplicate(
        &mut self,
        area: &Area,
        canvas: &mut Canvas,
        is_needed: bool,
    ) -> Result<Option<bool>, String> {
        if self.duplication.is_none() {
            if self.failed_at.is_some_and(|at| at.elapsed() < REOPEN_AFTER) {
                return Ok(None);
            }

            self.duplication = Some(Duplication::open(self.monitor)?);
        }

        let Some(duplication) = &mut self.duplication else {
            return Ok(None);
        };

        // the resolution changed or the monitor was moved
        if window::monitor_area(self.monitor) != Some(duplication.area()) {
            return Err("desktop duplication: the monitor changed".into());
        }

        let is_changed = duplication.update()?;

        self.failed_at = None;

        if !is_changed && !is_needed {
            return Ok(Some(false));
        }

        Ok(duplication.read(area, canvas)?.then_some(true))
    }
}

pub struct Grabber {
    subject: Subject,
    has_cursor: bool,
    canvas: Canvas,
    scratch: Canvas,
    screen: Option<Screen>,
    /// The last picture, to notice when nothing changed.
    previous: Vec<u8>,
    drawn_area: Area,
    drawn_cursor: Option<Cursor>,
    was_on_screen: bool,
}

impl Grabber {
    pub fn new(subject: Subject, has_cursor: bool) -> Result<Self, String> {
        Ok(Grabber {
            subject,
            has_cursor,
            canvas: Canvas::new(2, 2)?,
            scratch: Canvas::new(2, 2)?,
            screen: None,
            previous: Vec::new(),
            drawn_area: Area::default(),
            drawn_cursor: None,
            was_on_screen: false,
        })
    }

    pub fn canvas(&self) -> &Canvas {
        &self.canvas
    }

    pub fn grab(&mut self) -> Result<Grab, String> {
        match self.subject.kind {
            SourceKind::Screen => self.grab_screen(),
            SourceKind::Window => self.grab_window(),
        }
    }

    fn grab_screen(&mut self) -> Result<Grab, String> {
        let monitor = HMONITOR(self.subject.handle as *mut _);
        let Some(area) = window::monitor_area(monitor) else {
            return Ok(Grab::Gone);
        };
        let cursor = self.cursor_over(&area);

        self.grab_desktop(monitor, area, cursor)
    }

    fn grab_window(&mut self) -> Result<Grab, String> {
        let target = HWND(self.subject.handle as *mut _);

        if !window::exists(target) {
            return Ok(Grab::Gone);
        }

        // the last picture stays up meanwhile
        if window::is_minimized(target) || window::is_hidden(target) {
            return Ok(Grab::Same);
        }

        let Some(area) = window::visible_area(target) else {
            return Ok(Grab::Same);
        };
        let monitor = window::monitor_of(target);
        let is_on_one_monitor = window::monitor_area(monitor).is_some_and(|whole| whole.contains(&area));
        let is_on_screen =
            is_on_one_monitor && !window::is_cloaked(target) && window::is_uncovered(target, &area);
        let cursor = self
            .cursor_over(&area)
            .filter(|cursor| window::is_under(target, cursor.position));

        if is_on_screen {
            let grab = self.grab_desktop(monitor, area, cursor)?;

            // a window raised meanwhile is in the picture, it must not go out
            if window::is_uncovered(target, &area) {
                return Ok(grab);
            }

            self.was_on_screen = false;

            return Ok(Grab::Same);
        }

        if window::is_hung(target) {
            return Ok(Grab::Same);
        }

        window::print(target, &area, &mut self.scratch, &mut self.canvas)?;

        self.was_on_screen = false;

        // some games draw nothing when asked to, their last picture beats a black one
        let is_blank = self.canvas.pixels().iter().all(|byte| *byte == 0);

        if is_blank && !self.previous.is_empty() {
            return Ok(Grab::Same);
        }

        Ok(self.finish(area, cursor))
    }

    fn cursor_over(&self, area: &Area) -> Option<Cursor> {
        if !self.has_cursor {
            return None;
        }

        cursor::current().filter(|cursor| cursor.is_over(area))
    }

    fn grab_desktop(
        &mut self,
        monitor: HMONITOR,
        area: Area,
        cursor: Option<Cursor>,
    ) -> Result<Grab, String> {
        if self
            .screen
            .as_ref()
            .is_none_or(|screen| screen.monitor != monitor)
        {
            self.screen = Some(Screen::new(monitor));
        }

        let is_needed = !self.was_on_screen || area != self.drawn_area || cursor != self.drawn_cursor;

        self.was_on_screen = true;

        let Some(screen) = &mut self.screen else {
            return Ok(Grab::Same);
        };

        if !screen.draw(&area, &mut self.canvas, is_needed)? {
            return Ok(Grab::Same);
        }

        Ok(self.finish(area, cursor))
    }

    fn finish(&mut self, area: Area, cursor: Option<Cursor>) -> Grab {
        if let Some(cursor) = &cursor {
            cursor.draw(&self.canvas, &area);
        }

        let is_resized = (area.width, area.height) != (self.drawn_area.width, self.drawn_area.height);

        self.drawn_area = area;
        self.drawn_cursor = cursor;

        let pixels = self.canvas.pixels();

        if !is_resized && self.previous == pixels {
            return Grab::Same;
        }

        self.previous.clear();
        self.previous.extend_from_slice(pixels);

        Grab::Changed
    }
}
