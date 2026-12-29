//! Writes what the app does to `logs/sharkord.log` in its data folder, the
//! installed app has no console. Messages never get in there.

use crate::paths;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};

const MAX_SIZE: u64 = 1_000_000;

fn open() -> Option<File> {
    let folder = paths::local().join("logs");
    let path = folder.join("sharkord.log");

    fs::create_dir_all(&folder).ok()?;

    if fs::metadata(&path).is_ok_and(|file| file.len() > MAX_SIZE) {
        let _ = fs::rename(&path, folder.join("sharkord.old.log"));
    }

    OpenOptions::new().create(true).append(true).open(path).ok()
}

/// A log that moves on to a new file when it is full, also while running.
struct Log {
    file: File,
    size: u64,
}

impl Log {
    fn new(file: File) -> Self {
        let size = file.metadata().map_or(0, |file| file.len());

        Self { file, size }
    }
}

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.size > MAX_SIZE {
            if let Some(file) = open() {
                *self = Self::new(file);
            }
        }

        let written = self.file.write(bytes)?;

        self.size += written as u64;

        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

pub fn start() {
    let mut builder = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"));

    if let Some(file) = open().filter(|_| !cfg!(debug_assertions)) {
        builder.target(env_logger::Target::Pipe(Box::new(Log::new(file))));
    }

    builder.init();
    log::info!("Sharkord {} starts", env!("CARGO_PKG_VERSION"));
}
