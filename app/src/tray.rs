//! The icon next to the clock, and its menu.
//!
//! Windows scales an icon of another size badly, small ones turn into noise.
//! So there is a picture for every scale of the screen. They are the logo without
//! its black edge, which is lost on a dark taskbar: it has the colour next to it.

use crate::language;
use crate::window;
use std::sync::Mutex;
use tauri::image::Image;
use tauri::menu::{Menu, MenuEvent, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Manager};

const TRAY: &str = "tray";
const OPEN: &str = "open";
const QUIT: &str = "quit";

/// How the icon has to be: its length, and whether the taskbar is light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    length: u32,
    is_on_light: bool,
}

#[derive(Default)]
pub struct Shown(Mutex<Option<Look>>);

#[cfg(windows)]
mod system {
    use super::Look;
    use tauri::image::Image;
    use tauri::AppHandle;

    const LENGTH: f64 = 16.0;

    /// By length.
    static ON_DARK: [Image<'_>; 7] = [
        tauri::include_image!("icons/tray/dark/16.png"),
        tauri::include_image!("icons/tray/dark/20.png"),
        tauri::include_image!("icons/tray/dark/24.png"),
        tauri::include_image!("icons/tray/dark/28.png"),
        tauri::include_image!("icons/tray/dark/32.png"),
        tauri::include_image!("icons/tray/dark/40.png"),
        tauri::include_image!("icons/tray/dark/48.png"),
    ];
    /// Darker, and closed around the white belly.
    static ON_LIGHT: [Image<'_>; 7] = [
        tauri::include_image!("icons/tray/light/16.png"),
        tauri::include_image!("icons/tray/light/20.png"),
        tauri::include_image!("icons/tray/light/24.png"),
        tauri::include_image!("icons/tray/light/28.png"),
        tauri::include_image!("icons/tray/light/32.png"),
        tauri::include_image!("icons/tray/light/40.png"),
        tauri::include_image!("icons/tray/light/48.png"),
    ];

    pub fn look(app: &AppHandle) -> Look {
        // the taskbar with the icons is on this one
        let scale = app
            .primary_monitor()
            .ok()
            .flatten()
            .map_or(1.0, |monitor| monitor.scale_factor());
        // not there, or 0, is a dark one
        let is_on_light = windows_registry::CURRENT_USER
            .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
            .and_then(|key| key.get_u32("SystemUsesLightTheme"))
            .is_ok_and(|value| value == 1);

        Look {
            length: (LENGTH * scale).round() as u32,
            is_on_light,
        }
    }

    pub fn picture(look: Look) -> Image<'static> {
        let pictures = if look.is_on_light { &ON_LIGHT } else { &ON_DARK };
        let [.., largest] = pictures;

        pictures
            .iter()
            .find(|picture| picture.width() >= look.length)
            .unwrap_or(largest)
            .clone()
    }
}

/// The panels scale it well, and nobody tells their colour: it is in between.
#[cfg(not(windows))]
mod system {
    use super::Look;
    use tauri::image::Image;
    use tauri::AppHandle;

    pub fn look(_: &AppHandle) -> Look {
        Look {
            length: 64,
            is_on_light: false,
        }
    }

    pub fn picture(_: Look) -> Image<'static> {
        tauri::include_image!("icons/tray/linux.png")
    }
}

/// The menu is the one the system draws.
fn menu(app: &AppHandle, language: Option<&str>) -> tauri::Result<Menu<tauri::DynRuntime>> {
    let (open, quit) = match language::of_app(language) {
        "ru" => ("Открыть Sharkord", "Выйти"),
        _ => ("Open Sharkord", "Quit"),
    };
    let item = |id, label| MenuItem::with_id(app, id, label, true, None::<&str>);

    Menu::with_items(app, &[&item(OPEN, open)?, &item(QUIT, quit)?])
}

pub fn create(app: &App, language: Option<&str>) -> tauri::Result<()> {
    let menu = menu(app.handle(), language)?;
    let look = system::look(app.handle());

    app.manage(Shown(Mutex::new(Some(look))));
    TrayIconBuilder::with_id(TRAY)
        .icon(system::picture(look))
        .tooltip("Sharkord")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                window::show(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

/// After something that may have changed the taskbar.
pub fn refresh(app: &AppHandle) {
    let (Some(shown), Some(tray)) = (app.try_state::<Shown>(), app.tray_by_id(TRAY)) else {
        return;
    };
    let look = system::look(app);
    let before = shown
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .replace(look);

    if before == Some(look) {
        return;
    }

    let picture: Image<'_> = system::picture(look);

    if let Err(error) = tray.set_icon(Some(picture)) {
        log::warn!("the tray keeps its icon: {error}");
    }
}

pub fn change_language(app: &AppHandle, language: Option<&str>) {
    let result = menu(app, language).and_then(|menu| match app.tray_by_id(TRAY) {
        Some(tray) => tray.set_menu(Some(menu)),
        None => Ok(()),
    });

    if let Err(error) = result {
        log::error!("the tray keeps its language: {error}");
    }
}

pub fn on_menu(app: &AppHandle, event: MenuEvent) {
    match event.id().0.as_str() {
        OPEN => window::show(app),
        QUIT => app.exit(0),
        _ => {}
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn has_a_picture_for_every_screen() {
        let of = |length, is_on_light| system::picture(Look { length, is_on_light });

        assert_eq!(of(16, false).width(), 16);
        assert_eq!(of(26, false).width(), 28);
        assert_eq!(of(64, false).width(), 48);
        assert_eq!(of(16, true).width(), 16);
        assert_ne!(of(16, false).rgba(), of(16, true).rgba());
    }
}
