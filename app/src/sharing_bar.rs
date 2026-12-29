//! Chromium puts a bar on the screen that says who shares it. The client shows
//! that itself and has its own button to stop, as on Windows, and there is no
//! switch for the bar. So its window is taken off before anyone sees it.

use crate::state::AppState;
use tauri::{AppHandle, Manager};
use url::Url;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, Window};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        _NET_WM_NAME,
        _NET_WM_PID,
        // only the windows of the app itself have it
        _GTK_APPLICATION_OBJECT_PATH,
        UTF8_STRING,
    }
}

/// The bar names the server, whatever its language is.
fn names_a_server(title: &str, urls: &[String]) -> bool {
    urls.iter()
        .filter_map(|url| Url::parse(url).ok())
        .any(|url| url.host_str().is_some_and(|host| title.contains(host)))
}

struct Watcher {
    connection: RustConnection,
    atoms: Atoms,
    app: AppHandle,
}

impl Watcher {
    fn read(&self, window: Window, name: Atom, kind: Atom) -> Option<Vec<u8>> {
        let property = self
            .connection
            .get_property(false, window, name, kind, 0, 256)
            .ok()?
            .reply()
            .ok()?;

        (!property.value.is_empty()).then_some(property.value)
    }

    fn is_bar(&self, window: Window) -> bool {
        let is_ours = self
            .read(window, self.atoms._NET_WM_PID, AtomEnum::CARDINAL.into())
            .is_some_and(|id| id == std::process::id().to_ne_bytes());

        if !is_ours
            || self
                .read(
                    window,
                    self.atoms._GTK_APPLICATION_OBJECT_PATH,
                    self.atoms.UTF8_STRING,
                )
                .is_some()
        {
            return false;
        }

        let Some(title) = self.read(window, self.atoms._NET_WM_NAME, self.atoms.UTF8_STRING) else {
            return false;
        };
        let urls: Vec<String> = self
            .app
            .state::<AppState>()
            .store()
            .saved()
            .servers
            .iter()
            .map(|server| server.url.clone())
            .collect();

        names_a_server(&String::from_utf8_lossy(&title), &urls)
    }

    fn check(&self, window: Window) -> Result<(), Box<dyn std::error::Error>> {
        if self.is_bar(window) {
            // window managers leave such a window alone, a tiling one would make room for it
            let unmanaged = ChangeWindowAttributesAux::new().override_redirect(1);

            self.connection.change_window_attributes(window, &unmanaged)?;
            self.connection.unmap_window(window)?;
            self.connection.flush()?;
        }

        Ok(())
    }

    fn listen_to(&self, window: Window, events: EventMask) -> Result<(), Box<dyn std::error::Error>> {
        let events = ChangeWindowAttributesAux::new().event_mask(events);

        self.connection.change_window_attributes(window, &events)?;
        self.connection.flush()?;

        Ok(())
    }

    fn watch(&self) -> Result<(), Box<dyn std::error::Error>> {
        loop {
            // of windows that are gone already come errors, which are events too
            match self.connection.wait_for_event()? {
                // its title comes later, but before it is shown
                Event::CreateNotify(event) if !event.override_redirect => {
                    self.listen_to(
                        event.window,
                        EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY,
                    )?;
                }
                Event::PropertyNotify(event) if event.atom == self.atoms._NET_WM_NAME => {
                    self.check(event.window)?;
                }
                Event::MapNotify(event) if event.event == event.window => self.check(event.window)?,
                _ => {}
            }
        }
    }
}

fn run(app: AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection.setup().roots[screen].root;
    let atoms = Atoms::new(&connection)?.reply()?;
    let watcher = Watcher {
        connection,
        atoms,
        app,
    };

    watcher.listen_to(root, EventMask::SUBSTRUCTURE_NOTIFY)?;
    watcher.watch()
}

pub fn keep_away(app: AppHandle) {
    std::thread::spawn(move || {
        if let Err(error) = run(app) {
            log::warn!("the bar of a share stays: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_bar_by_the_server() {
        let urls = [
            "https://chat.example.org".to_string(),
            "http://localhost:8301".into(),
        ];

        assert!(names_a_server("chat.example.org is sharing your screen.", &urls));
        assert!(names_a_server(
            "http://localhost:8301 is sharing a window.",
            &urls
        ));
        assert!(!names_a_server("Sharkord", &urls));
        assert!(!names_a_server("Picture in picture", &urls));
    }
}
