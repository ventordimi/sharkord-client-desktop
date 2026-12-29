//! The sound of programs on Linux, from PulseAudio or from what PipeWire has
//! in its place. The picture comes from Chromium there.
//!
//! As on Windows each program is recorded on its own, right where it hands its
//! sound over, and Sharkord never gets on the list.

use crate::mailbox::Mailbox;
use crate::mixer::Mixer;
use crate::pace::Pace;
use futures::executor::block_on;
use pulseaudio::protocol::{
    self, AuthParams, AuthReply, ChannelMap, ClientInfo, Command, CommandReply, Prop, Props,
    RecordStreamParams, SampleFormat, SampleSpec, SetClientNameReply, SinkInputInfo, MAX_VERSION,
};
use pulseaudio::{Client, RecordStream};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::ffi::CStr;
use std::fs;
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const READ_EVERY: Duration = Duration::from_millis(5);
/// How soon a program that starts to play is heard.
const LOOK_EVERY: Duration = Duration::from_secs(1);
const RETRY_AFTER: Duration = Duration::from_secs(10);
const ANSWER_WAIT: Duration = Duration::from_secs(2);
const NAME: &CStr = c"Sharkord";
/// 10 ms of stereo in 16 bit.
const FRAGMENT_BYTES: u32 = 1_920;
/// Any version of the client, the Electron one included.
const OWN_NAME: &str = "sharkord";
const OWN_MARK: &str = "sharkord.own";
/// They play what other programs hand them, Sharkord's sound as well.
const PASSING_ON: &[&str] = &[
    "easyeffects",
    "pulseeffects",
    "jamesdsp",
    "pipewire",
    "pulseaudio",
];

/// Something with sound open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub id: String,
    pub title: String,
}

/// Marks what this process and its helpers play. To be called first of all.
/// Their process ids alone do not tell, in Chromium's sandbox they are others.
pub fn mark_as_own() {
    std::env::set_var("PULSE_PROP", format!("{OWN_MARK}=1"));
    std::env::set_var("PIPEWIRE_PROPS", format!("{{ {OWN_MARK} = 1 }}"));
}

/// What is known of who plays a stream, from the stream first.
struct Player {
    values: HashMap<String, String>,
    is_of_module: bool,
}

impl Player {
    fn new(input: &SinkInputInfo, client: Option<&ClientInfo>) -> Self {
        let mut values = HashMap::new();
        let mut add = |props: &Props| {
            for (name, value) in props.iter() {
                let value = String::from_utf8_lossy(value).trim_end_matches('\0').to_string();

                values.entry(name.to_string_lossy().into_owned()).or_insert(value);
            }
        };

        if let Some(client) = client {
            // the mark must not be hidden by a stream that says otherwise
            if client.props.get_bytes(c"sharkord.own").is_some() {
                add(&client.props);
            }
        }

        add(&input.props);

        if let Some(client) = client {
            add(&client.props);
        }

        Player {
            values,
            is_of_module: input.client_index.is_none(),
        }
    }

    fn get(&self, name: &str) -> &str {
        self.values.get(name).map(String::as_str).unwrap_or_default()
    }

    fn program(&self) -> Option<Program> {
        let name = self.get("application.name");
        let binary = self.get("application.process.binary");
        let (lower_name, lower_binary) = (name.to_lowercase(), binary.to_lowercase());
        let title = match (name.is_empty(), binary.is_empty()) {
            (true, true) => return None,
            (true, false) => binary.to_string(),
            (false, false) if !lower_name.contains(&lower_binary) => format!("{name} ({binary})"),
            (false, _) => name.to_string(),
        };

        Some(Program {
            id: format!("{lower_name}/{lower_binary}"),
            title,
        })
    }

    /// Whether it plays for Sharkord, or could.
    fn is_ours(&self) -> bool {
        let names = [
            "application.name",
            "application.process.binary",
            "application.id",
            "node.name",
        ];
        let has_name = |wanted: &str| {
            names
                .iter()
                .any(|name| self.get(name).to_lowercase().contains(wanted))
        };
        let is_known_process = ["pipewire.sec.pid", "application.process.id"]
            .iter()
            .filter_map(|name| self.get(name).parse().ok())
            .any(is_own_process);

        self.values.contains_key(OWN_MARK)
            || has_name(OWN_NAME)
            || is_known_process
            // loopbacks, effects and the like
            || self.is_of_module
            || self.values.contains_key("node.link-group")
            || PASSING_ON.iter().any(|name| has_name(name))
    }
}

/// This process and what it started.
fn is_own_process(id: u32) -> bool {
    let own = std::process::id();
    let mut next = Some(id);
    let mut steps = 0;

    while let Some(id) = next.filter(|id| *id > 1 && steps < 64) {
        if id == own {
            return true;
        }

        steps += 1;
        // the name in brackets may have spaces, the parent comes two after it
        next = fs::read_to_string(format!("/proc/{id}/stat"))
            .ok()
            .and_then(|stat| stat.rsplit(')').next()?.split_whitespace().nth(1)?.parse().ok());
    }

    false
}

