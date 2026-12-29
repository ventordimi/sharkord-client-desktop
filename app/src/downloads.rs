//! Files that a page saves, into the user's folder for downloads. A
//! notification tells when one is there, and leads to it.

use crate::language;
use crate::notifications;
use crate::state::AppState;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::webview::DownloadEvent;
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;
use url::Url;

/// A download from the menu comes right after the choice there.
const ASKED_FOR: Duration = Duration::from_secs(30);
/// What a page may save without the menu: a click on a file, its recovery code.
const BY_ITSELF: (usize, Duration) = (10, Duration::from_secs(60));

#[derive(Default)]
pub struct Downloads {
    /// The server whose page was told to download something.
    asked: Mutex<Option<(String, Instant)>>,
    by_itself: Mutex<Vec<Instant>>,
}

impl Downloads {
    pub fn expect(&self, server_id: &str) {
        *self.asked.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((server_id.to_string(), Instant::now()));
    }

    fn is_welcome(&self, server_id: &str) -> bool {
        let asked = self
            .asked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();

        if asked.is_some_and(|(id, at)| id == server_id && at.elapsed() < ASKED_FOR) {
            return true;
        }

        let (count, time) = BY_ITSELF;
        let mut by_itself = self
            .by_itself
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        by_itself.retain(|at| at.elapsed() < time);

        if by_itself.len() >= count {
            return false;
        }

        by_itself.push(Instant::now());

        true
    }
}

pub fn folder(app: &AppHandle) -> Option<PathBuf> {
    let paths = app.path();
    let folder = paths
        .download_dir()
        .or_else(|_| paths.home_dir().map(|home| home.join("Downloads")))
        .ok()?;

    std::fs::create_dir_all(&folder).ok()?;

    Some(folder)
}

/// Chromium gives up on names that the language of the system has no letters
/// for, and says just this. The address has a better one then.
const NO_NAME: &str = "download";

fn name_of(suggested: &Path, url: &Url) -> PathBuf {
    let from_url = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|name| name.contains('.') && !name.contains('%'));

    match (suggested.to_str(), from_url) {
        (Some(NO_NAME | "") | None, Some(name)) => name.into(),
        _ => suggested.into(),
    }
}

/// The first name that is free: `a.png`, `a (1).png`…
fn free_path(folder: &Path, suggested: &Path) -> PathBuf {
    // only the name counts, the folder is not for a page to choose
    let name = suggested.file_name().unwrap_or(OsStr::new(NO_NAME));
    let path = folder.join(name);
    let stem = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let extension = path
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();

    std::iter::once(path)
        .chain((1..).map(|number| folder.join(format!("{stem} ({number}){extension}"))))
        .find(|path| !path.exists())
        .unwrap_or_default()
}

pub fn tell(app: &AppHandle, path: Option<PathBuf>) {
    let state = app.state::<AppState>();
    let is_russian = language::of_app(state.store().saved().settings.language.as_deref()) == "ru";
    let title = match (path.is_some(), is_russian) {
        (true, true) => "Файл сохранён",
        (true, false) => "The file was saved",
        (false, true) => "Файл не скачался",
        (false, false) => "The download failed",
    };
    let name = path
        .as_deref()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let opener = app.clone();

    notifications::show(title, &name, move || {
        if let Some(Err(error)) = path.map(|path| opener.opener().reveal_item_in_dir(path)) {
            log::warn!("could not show a download: {error}");
        }
    });
}

/// For what the app has on the disk already.
pub fn save_copy(app: &AppHandle, source: &Path, name: &Path) -> std::io::Result<PathBuf> {
    let folder = folder(app).ok_or(std::io::ErrorKind::NotFound)?;
    let path = free_path(&folder, name);

    std::fs::copy(source, &path)?;
    tell(app, Some(path.clone()));

    Ok(path)
}

/// Something the screens made up themselves.
pub fn save_bytes(app: &AppHandle, bytes: &[u8], name: &Path) -> std::io::Result<()> {
    let folder = folder(app).ok_or(std::io::ErrorKind::NotFound)?;
    let path = free_path(&folder, name);

    std::fs::write(&path, bytes)?;
    tell(app, Some(path));

    Ok(())
}

/// Whether to go on with it.
pub fn answer(app: &AppHandle, server_id: &str, event: DownloadEvent) -> bool {
    match event {
        DownloadEvent::Requested { url, destination } => {
            let state = app.state::<AppState>();
            let is_open = state.views().open_server().map(String::as_str) == Some(server_id);

            if !is_open || !state.downloads.is_welcome(server_id) {
                log::warn!("refused a download nobody asked for");

                return false;
            }

            let Some(folder) = folder(app) else {
                log::error!("there is no folder for downloads");

                return false;
            };

            *destination = free_path(&folder, &name_of(destination, &url));
        }
        DownloadEvent::Finished { path, success, .. } => {
            let app = app.clone();
            let path = path.filter(|_| success);

            tauri::async_runtime::spawn_blocking(move || tell(&app, path));
        }
        _ => {}
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_in_the_folder_and_overwrites_nothing() {
        let folder = std::env::temp_dir().join(format!("sharkord-downloads-{}", std::process::id()));

        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(
            free_path(&folder, Path::new("../../x/a.tar.gz")),
            folder.join("a.tar.gz")
        );
        std::fs::write(folder.join("a.png"), "").unwrap();
        assert_eq!(free_path(&folder, Path::new("a.png")), folder.join("a (1).png"));
        std::fs::write(folder.join("a (1).png"), "").unwrap();
        assert_eq!(free_path(&folder, Path::new("a.png")), folder.join("a (2).png"));
        assert_eq!(free_path(&folder, Path::new("..")), folder.join("download"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_file_without_a_name_has_the_one_of_its_address() {
        let url = "https://x.dev/public/5f3a.png?expires=1".parse().unwrap();
        let bare = "https://x.dev/file".parse().unwrap();

        assert_eq!(name_of(Path::new("download"), &url), Path::new("5f3a.png"));
        assert_eq!(name_of(Path::new("cat.png"), &url), Path::new("cat.png"));
        assert_eq!(name_of(Path::new("download"), &bare), Path::new("download"));
    }

    #[test]
    fn a_page_can_not_fill_the_folder() {
        let downloads = Downloads::default();

        for _ in 0..BY_ITSELF.0 {
            assert!(downloads.is_welcome("a"));
        }

        assert!(!downloads.is_welcome("a"));
        downloads.expect("a");
        assert!(!downloads.is_welcome("b"));
        downloads.expect("a");
        assert!(downloads.is_welcome("a"));
        assert!(!downloads.is_welcome("a"));
    }
}
