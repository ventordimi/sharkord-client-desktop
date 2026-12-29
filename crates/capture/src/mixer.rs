//! Puts the sound of several programs together. Stereo, 16 bit, 48 kHz.

use std::collections::{HashMap, VecDeque};

const CHANNELS: usize = 2;
const SAMPLES_PER_MS: usize = 48 * CHANNELS;
/// Kept back from each program, their sound arrives unevenly.
const START_SAMPLES: usize = 30 * SAMPLES_PER_MS;
const MAX_SAMPLES: usize = 150 * SAMPLES_PER_MS;

#[derive(Default)]
struct Track {
    samples: VecDeque<i16>,
    is_playing: bool,
}

#[derive(Default)]
pub struct Mixer {
    tracks: HashMap<u32, Track>,
}

impl Mixer {
    pub fn push(&mut self, id: u32, bytes: impl Iterator<Item = u8>) {
        let track = self.tracks.entry(id).or_default();
        let mut low = None;

        for byte in bytes {
            match low.take() {
                Some(low) => track.samples.push_back(i16::from_le_bytes([low, byte])),
                None => low = Some(byte),
            }
        }

        // fell behind, go on with what is new
        if track.samples.len() > MAX_SAMPLES {
            let excess = track.samples.len() - START_SAMPLES;

            track.samples.drain(..excess - excess % CHANNELS);
        }
    }

    pub fn remove(&mut self, id: u32) {
        self.tracks.remove(&id);
    }

    /// None while nothing plays.
    pub fn mix(&mut self, frames: usize) -> Option<Vec<u8>> {
        let mut sum = vec![0i32; frames * CHANNELS];
        let mut is_playing = false;

        for track in self.tracks.values_mut() {
            track.is_playing |= track.samples.len() >= START_SAMPLES;

            if !track.is_playing {
                continue;
            }

            is_playing = true;

            let available = track.samples.len().min(sum.len());

            for (total, sample) in sum.iter_mut().zip(track.samples.drain(..available)) {
                *total += sample as i32;
            }

            track.is_playing = available == sum.len();
        }

        is_playing.then(|| {
            sum.iter()
                .flat_map(|sample| {
                    (*sample).clamp(i16::MIN as i32, i16::MAX as i32).to_le_bytes()[..2].to_vec()
                })
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEN_MS: usize = 480;

    fn sound(value: i16, ms: usize) -> impl Iterator<Item = u8> {
        std::iter::repeat_n(value.to_le_bytes(), ms * SAMPLES_PER_MS).flatten()
    }

    fn first(mixed: Option<Vec<u8>>) -> Option<i16> {
        mixed.map(|bytes| i16::from_le_bytes([bytes[0], bytes[1]]))
    }

    #[test]
    fn adds_programs_up_without_overflowing() {
        let mut mixer = Mixer::default();

        mixer.push(1, sound(1000, 40));
        mixer.push(2, sound(-300, 40));
        assert_eq!(first(mixer.mix(TEN_MS)), Some(700));

        mixer.push(3, sound(32_000, 40));
        mixer.push(4, sound(32_000, 40));
        assert_eq!(first(mixer.mix(TEN_MS)), Some(i16::MAX));
    }

    #[test]
    fn is_silent_until_enough_arrived_and_after_the_end() {
        let mut mixer = Mixer::default();

        assert_eq!(mixer.mix(TEN_MS), None);
        mixer.push(1, sound(5, 20));
        assert_eq!(mixer.mix(TEN_MS), None);
        mixer.push(1, sound(5, 10));

        for _ in 0..3 {
            assert_eq!(first(mixer.mix(TEN_MS)), Some(5));
        }

        assert_eq!(first(mixer.mix(TEN_MS)), Some(0));
        assert_eq!(mixer.mix(TEN_MS), None);
    }

    #[test]
    fn one_silent_program_does_not_hold_up_the_others() {
        let mut mixer = Mixer::default();

        mixer.push(1, sound(7, 5));
        mixer.push(2, sound(9, 40));
        assert_eq!(first(mixer.mix(TEN_MS)), Some(9));
        mixer.remove(2);
        assert_eq!(mixer.mix(TEN_MS), None);
    }

    #[test]
    fn catches_up_when_too_much_waits() {
        let mut mixer = Mixer::default();

        mixer.push(1, sound(1, 500));
        mixer.push(1, sound(2, 40));
        assert_eq!(mixer.tracks[&1].samples.len(), 70 * SAMPLES_PER_MS);
    }
}