/// The connection to ask who plays. The other one, for the sound, has no
/// question for that.
struct Desk {
    socket: BufReader<UnixStream>,
    version: u16,
    asked: u32,
}

impl Desk {
    fn open() -> Result<Desk, Box<dyn Error>> {
        let path = pulseaudio::socket_path_from_env().ok_or("no PulseAudio or PipeWire")?;
        let socket = UnixStream::connect(path)?;

        socket.set_read_timeout(Some(ANSWER_WAIT))?;
        socket.set_write_timeout(Some(ANSWER_WAIT))?;

        let mut desk = Desk {
            socket: BufReader::new(socket),
            version: MAX_VERSION,
            asked: 0,
        };
        let cookie = pulseaudio::cookie_path_from_env()
            .and_then(|path| fs::read(path).ok())
            .unwrap_or_default();
        let auth: AuthReply = desk.ask(Command::Auth(AuthParams {
            version: MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie,
        }))?;

        desk.version = desk.version.min(auth.version);

        let mut props = Props::new();

        props.set(Prop::ApplicationName, NAME);
        desk.ask::<SetClientNameReply>(Command::SetClientName(props))?;

        Ok(desk)
    }

    fn ask<T: CommandReply>(&mut self, command: Command) -> Result<T, Box<dyn Error>> {
        self.asked += 1;
        protocol::write_command_message(self.socket.get_mut(), self.asked, &command, self.version)?;

        let (number, answer) = protocol::read_reply_message(&mut self.socket, self.version)?;

        if number != self.asked {
            return Err("an answer to another question".into());
        }

        Ok(answer)
    }

    fn players(&mut self) -> Result<(Vec<SinkInputInfo>, Vec<ClientInfo>), String> {
        let mut ask = || {
            // clients last, none of a stream is missing then
            let inputs = self.ask(Command::GetSinkInputInfoList)?;

            Ok::<_, Box<dyn Error>>((inputs, self.ask(Command::GetClientInfoList)?))
        };

        ask().map_err(|error| error.to_string())
    }
}

fn connect() -> Result<(Client, Desk), String> {
    let client = Client::from_env(NAME).map_err(|error| error.to_string())?;
    let desk = Desk::open().map_err(|error| error.to_string())?;

    Ok((client, desk))
}

/// The streams that may be recorded, by their number.
fn streams(desk: &mut Desk) -> Result<HashMap<u32, Program>, String> {
    let (inputs, clients) = desk.players()?;
    let clients: HashMap<u32, ClientInfo> =
        clients.into_iter().map(|client| (client.index, client)).collect();

    Ok(inputs
        .iter()
        .filter_map(|input| {
            let client = input.client_index.and_then(|index| clients.get(&index));
            let player = Player::new(input, client);
            let program = player.program().filter(|_| !player.is_ours())?;

            Some((input.index, program))
        })
        .collect())
}

/// The programs that have sound open, for the user to choose from.
pub fn list_programs() -> Result<Vec<Program>, String> {
    let mut programs: Vec<Program> = streams(&mut connect()?.1)?.into_values().collect();

    programs.sort_by(|a, b| a.title.cmp(&b.title));
    programs.dedup();

    Ok(programs)
}

struct Loopback {
    _stream: RecordStream,
    sound: Receiver<Vec<u8>>,
    is_gone: bool,
}

impl Loopback {
    fn open(client: &Client, input: u32) -> Result<Loopback, String> {
        let (sender, sound) = mpsc::channel();
        let mut params = RecordStreamParams {
            sample_spec: SampleSpec {
                format: SampleFormat::S16Le,
                channels: 2,
                sample_rate: 48_000,
            },
            channel_map: ChannelMap::stereo(),
            direct_on_input_index: Some(input),
            ..Default::default()
        };

        params.buffer_attr.max_length = u32::MAX;
        params.buffer_attr.fragment_size = FRAGMENT_BYTES;
        params.flags.adjust_latency = true;

        let stream = block_on(client.create_record_stream(params, move |data: &[u8]| {
            let _ = sender.send(data.to_vec());
        }))
        .map_err(|error| error.to_string())?;

        Ok(Loopback {
            _stream: stream,
            sound,
            is_gone: false,
        })
    }

    /// What was played since the last call.
    fn read(&mut self) -> Vec<u8> {
        let mut data = Vec::new();

        loop {
            match self.sound.try_recv() {
                Ok(more) => data.extend(more),
                Err(TryRecvError::Empty) => return data,
                // it goes to another device now, or is over
                Err(TryRecvError::Disconnected) => {
                    self.is_gone = true;

                    return data;
                }
            }
        }
    }
}

