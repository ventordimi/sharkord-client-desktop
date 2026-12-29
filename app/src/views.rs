//! Places the webviews: the server rail on the left, the open server right of
//! it. The rail's webview also holds the app's own screens and covers the
//! window while one is open.

use crate::engine;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use tauri::{LogicalPosition, LogicalSize, Rect, Webview, Window};

pub const SHELL: &str = "shell";
pub const RAIL_WIDTH: f64 = 72.0;
/// The rail and the list of conversations, as in `ui/src/messages/index.jsx`.
const MESSAGES_WIDTH: f64 = RAIL_WIDTH + 288.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Screen {
    #[default]
    None,
    AddServer,
    /// How the open server is reached.
    Connection,
    Settings,
    /// The conversations of all servers, next to one of them.
    Messages,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Column {
    pub left: f64,
    pub width: f64,
}

/// The width of the app's own webview and the place of the page, if it is seen.
pub fn arrange(
    window_width: f64,
    rail_hidden: bool,
    screen: Screen,
    has_page: bool,
) -> (Column, Option<Column>) {
    if !matches!(screen, Screen::None | Screen::Messages) || !has_page {
        let everything = Column {
            left: 0.0,
            width: window_width,
        };

        return (everything, None);
    }

    let rail = match (screen, rail_hidden) {
        (Screen::Messages, _) => MESSAGES_WIDTH.min(window_width),
        (_, true) => 0.0,
        _ => RAIL_WIDTH,
    };

    (
        Column {
            left: 0.0,
            width: rail,
        },
        Some(Column {
            left: rail,
            width: (window_width - rail).max(0.0),
        }),
    )
}

pub struct Views {
    window: Window,
    shell: Webview,
    pages: HashMap<String, Webview>,
    selected: Option<String>,
    /// The server whose conversation is open among all the messages.
    conversation: Option<String>,
    screen: Screen,
    rail_hidden: bool,
    /// A question of the app is up, over any page.
    is_asking: bool,
    /// The window is in the tray.
    is_away: bool,
    /// How many pages there were, and which one was seen, when they were told.
    told: RefCell<(usize, Option<String>)>,
}

impl Views {
    pub fn new(window: Window, shell: Webview, rail_hidden: bool, is_away: bool) -> Self {
        Views {
            window,
            shell,
            pages: HashMap::new(),
            selected: None,
            conversation: None,
            screen: Screen::None,
            rail_hidden,
            is_asking: false,
            is_away,
            told: RefCell::default(),
        }
    }

    pub fn window(&self) -> Window {
        self.window.clone()
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }

    pub fn page(&self, id: &str) -> Option<Webview> {
        self.pages.get(id).cloned()
    }

    pub fn pages_without(&self, id: Option<&str>) -> Vec<Webview> {
        self.pages
            .iter()
            .filter(|(page_id, _)| Some(page_id.as_str()) != id)
            .map(|(_, webview)| webview.clone())
            .collect()
    }

    /// Which server a page belongs to, from its webview and not its word.
    pub fn server_of(&self, label: &str) -> Option<String> {
        self.pages
            .iter()
            .find(|(_, webview)| webview.label() == label)
            .map(|(id, _)| id.clone())
    }

    pub fn insert(&mut self, id: &str, webview: Webview) {
        self.pages.insert(id.to_string(), webview);
        self.apply();
    }

    pub fn remove(&mut self, id: &str) {
        if self.conversation.as_deref() == Some(id) {
            self.conversation = None;
        }

        if let Some(webview) = self.pages.remove(id) {
            if let Err(error) = webview.close() {
                log::warn!("could not close a page: {error}");
            }
        }

        self.apply();
    }

    pub fn select(&mut self, id: Option<String>) {
        self.selected = id;
        self.apply();
    }

    pub fn set_conversation(&mut self, id: Option<String>) -> Option<String> {
        let previous = std::mem::replace(&mut self.conversation, id);

        self.apply();

        previous
    }

    pub fn conversation(&self) -> Option<&String> {
        self.conversation.as_ref()
    }

    /// The server on screen, or below a screen of the app.
    pub fn open_server(&self) -> Option<&String> {
        if self.screen == Screen::Messages && self.conversation.is_some() {
            self.conversation.as_ref()
        } else {
            self.selected.as_ref()
        }
    }

    pub fn set_screen(&mut self, screen: Screen) {
        self.screen = screen;
        self.apply();
    }

    pub fn set_rail_hidden(&mut self, hidden: bool) {
        self.rail_hidden = hidden;
        self.apply();
    }

    #[cfg(target_os = "linux")]
    pub fn set_asking(&mut self, is_asking: bool) {
        self.is_asking = is_asking;
        self.apply();
    }

    /// In the tray no page is seen, not even the open one.
    pub fn set_away(&mut self, is_away: bool) {
        if self.is_away != is_away {
            self.is_away = is_away;
            self.apply();
        }
    }

    fn has_keyboard(&self) -> bool {
        #[cfg(target_os = "linux")]
        if crate::keyboard_focus::is_ours() {
            return true;
        }

        self.window.is_focused().unwrap_or(false)
    }

    fn size(&self) -> Option<LogicalSize<f64>> {
        let scale = self.window.scale_factor().ok()?;
        let size = self.window.inner_size().ok()?.to_logical::<f64>(scale);

        // a minimized window has none
        (size.width >= 1.0 && size.height >= 1.0).then_some(size)
    }

    /// Where everything goes, and the page to see.
    fn layout(&self, width: f64) -> (Column, Option<(&String, Column)>) {
        let open = match self.screen {
            Screen::Messages => self.conversation.as_ref(),
            _ => self.selected.as_ref(),
        }
        .filter(|id| !self.is_asking && !self.is_away && self.pages.contains_key(*id));
        let (shell, page) = arrange(width, self.rail_hidden, self.screen, open.is_some());

        (shell, open.zip(page))
    }

    /// The window has another size. While its edge is dragged this comes many
    /// times a second, so it does no more than it has to.
    pub fn fit(&self, size: LogicalSize<f64>) {
        // a minimized window has none
        if size.width < 1.0 || size.height < 1.0 {
            return;
        }

        let (shell, page) = self.layout(size.width);

        if let Some((id, column)) = page {
            if let Some(webview) = self.pages.get(id) {
                place(webview, column, size.height);
            }
        }

        place(&self.shell, shell, size.height);
    }

    /// Hidden pages keep running, a call in one goes on.
    pub fn apply(&self) {
        let Some(size) = self.size() else {
            return;
        };
        let (shell, page) = self.layout(size.width);

        for (id, webview) in &self.pages {
            match page.filter(|(open, _)| *open == id) {
                Some((_, column)) => {
                    place(webview, column, size.height);
                    let _ = webview.show();
                }
                None => {
                    let _ = webview.hide();
                }
            }
        }

        place(&self.shell, shell, size.height);

        let now = (self.pages.len(), page.map(|(id, _)| id.clone()));

        if self.told.replace(now.clone()) != now {
            for (id, webview) in &self.pages {
                engine::set_seen(webview, now.1.as_ref() == Some(id));
            }
        }

        let focused = match page {
            Some((id, _)) => self.pages.get(id),
            None => Some(&self.shell),
        };

        if let Some(webview) = focused.filter(|_| self.has_keyboard()) {
            let _ = webview.set_focus();
        }
    }
}

fn place(webview: &Webview, column: Column, height: f64) {
    let _ = webview.set_bounds(Rect {
        position: LogicalPosition::new(column.left, 0.0).into(),
        size: LogicalSize::new(column.width, height).into(),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(left: f64, width: f64) -> Column {
        Column { left, width }
    }

    #[test]
    fn the_page_sits_next_to_the_rail() {
        assert_eq!(
            arrange(1000.0, false, Screen::None, true),
            (column(0.0, 72.0), Some(column(72.0, 928.0)))
        );
        assert_eq!(
            arrange(1000.0, true, Screen::None, true),
            (column(0.0, 0.0), Some(column(0.0, 1000.0)))
        );
    }

    #[test]
    fn a_conversation_sits_next_to_the_list() {
        for rail_hidden in [true, false] {
            assert_eq!(
                arrange(1000.0, rail_hidden, Screen::Messages, true),
                (column(0.0, 360.0), Some(column(360.0, 640.0)))
            );
        }
    }

    #[test]
    fn a_screen_covers_the_window() {
        let covered = (column(0.0, 1000.0), None);

        assert_eq!(arrange(1000.0, false, Screen::Settings, true), covered);
        assert_eq!(arrange(1000.0, false, Screen::Messages, false), covered);
        assert_eq!(arrange(1000.0, true, Screen::None, false), covered);
    }
}
