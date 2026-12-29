//! Where the app keeps its data: in the user's profile, or next to the
//! program for the portable version, which has a `portable` file there.

use std::path::PathBuf;

const APP_ID: &str = "com.sharkord.clientdesktop";
const PORTABLE_MARK: &str = "portable";
const PORTABLE_DATA: &str = "data";

fn portable_folder() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.to_path_buf();

    folder
        .join(PORTABLE_MARK)
        .exists()
        .then(|| folder.join(PORTABLE_DATA))
}

pub fn is_portable() -> bool {
    portable_folder().is_some()
}

/// A folder of the user's profile. Windows names it itself, on Linux it has a
/// usual place in the home folder unless a variable says otherwise.
fn base(windows: &str, linux: &str, in_home: &str) -> PathBuf {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let found = if cfg!(windows) {
        absolute(windows)
    } else {
        absolute(linux).or_else(|| Some(absolute("HOME")?.join(in_home)))
    };

    // without a home there is nowhere else
    found.unwrap_or_else(std::env::temp_dir).join(APP_ID)
}

/// The server list and the settings.
pub fn config() -> PathBuf {
    portable_folder().unwrap_or_else(|| base("APPDATA", "XDG_CONFIG_HOME", ".config"))
}

/// Logins and everything else the webviews store, and the log.
pub fn local() -> PathBuf {
    portable_folder().unwrap_or_else(|| base("LOCALAPPDATA", "XDG_DATA_HOME", ".local/share"))
}