struct Recorder {
    /// Only this program, none for all of them.
    program: Option<String>,
    connection: Option<(Client, Desk)>,
    loopbacks: HashMap<u32, Loopback>,
    failed: HashMap<u32, Instant>,
    mixer: Mixer,
}

impl Recorder {
    fn forget(&mut self, is_over: impl Fn(u32, &Loopback) -> bool) {
        let over: Vec<u32> = self
            .loopbacks
            .iter()
            .filter(|(id, loopback)| is_over(**id, loopback))
            .map(|(id, _)| *id)
            .collect();

        for id in over {
            self.loopbacks.remove(&id);
            self.mixer.remove(id);
        }
    }

    fn look(&mut self) {
        let (client, mut desk) = match self.connection.take().map_or_else(connect, Ok) {
            Ok(connection) => connection,
            Err(error) => return log::warn!("share: no sound system: {error}"),
        };
        let wanted: HashMap<u32, Program> = match streams(&mut desk) {
            Ok(streams) => streams
                .into_iter()
                .filter(|(_, found)| self.program.as_ref().is_none_or(|id| *id == found.id))
                .collect(),
            // it was restarted, the next look connects again
            Err(error) => {
                log::warn!("share: could not list the programs with sound: {error}");
                self.forget(|_, _| true);

                return;
            }
        };
        let ids: HashSet<u32> = wanted.keys().copied().collect();

        self.failed.retain(|_, at| at.elapsed() < RETRY_AFTER);
        self.forget(|id, loopback| loopback.is_gone || !ids.contains(&id));

        for (id, program) in wanted {
            if self.loopbacks.contains_key(&id) || self.failed.contains_key(&id) {
                continue;
            }

            match Loopback::open(&client, id) {
                Ok(loopback) => {
                    log::info!("share: sound of {} ({id})", program.title);
                    self.loopbacks.insert(id, loopback);
                }
                Err(error) => {
                    log::warn!("share: no sound of {} ({id}): {error}", program.title);
                    self.failed.insert(id, Instant::now());
                }
            }
        }

        self.connection = Some((client, desk));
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
                self.mixer.push(*id, loopback.read().into_iter());
            }

            if let Some(sound) = pace.due().and_then(|frames| self.mixer.mix(frames)) {
                mailbox.push_audio(&sound);
            }
        }
    }
}

/// `program` is what the user chose, none for every one but Sharkord.
pub fn start(mailbox: Arc<Mailbox>, program: Option<String>) -> Result<(), String> {
    let connection = connect()?;

    std::thread::Builder::new()
        .name("share-audio".into())
        .spawn(move || {
            Recorder {
                program,
                connection: Some(connection),
                loopbacks: HashMap::new(),
                failed: HashMap::new(),
                mixer: Mixer::default(),
            }
            .run(&mailbox);
        })
        .map(|_| ())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    fn player(stream: &[(&str, &str)], client: &[(&str, &str)]) -> Player {
        let props = |list: &[(&str, &str)]| {
            let mut props = Props::new();

            for (name, value) in list {
                props.set_bytes(
                    CString::new(*name).unwrap(),
                    CString::new(*value).unwrap().as_bytes_with_nul(),
                );
            }

            props
        };
        let input = SinkInputInfo {
            client_index: Some(1),
            props: props(stream),
            ..Default::default()
        };
        let client = ClientInfo {
            props: props(client),
            ..Default::default()
        };

        Player::new(&input, Some(&client))
    }

    #[test]
    fn names_programs() {
        let program = player(
            &[("media.name", "x")],
            &[
                ("application.name", "Firefox"),
                ("application.process.binary", "firefox"),
            ],
        );

        assert_eq!(program.program().unwrap().title, "Firefox");
        assert!(!program.is_ours());

        let program = player(
            &[("application.name", "Chromium")],
            &[("application.process.binary", "Discord")],
        );

        assert_eq!(program.program().unwrap().title, "Chromium (Discord)");
        assert!(player(&[], &[]).program().is_none());
    }

    #[test]
    fn never_takes_sharkord() {
        let own = std::process::id().to_string();

        assert!(player(&[("application.name", "Chromium")], &[(OWN_MARK, "1")]).is_ours());
        assert!(player(&[(OWN_MARK, "1")], &[]).is_ours());
        assert!(player(
            &[("application.name", "Chromium")],
            &[("application.process.binary", "Sharkord")]
        )
        .is_ours());
        assert!(player(
            &[("application.name", "x"), ("application.process.id", &own)],
            &[]
        )
        .is_ours());
    }

    #[test]
    fn never_takes_what_has_other_programs_in_it() {
        assert!(player(&[("application.name", "EasyEffects")], &[]).is_ours());
        assert!(player(
            &[("application.name", "x"), ("node.link-group", "loopback-1")],
            &[]
        )
        .is_ours());

        let mut loopback = player(&[("application.name", "x")], &[]);

        loopback.is_of_module = true;
        assert!(loopback.is_ours());
    }
}
