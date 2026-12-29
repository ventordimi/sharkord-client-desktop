//! Screen and window capture for sharing, with the sound of the shared
//! program, or of every program but Sharkord for a screen.
//!
//! Nothing in here uses Windows.Graphics.Capture. That API is what draws the
//! yellow border on Windows 10, where it can not be turned off, so the
//! picture comes from desktop duplication and GDI instead.
//!
//! The page pulls: it asks for the next frame when it is done with the last
//! one, so nothing queues up and a slow page only lowers the frame rate.

// only the parts that need no windows are built elsewhere, for the tests
#![cfg_attr(not(windows), allow(dead_code, unused_imports))]

mod endpoint;
mod frame;
#[cfg(target_os = "linux")]
mod linux;
mod mailbox;
mod mixer;
mod pace;
mod processes;
mod share;
#[cfg(windows)]
mod windows;

pub use endpoint::{Reply, Shares};
#[cfg(target_os = "linux")]
pub use linux::{list_programs, mark_as_own, Program};
pub use share::{Options, Share, Source, SourceKind, Subject};
#[cfg(windows)]
pub use windows::{add_own_process, list_sources};

#[cfg(not(windows))]
pub fn list_sources() -> Vec<Source> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn add_own_process(_: u32) {}
