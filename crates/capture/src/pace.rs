//! How much sound is due, by the clock and not by what the programs hand over.

use std::time::Instant;

const FRAMES_PER_MS: u128 = 48;
/// The least and the most to hand on at once.
const MIN_FRAMES: usize = 480;
const MAX_FRAMES: usize = 4_800;

pub struct Pace {
    started: Instant,
    handed_on: usize,
}

impl Pace {
    pub fn new() -> Self {
        Pace {
            started: Instant::now(),
            handed_on: 0,
        }
    }

    /// The frames to hand on now, if it is time for some.
    pub fn due(&mut self) -> Option<usize> {
        let due = (self.started.elapsed().as_micros() * FRAMES_PER_MS / 1000) as usize - self.handed_on;

        if due < MIN_FRAMES {
            return None;
        }

        // the computer slept, there is nothing to make up for
        if due > MAX_FRAMES {
            *self = Pace::new();

            return None;
        }

        self.handed_on += due;

        Some(due)
    }
}
