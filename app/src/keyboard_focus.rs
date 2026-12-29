//! Hands the keyboard on to the page. Chromium draws in windows inside the
//! app's one, and window managers give the keyboard to the outer one: with a
//! click, or when the user comes back to the app. There it would be lost.

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::Window;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConnectionExt, EventMask, InputFocus, MapState, NotifyDetail, NotifyMode,
    Window as Id,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::CURRENT_TIME;

/// A page that was clicked asks for the keyboard itself, it goes first.
const PATIENCE: Duration = Duration::from_millis(30);

/// Whether the user types into this app. The window library only knows it of
/// its own window, not of the pages.
static IS_OURS: AtomicBool = AtomicBool::new(false);

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

struct Watcher {
    connection: RustConnection,
    outer: Id,
    /// Next to the frame that holds the pages there is a window of the window
    /// library, which takes the keyboard for the outer one.
    frames: Vec<Id>,
    pages: Vec<Id>,
    /// The page that had the keyboard last.
    last: Option<Id>,
}

impl Watcher {
    /// Windows that are gone already are left out by the errors they give.
    fn listen_to(&self, window: Id) -> Result<()> {
        let events = EventMask::FOCUS_CHANGE | EventMask::SUBSTRUCTURE_NOTIFY;

        self.connection
            .change_window_attributes(window, &ChangeWindowAttributesAux::new().event_mask(events))?;

        Ok(())
    }

    fn children(&self, window: Id) -> Vec<Id> {
        let tree = self
            .connection
            .query_tree(window)
            .ok()
            .and_then(|tree| tree.reply().ok());

        tree.map(|tree| tree.children).unwrap_or_default()
    }

    fn find_windows(&mut self) -> Result<()> {
        let known: Vec<Id> = self.frames.iter().chain(&self.pages).copied().collect();

        self.frames = self.children(self.outer);
        self.pages = self
            .frames
            .iter()
            .flat_map(|frame| self.children(*frame))
            .collect();

        for window in self.frames.iter().chain(&self.pages) {
            if !known.contains(window) {
                self.listen_to(*window)?;
            }
        }

        self.connection.flush()?;

        Ok(())
    }

    /// The size of a window that is on screen.
    fn seen_area(&self, window: Id) -> Option<u32> {
        let attributes = self.connection.get_window_attributes(window).ok()?.reply().ok()?;
        let geometry = self.connection.get_geometry(window).ok()?.reply().ok()?;

        (attributes.map_state == MapState::VIEWABLE)
            .then(|| u32::from(geometry.width) * u32::from(geometry.height))
    }

    fn hand_on(&self) -> Result<()> {
        std::thread::sleep(PATIENCE);

        let focus = self.connection.get_input_focus()?.reply()?.focus;

        if focus != self.outer && !self.frames.contains(&focus) {
            return Ok(());
        }

        // the last one is not there any more when another server was opened,
        // and the page of a server is larger than the list of them
        let page = self
            .last
            .filter(|window| self.seen_area(*window).is_some())
            .or_else(|| {
                self.pages
                    .iter()
                    .filter_map(|window| Some((self.seen_area(*window)?, *window)))
                    .max()
                    .map(|(_, window)| window)
            });

        if let Some(page) = page {
            self.connection
                .set_input_focus(InputFocus::PARENT, page, CURRENT_TIME)?;
            self.connection.flush()?;
        }

        Ok(())
    }

    fn watch(&mut self) -> Result<()> {
        self.listen_to(self.outer)?;
        self.find_windows()?;

        loop {
            match self.connection.wait_for_event()? {
                Event::CreateNotify(_) | Event::DestroyNotify(_) | Event::ReparentNotify(_) => {
                    self.find_windows()?;
                }
                // a key of the desktop only borrows the keyboard
                Event::FocusIn(event)
                    if matches!(event.mode, NotifyMode::NORMAL | NotifyMode::WHILE_GRABBED)
                        && !matches!(event.detail, NotifyDetail::POINTER) =>
                {
                    IS_OURS.store(true, Ordering::Relaxed);

                    if self.pages.contains(&event.event) {
                        self.last = Some(event.event);
                    } else {
                        self.hand_on()?;
                    }
                }
                // it left the app and did not just go around in it
                Event::FocusOut(event)
                    if event.event == self.outer
                        && event.mode == NotifyMode::NORMAL
                        && matches!(
                            event.detail,
                            NotifyDetail::NONLINEAR
                                | NotifyDetail::NONLINEAR_VIRTUAL
                                | NotifyDetail::ANCESTOR
                                | NotifyDetail::VIRTUAL
                        ) =>
                {
                    IS_OURS.store(false, Ordering::Relaxed);
                }
                _ => {}
            }
        }
    }
}

pub fn is_ours() -> bool {
    IS_OURS.load(Ordering::Relaxed)
}

/// On the main thread, which alone may ask for the window's number.
pub fn hand_on(window: &Window) {
    let outer = match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Xlib(handle)) => handle.window as Id,
        other => return log::warn!("the keyboard stays with the window: {other:?}"),
    };

    std::thread::spawn(move || {
        let result = x11rb::connect(None)
            .map_err(Into::into)
            .and_then(|(connection, _)| {
                Watcher {
                    connection,
                    outer,
                    frames: Vec::new(),
                    pages: Vec::new(),
                    last: None,
                }
                .watch()
            });

        if let Err(error) = result {
            log::warn!("the keyboard may stay with the window: {error}");
        }
    });
}
