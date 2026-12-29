//! Records the programs `crate::processes` allows, each on its own through
//! process loopback, and mixes them. Windows 10 2004 or later.

mod loopback;
mod system;

use crate::mailbox::Mailbox;
use crate::mixer::Mixer;
use crate::pace::Pace;
use loopback::Loopback;
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub use system::program_of;

const READ_EVERY: Duration = Duration::from_millis(5);
/// How soon a program that starts to play is heard.
const LOOK_EVERY: Duration = Duration::from_secs(1);
const RETRY_AFTER: Duration = Duration::from_secs(10);

static OWN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Processes besides this one that play for Sharkord.
pub fn add_own_process(id: u32) {
    let mut own = OWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    if !own.contains(&id) {
        own.push(id);
    }
}

fn own_processes() -> Vec<u32> {
    let mut own = OWN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();

    own.push(std::process::id());

    own
}

struct Recorder {
    target: Option<u32>,
    loopbacks: HashMap<u32, Loopback>,
    failed: HashMap<u32, Instant>,
    mixer: Mixer,
}

impl Recorder {
    fn look(&mut self) {
        let playing = system::playing().unwrap_or_else(|error| {
            log::warn!("could not list the programs with sound: {error}");

            Vec::new()
        });
        let processes = system::processes();
        let wanted = processes.to_record(self.target, &playing, &own_processes());

        self.failed.retain(|_, at| at.elapsed() < RETRY_AFTER);

        let gone: Vec<u32> = self
            .loopbacks
            .keys()
            .copied()
            .filter(|id| !wanted.contains(id))
            .collect();

        for id in gone {
            self.loopbacks.remove(&id);
            self.mixer.remove(id);
        }

        for id in wanted {
            if self.loopbacks.contains_key(&id) || self.failed.contains_key(&id) {
                continue;
            }

            match Loopback::open(id) {
                Ok(loopback) => {
                    log::info!("share: sound of {} ({id})", processes.name(id));
                    self.loopbacks.insert(id, loopback);
                }
                Err(error) => {
                    log::warn!("share: no sound of {} ({id}): {error}", processes.name(id));
                    self.failed.insert(id, Instant::now());
                }
            }
        }
    }

    fn run(&mut self, mailbox: &Mailbox) {
        let mut looked_at = Instant::now();
        let mut pace = Pace::new();

        self.look();

        while !mailbox.is_ended() {
            std::thread::sleep(READ_EVERY);

            if looked_at.elapsed() >= LOOK_EVERY {
                self.look();
                looked_at = Instant::now();
            }

            for (id, loopback) in &mut self.loopbacks {
                self.mixer.push(*id, loopback.read());
            }

            if let Some(sound) = pace.due().and_then(|frames| self.mixer.mix(frames)) {
                mailbox.push_audio(&sound);
            }
        }
    }
}

/// `target` is the program of the shared window, none for a screen.
pub fn start(mailbox: Arc<Mailbox>, target: Option<u32>) -> Result<(), String> {
    let (ready_sender, ready) = mpsc::channel();

    std::thread::Builder::new()
        .name("share-audio".into())
        .spawn(move || {
            let _ = wasapi::initialize_mta();
            let check = loopback::check();
            let is_available = check.is_ok();
            let _ = ready_sender.send(check);

            if is_available {
                Recorder {
                    target,
                    loopbacks: HashMap::new(),
                    failed: HashMap::new(),
                    mixer: Mixer::default(),
                }
                .run(&mailbox);
            }
        })
        .map_err(|error| error.to_string())?;

    ready.recv().map_err(|_| "the sound thread stopped".to_string())?
}
