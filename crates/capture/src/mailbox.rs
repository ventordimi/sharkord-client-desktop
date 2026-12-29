//! Hands video frames and sound from the capture threads to the page.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Sound the page did not collect in time is dropped, 200 ms of it is kept.
const MAX_AUDIO_BYTES: usize = 48_000 * 2 * 2 / 5;
/// The least worth a request, 10 ms.
const MIN_AUDIO_BYTES: usize = 48_000 * 2 * 2 / 100;

#[derive(Debug, PartialEq, Eq)]
pub enum Pull {
    Data(Arc<Vec<u8>>),
    /// Nothing new within the wait, ask again.
    Nothing,
    Ended,
}

struct State {
    sequence: u64,
    frame: Option<Arc<Vec<u8>>>,
    /// The page wants a frame after `sequence`.
    is_wanted: bool,
    audio: Vec<u8>,
    is_ended: bool,
}

pub struct Mailbox {
    state: Mutex<State>,
    changed: Condvar,
}

impl Default for Mailbox {
    fn default() -> Self {
        Mailbox {
            state: Mutex::new(State {
                sequence: 0,
                frame: None,
                is_wanted: false,
                audio: Vec::new(),
                is_ended: false,
            }),
            changed: Condvar::new(),
        }
    }
}

impl Mailbox {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn wait_until(&self, wait: Duration, is_ready: impl Fn(&State) -> bool) -> MutexGuard<'_, State> {
        let deadline = Instant::now() + wait;
        let mut state = self.lock();

        while !state.is_ended && !is_ready(&state) {
            let left = deadline.saturating_duration_since(Instant::now());

            if left.is_zero() {
                break;
            }

            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }

        state
    }

    pub fn end(&self) {
        self.lock().is_ended = true;
        self.changed.notify_all();
    }

    pub fn is_ended(&self) -> bool {
        self.lock().is_ended
    }

    /// Waits until the page asked for a frame. False when it did not, or the
    /// share is over.
    pub fn wait_for_demand(&self, wait: Duration) -> bool {
        let state = self.wait_until(wait, |state| state.is_wanted);

        !state.is_ended && state.is_wanted
    }

    /// `build` gets the number of the frame.
    pub fn publish_frame(&self, build: impl FnOnce(u64) -> Vec<u8>) {
        let sequence = self.lock().sequence + 1;
        // outside the lock, it converts the whole picture
        let frame = build(sequence);
        let mut state = self.lock();

        state.sequence = sequence;
        state.frame = Some(Arc::new(frame));
        state.is_wanted = false;
        drop(state);
        self.changed.notify_all();
    }

    /// The first frame newer than `after`.
    pub fn next_frame(&self, after: u64, wait: Duration) -> Pull {
        {
            let mut state = self.lock();

            if state.sequence <= after {
                state.is_wanted = true;
                self.changed.notify_all();
            }
        }

        let state = self.wait_until(wait, |state| state.sequence > after);

        if state.is_ended {
            return Pull::Ended;
        }

        match &state.frame {
            Some(frame) if state.sequence > after => Pull::Data(frame.clone()),
            _ => Pull::Nothing,
        }
    }

    pub fn push_audio(&self, bytes: &[u8]) {
        let mut state = self.lock();

        state.audio.extend_from_slice(bytes);

        let excess = state.audio.len().saturating_sub(MAX_AUDIO_BYTES);

        if excess > 0 {
            state.audio.drain(..excess);
        }

        if state.audio.len() >= MIN_AUDIO_BYTES {
            self.changed.notify_all();
        }
    }

    /// Everything played since the last call.
    pub fn next_audio(&self, wait: Duration) -> Pull {
        let mut state = self.wait_until(wait, |state| state.audio.len() >= MIN_AUDIO_BYTES);

        if state.is_ended {
            return Pull::Ended;
        }

        if state.audio.is_empty() {
            return Pull::Nothing;
        }

        Pull::Data(Arc::new(std::mem::take(&mut state.audio)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(20);

    #[test]
    fn a_frame_is_only_made_when_the_page_wants_one() {
        let mailbox = Arc::new(Mailbox::default());

        assert!(!mailbox.wait_for_demand(SHORT));

        let page = mailbox.clone();
        let reader = std::thread::spawn(move || page.next_frame(0, Duration::from_secs(5)));

        assert!(mailbox.wait_for_demand(Duration::from_secs(5)));
        mailbox.publish_frame(|sequence| vec![sequence as u8]);

        assert_eq!(reader.join().unwrap(), Pull::Data(Arc::new(vec![1])));
        assert!(!mailbox.wait_for_demand(SHORT));
        assert_eq!(mailbox.next_frame(1, SHORT), Pull::Nothing);
    }

    #[test]
    fn ending_wakes_a_waiting_page() {
        let mailbox = Arc::new(Mailbox::default());
        let page = mailbox.clone();
        let reader = std::thread::spawn(move || page.next_frame(0, Duration::from_secs(30)));

        mailbox.end();

        assert_eq!(reader.join().unwrap(), Pull::Ended);
        assert_eq!(mailbox.next_audio(SHORT), Pull::Ended);
    }

    #[test]
    fn old_sound_is_dropped_and_the_newest_kept() {
        let mailbox = Mailbox::default();

        mailbox.push_audio(&vec![1; MAX_AUDIO_BYTES]);
        mailbox.push_audio(&vec![2; MIN_AUDIO_BYTES]);

        let Pull::Data(audio) = mailbox.next_audio(SHORT) else {
            panic!("expected sound");
        };

        assert_eq!(audio.len(), MAX_AUDIO_BYTES);
        assert_eq!(audio.last(), Some(&2));
        assert_eq!(mailbox.next_audio(SHORT), Pull::Nothing);
    }
}
