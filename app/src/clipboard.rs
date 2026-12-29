//! What the menu puts into the clipboard. A page can not do it by itself, a
//! picture comes from there only after the user has picked that in the menu.

use arboard::{Clipboard, ImageData};
use base64::prelude::{Engine, BASE64_STANDARD};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Pictures {
    /// The webview that was asked for one.
    asked: Mutex<Option<(String, Instant)>>,
}

impl Pictures {
    pub fn expect(&self, webview: &str) {
        *self.asked.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((webview.to_string(), Instant::now()));
    }

    pub fn is_expected(&self, webview: &str) -> bool {
        self.asked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take_if(|(label, _)| label == webview)
            .is_some_and(|(_, at)| at.elapsed() < PATIENCE)
    }
}

/// On Linux what was copied is gone together with this.
static CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);

fn with_clipboard(
    use_it: impl FnOnce(&mut Clipboard) -> Result<(), arboard::Error>,
) -> Result<(), arboard::Error> {
    let mut clipboard = CLIPBOARD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    if clipboard.is_none() {
        *clipboard = Some(Clipboard::new()?);
    }

    match clipboard.as_mut() {
        Some(clipboard) => use_it(clipboard),
        None => Ok(()),
    }
}

pub fn copy_text(text: &str) {
    if let Err(error) = with_clipboard(|clipboard| clipboard.set_text(text)) {
        log::warn!("could not copy a link: {error}");
    }
}

pub fn copy_picture(png: &str) -> Result<(), String> {
    let png = BASE64_STANDARD.decode(png).map_err(|error| error.to_string())?;
    let picture = tauri::image::Image::from_bytes(&png).map_err(|error| error.to_string())?;

    with_clipboard(|clipboard| {
        clipboard.set_image(ImageData {
            width: picture.width() as usize,
            height: picture.height() as usize,
            bytes: picture.rgba().into(),
        })
    })
    .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_one_picture_for_each_time_it_was_asked_for() {
        let pictures = Pictures::default();

        assert!(!pictures.is_expected("a"));
        pictures.expect("a");
        assert!(!pictures.is_expected("b"));
        assert!(pictures.is_expected("a"));
        assert!(!pictures.is_expected("a"));
    }
}
