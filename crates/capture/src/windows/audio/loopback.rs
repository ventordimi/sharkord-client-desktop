//! The sound of one process and everything it started.

use std::collections::VecDeque;
use wasapi::{AudioCaptureClient, AudioClient, Direction, Handle, SampleType, StreamMode, WaveFormat};

const SAMPLE_RATE: usize = 48_000;
const CHANNELS: usize = 2;
const BUFFER_HNS: i64 = 1_000_000; // 100 ms in units of 100 ns

pub struct Loopback {
    client: AudioClient,
    capture: AudioCaptureClient,
    /// The system signals it, so it has to live as long as the client.
    _ready: Handle,
    pending: VecDeque<u8>,
}

fn connect(process: u32) -> Result<AudioClient, wasapi::WasapiError> {
    // true: this process tree, and nothing else
    let mut client = AudioClient::new_application_loopback_client(process, true)?;
    let format = WaveFormat::new(16, 16, SampleType::Int, SAMPLE_RATE, CHANNELS, None);
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: BUFFER_HNS,
    };

    client.initialize_client(&format, Direction::Capture, mode, None)?;

    Ok(client)
}

/// Whether this Windows can record single programs. Tried on this process,
/// which plays nothing itself, and never started.
pub fn check() -> Result<(), String> {
    connect(std::process::id())
        .map(|_| ())
        .map_err(|error| format!("this Windows can not record single programs: {error}"))
}

impl Loopback {
    pub fn open(process: u32) -> Result<Loopback, String> {
        let open = || -> Result<Loopback, wasapi::WasapiError> {
            let client = connect(process)?;
            let ready = client.set_get_eventhandle()?;
            let capture = client.get_audiocaptureclient()?;

            client.start_stream()?;

            Ok(Loopback {
                client,
                capture,
                _ready: ready,
                pending: VecDeque::new(),
            })
        };

        open().map_err(|error| error.to_string())
    }

    /// What was played since the last call.
    pub fn read(&mut self) -> impl Iterator<Item = u8> + '_ {
        while let Ok(Some(frames)) = self.capture.get_next_packet_size() {
            if frames == 0 || self.capture.read_from_device_to_deque(&mut self.pending).is_err() {
                break;
            }
        }

        self.pending.drain(..)
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        let _ = self.client.stop_stream();
    }
}
