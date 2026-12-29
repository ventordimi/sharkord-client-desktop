//! One running share: the threads that capture and the mailbox they fill.

use crate::mailbox::{Mailbox, Pull};
use std::sync::Arc;
use std::time::Duration;
#[cfg(windows)]
use windows::Win32::Foundation::HWND;

/// How long a request of the page is kept open.
const PULL_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Screen,
    Window,
}

/// What to capture. The number is the monitor's or window's handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subject {
    pub kind: SourceKind,
    pub handle: isize,
}

impl Subject {
    pub fn parse(id: &str) -> Option<Subject> {
        let (kind, handle) = id.split_once(':')?;
        let kind = match kind {
            "screen" => SourceKind::Screen,
            "window" => SourceKind::Window,
            _ => return None,
        };

        Some(Subject {
            kind,
            handle: handle.parse().ok()?,
        })
    }

    pub fn id(&self) -> String {
        let kind = match self.kind {
            SourceKind::Screen => "screen",
            SourceKind::Window => "window",
        };

        format!("{kind}:{}", self.handle)
    }
}

/// Something the user can pick to share.
#[derive(Debug, Clone)]
pub struct Source {
    pub subject: Subject,
    pub title: String,
    /// JPEG, or empty when the picture could not be taken.
    pub thumbnail: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub max_width: usize,
    pub max_height: usize,
    pub frame_rate: u32,
    pub has_cursor: bool,
    pub has_audio: bool,
}

pub struct Share {
    mailbox: Arc<Mailbox>,
    has_audio: bool,
}

impl Share {
    #[cfg(windows)]
    pub fn start(subject: Subject, options: Options) -> Result<Share, String> {
        let mailbox = Arc::new(Mailbox::default());

        crate::windows::start_video(subject, options, mailbox.clone())?;

        let program = match subject.kind {
            SourceKind::Screen => None,
            SourceKind::Window => Some(crate::windows::program_of(HWND(subject.handle as *mut _))),
        };
        // a share without sound beats one that sends everyone their own voice
        let has_audio = options.has_audio
            && crate::windows::start_audio(mailbox.clone(), program)
                .inspect_err(|error| log::error!("sharing without sound: {error}"))
                .is_ok();

        Ok(Share { mailbox, has_audio })
    }

    #[cfg(not(windows))]
    pub fn start(_: Subject, _: Options) -> Result<Share, String> {
        Err("screen capture is only available on Windows".into())
    }

    /// Only sound, the picture comes from Chromium. Of the program with this
    /// id, or of every one but Sharkord.
    #[cfg(target_os = "linux")]
    pub fn start_sound(program: Option<String>) -> Result<Share, String> {
        let mailbox = Arc::new(Mailbox::default());

        crate::linux::start(mailbox.clone(), program)?;

        Ok(Share {
            mailbox,
            has_audio: true,
        })
    }

    pub fn has_audio(&self) -> bool {
        self.has_audio
    }

    pub fn next_frame(&self, after: u64) -> Pull {
        self.mailbox.next_frame(after, PULL_WAIT)
    }

    pub fn next_audio(&self) -> Pull {
        self.mailbox.next_audio(PULL_WAIT)
    }

    pub fn is_ended(&self) -> bool {
        self.mailbox.is_ended()
    }
}

/// The threads notice the end by themselves.
impl Drop for Share {
    fn drop(&mut self) {
        self.mailbox.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subject_survives_its_id() {
        let subject = Subject {
            kind: SourceKind::Window,
            handle: 0x1234,
        };

        assert_eq!(Subject::parse(&subject.id()), Some(subject));
        assert_eq!(Subject::parse("tab:1"), None);
        assert_eq!(Subject::parse("window:x"), None);
    }
}
