//! Needs a sound server, PulseAudio or PipeWire, and `paplay`:
//! `cargo test -p sharkord-capture --test linux -- --ignored`
#![cfg(target_os = "linux")]

use sharkord_capture::{list_programs, Share, Shares};
use std::f64::consts::TAU;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const RATE: f64 = 48_000.0;
const OTHER: f64 = 1_000.0;
const OWN: f64 = 400.0;

/// Plays until the test is over.
fn play(pitch: f64, name: &str, mark: &str) {
    // the shell ends at once, a child of the test would count as Sharkord
    let script = format!(
        "exec 3<&0; pacat --playback --raw --rate=48000 --channels=2 --format=s16le --client-name={name} <&3 &"
    );
    let mut child = Command::new("sh")
        .args(["-c", &script])
        .env("PULSE_PROP", mark)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();

    std::thread::spawn(move || {
        for frame in 0u64.. {
            let sample = ((frame as f64 * pitch * TAU / RATE).sin() * 8_000.0) as i16;
            let [low, high] = sample.to_le_bytes();

            if input.write_all(&[low, high, low, high]).is_err() {
                return;
            }
        }
    });

    child.wait().unwrap();
}

/// How loud a pitch is in it.
fn strength(sound: &[i16], pitch: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);

    for (frame, sample) in sound.iter().enumerate() {
        let angle = frame as f64 * pitch * TAU / RATE;

        re += *sample as f64 * angle.cos();
        im += *sample as f64 * angle.sin();
    }

    2.0 * re.hypot(im) / sound.len() as f64
}

fn record(program: Option<String>) -> Vec<i16> {
    let shares = Shares::default();
    let key = shares.add("test", Share::start_sound(program).unwrap()).unwrap();
    let started = Instant::now();
    let mut sound = Vec::new();

    while started.elapsed() < Duration::from_secs(3) {
        let reply = shares.answer(&format!("/{key}/audio"), "");

        sound.extend(
            reply
                .body
                .chunks_exact(4)
                .map(|frame| i16::from_le_bytes([frame[0], frame[1]])),
        );
    }

    // the first moments may have gaps
    sound.split_off((sound.len() / 2).min(48_000))
}

#[test]
#[ignore]
fn records_the_others_and_never_sharkord() {
    play(OTHER, "Player", "");
    play(OWN, "Chromium", "sharkord.own=1");

    std::thread::sleep(Duration::from_secs(1));

    let programs = list_programs().unwrap();

    println!("{programs:?}");
    assert_eq!(programs.len(), 1);
    assert!(programs[0].title.starts_with("Player"));

    for program in [None, Some(programs[0].id.clone())] {
        let sound = record(program);

        println!("{} frames", sound.len());
        assert!(sound.len() > 40_000);
        assert!(strength(&sound, OTHER) > 4_000.0, "{}", strength(&sound, OTHER));
        assert!(strength(&sound, OWN) < 50.0, "{}", strength(&sound, OWN));
    }

    assert!(record(Some("nobody/nothing".into())).is_empty());
}
