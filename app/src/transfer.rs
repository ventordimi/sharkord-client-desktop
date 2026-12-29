//! Carries everything over: the servers with their logins, the settings, who is
//! linked to whom, the plugins and what their programs keep. To or from a phone,
//! which reads a QR code here and then talks to this computer directly, or by way
//! of a file. Both are sealed the same way, see `bundle.rs`.

use crate::bundle::{self, Key, Reader, Secret, Writer};
use crate::companion;
use crate::downloads;
use crate::pages;
use crate::paths;
use crate::plugins;
use crate::requests;
use crate::servers;
use crate::shared::{self, Link, Theme, Values};
use crate::state::{publish, AppState};
use crate::store::Server;
use crate::views::SHELL;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

/// How long a code can be used.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
const MAX_HEAD: usize = 8 * 1024;
const MAX_SIZE: u64 = 16 * 1024 * 1024 * 1024;
const DATA: &str = "data.json";
const MAX_DATA: u64 = 200 * 1024 * 1024;
/// Held by the program while it runs, and made anew.
const LOCK_FILE: &str = "accounts.lock";

/// The file as it is written. A phone has settings of its own, those are left out.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Data {
    version: u32,
    from: String,
    servers: Vec<Server>,
    language: Option<String>,
    shared: Values,
    theme: Theme,
    links: Vec<Link>,
    /// The enabled ones.
    plugins: Vec<String>,
    /// The tokens of the servers, by server. Never a password.
    logins: HashMap<String, String>,
    /// Saved in the app itself, see `ui/src/messages/saved.js`.
    notes: Vec<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// This computer gives.
    Send,
    Receive,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    from: String,
    servers: usize,
    links: usize,
    plugins: usize,
    /// Accounts of plugins came along.
    accounts: bool,
    /// There were accounts already, which stay as they are.
    kept_accounts: bool,
    /// Plugins whose program could not be had for this system.
    incomplete: Vec<String>,
}

#[derive(Default)]
pub struct Transfers(Mutex<Option<oneshot::Sender<()>>>);

impl Transfers {
    /// Ends the one before.
    fn begin(&self) -> oneshot::Receiver<()> {
        let (stop, stopped) = oneshot::channel();

        *self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(stop);

        stopped
    }

    pub fn cancel(&self) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
    }
}

/// A file that goes with this.
struct Temporary(PathBuf);

impl Temporary {
    fn new() -> io::Result<Self> {
        let folder = paths::local().join("transfer");
        let name: [u8; 8] = bundle::random()?;

        fs::create_dir_all(&folder)?;

        Ok(Temporary(folder.join(URL_SAFE_NO_PAD.encode(name))))
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn device_name() -> String {
    ["COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .or_else(|| fs::read_to_string("/etc/hostname").ok())
        .map(|name| name.trim().chars().take(40).collect::<String>())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Sharkord".into())
}

// giving

/// Every file below a folder, by the way to it with slashes.
fn walk(folder: &Path, inside: &str, found: &mut Vec<(String, PathBuf)>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let way = if inside.is_empty() {
            name
        } else {
            format!("{inside}/{name}")
        };

        match entry.file_type() {
            Ok(kind) if kind.is_dir() => walk(&entry.path(), &way, found),
            Ok(kind) if kind.is_file() => found.push((way, entry.path())),
            _ => {}
        }
    }
}

async fn logins(app: &AppHandle, servers: &[Server]) -> HashMap<String, String> {
    let connected: HashSet<String> = app
        .state::<AppState>()
        .pages()
        .iter()
        .filter(|(_, page)| page.connection.as_deref() == Some("connected"))
        .map(|(id, _)| id.clone())
        .collect();
    let mut found = HashMap::new();

    for server in servers.iter().filter(|server| connected.contains(&server.id)) {
        if let Ok(Value::String(token)) = requests::ask(app, &server.id, "login", json!({})).await {
            found.insert(server.id.clone(), token);
        }
    }

    found
}

fn write(path: &Path, secret: &Secret, data: &Data, plugins: &[String]) -> io::Result<()> {
    let mut writer = Writer::new(BufWriter::new(File::create(path)?), secret)?;
    let text = serde_json::to_vec(data)?;

    writer.add(DATA, text.len() as u64, &text[..])?;

    for plugin in plugins {
        let mut files = Vec::new();

        walk(&plugins::folder_of(plugin), "", &mut files);

        // the program is for this system, the other one gets its own
        for (way, path) in files.iter().filter(|(way, _)| !way.starts_with("bin/")) {
            add(&mut writer, &format!("plugin/{plugin}/{way}"), path)?;
        }

        files.clear();
        walk(&companion::accounts(plugin), "", &mut files);

        for (way, path) in files.iter().filter(|(way, _)| way != LOCK_FILE) {
            add(&mut writer, &format!("accounts/{plugin}/{way}"), path)?;
        }
    }

    writer.finish()?;

    Ok(())
}

fn add<W: Write>(writer: &mut Writer<W>, name: &str, path: &Path) -> io::Result<()> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();

    writer.add(name, size, BufReader::new(file))
}

/// Everything into the file at `path`. The programs of the plugins rest meanwhile.
async fn give(app: &AppHandle, path: &Path, secret: Secret<'_>, notes: Vec<Value>) -> Result<(), String> {
    let state = app.state::<AppState>();
    let saved = state.store().saved().clone();
    let data = Data {
        version: 1,
        from: device_name(),
        logins: logins(app, &saved.servers).await,
        servers: saved.servers,
        language: saved.settings.language,
        shared: saved.shared,
        theme: saved.theme,
        links: saved.links,
        plugins: saved.plugins,
        notes,
    };
    let plugins: Vec<String> = data.plugins.clone();
    let key;
    let password;
    let is_key = match secret {
        Secret::Key(given) => {
            key = *given;
            password = String::new();
            true
        }
        Secret::Password(given) => {
            key = Key::default();
            password = given.to_string();
            false
        }
    };
    let (handle, path) = (app.clone(), path.to_path_buf());

    tauri::async_runtime::spawn_blocking(move || {
        let state = handle.state::<AppState>();
        let _rest = state.companions.rest();
        let secret = if is_key {
            Secret::Key(&key)
        } else {
            Secret::Password(&password)
        };

        write(&path, &secret, &data, &plugins)
    })
    .await
    .map_err(text)?
    .map_err(text)
}

// taking

/// Only names that lead down into the folder.
fn safe_way(way: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = way.split('/').collect();
    let is_fine = |part: &&str| {
        !part.is_empty()
            && !part.starts_with("..")
            && *part != "."
            && !part.contains(['\\', ':', '\0'])
            && !part.ends_with(['.', ' '])
    };

    (parts.len() <= 12 && parts.iter().all(is_fine)).then(|| parts.iter().collect())
}

fn has_accounts(folder: &Path) -> bool {
    fs::read_to_string(folder.join("accounts.toml")).is_ok_and(|text| text.contains("[[accounts]]"))
}

/// The folders may be on different disks.
fn move_folder(from: &Path, to: &Path) -> io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }

    let mut files = Vec::new();

    walk(from, "", &mut files);

    for (way, path) in files {
        let target = to.join(way);

        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder)?;
        }

        fs::copy(path, target)?;
    }

    Ok(())
}

struct Taken {
    data: Data,
    new_plugins: Vec<String>,
    accounts: bool,
    kept_accounts: bool,
}

/// First beside what is there. Nothing changes when the file turns out to be broken.
fn read(path: &Path, secret: &Secret, beside: &Path) -> io::Result<Data> {
    let mut data = None;

    Reader::new(BufReader::new(File::open(path)?), secret)?.each(|name, size, content| {
        if name == DATA {
            if size > MAX_DATA {
                return Err(io::ErrorKind::InvalidData.into());
            }

            data = Some(serde_json::from_reader(content)?);

            return Ok(());
        }

        let Some((kind @ ("plugin" | "accounts"), rest)) = name.split_once('/') else {
            return Ok(());
        };
        let is_of_plugin = rest.split_once('/').is_some_and(|(id, _)| plugins::is_id(id));
        let Some(way) = safe_way(rest).filter(|_| is_of_plugin) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let target = beside.join(kind).join(way);

        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder)?;
        }

        io::copy(content, &mut File::create(target)?)?;

        Ok(())
    })?;

    data.ok_or_else(|| io::ErrorKind::InvalidData.into())
}

fn put_in_place(data: Data, beside: &Path) -> io::Result<Taken> {
    let ids = |kind: &str| -> Vec<String> {
        fs::read_dir(beside.join(kind))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect()
    };
    let mut taken = Taken {
        data,
        new_plugins: Vec::new(),
        accounts: false,
        kept_accounts: false,
    };

    for id in ids("plugin") {
        let target = plugins::folder_of(&id);

        if !target.exists() && plugins::check(&beside.join("plugin").join(&id), &id) {
            if let Some(folder) = target.parent() {
                fs::create_dir_all(folder)?;
            }

            move_folder(&beside.join("plugin").join(&id), &target)?;
            taken.new_plugins.push(id);
        }
    }

    for id in ids("accounts") {
        let target = companion::accounts(&id);

        if has_accounts(&target) {
            taken.kept_accounts = true;
            continue;
        }

        let _ = fs::remove_dir_all(&target);

        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder)?;
        }

        move_folder(&beside.join("accounts").join(&id), &target)?;
        taken.accounts = true;
    }

    Ok(taken)
}

async fn take(app: &AppHandle, path: &Path, secret: Secret<'_>) -> Result<Summary, String> {
    let key;
    let password;
    let is_key = match secret {
        Secret::Key(given) => {
            key = *given;
            password = String::new();
            true
        }
        Secret::Password(given) => {
            key = Key::default();
            password = given.to_string();
            false
        }
    };
    let (handle, path) = (app.clone(), path.to_path_buf());
    let taken = tauri::async_runtime::spawn_blocking(move || -> Result<Taken, String> {
        let secret = if is_key {
            Secret::Key(&key)
        } else {
            Secret::Password(&password)
        };
        let beside = Temporary::new().map_err(text)?;
        let result = read(&path, &secret, &beside.0)
            .map_err(|error| {
                log::warn!("could not read what was carried over: {error}");

                match error.kind() {
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => {
                        "transfer-broken".to_string()
                    }
                    _ => error.to_string(),
                }
            })
            .and_then(|data| {
                let state = handle.state::<AppState>();
                let _rest = state.companions.rest();

                put_in_place(data, &beside.0).map_err(text)
            });
        let _ = fs::remove_dir_all(&beside.0);

        result
    })
    .await
    .map_err(text)??;

    Ok(adopt(app, taken).await)
}

/// Adds to what is there, what the user has on this computer stays.
async fn adopt(app: &AppHandle, taken: Taken) -> Summary {
    let state = app.state::<AppState>();
    let Taken {
        data,
        new_plugins,
        accounts,
        kept_accounts,
    } = taken;
    let mut summary = Summary {
        from: data.from.chars().take(40).collect(),
        accounts,
        kept_accounts,
        plugins: new_plugins.len(),
        ..Default::default()
    };
    // someone in an account that did not come along is somebody else here
    let links: Vec<Link> = data
        .links
        .into_iter()
        .filter(|link| !kept_accounts || link.members.iter().all(|member| !member.server_id.contains(':')))
        .collect();
    let is_first = state.store().saved().servers.is_empty();

    state.store().update(|saved| {
        for server in data.servers {
            if crate::address::parse(&server.url).as_deref() == Some(server.url.as_str()) && saved.add(server)
            {
                summary.servers += 1;
            }
        }

        let before = saved.links.len();
        let all = std::mem::take(&mut saved.links)
            .into_iter()
            .chain(links)
            .collect();

        saved.links = shared::tidy_links(all);
        summary.links = saved.links.len().saturating_sub(before);

        if is_first {
            saved.settings.language = data.language.or(saved.settings.language.take());
            saved.theme = data.theme.clone();
            saved.selected_id = saved.servers.first().map(|server| server.id.clone());
        }
    });
    state.logins().extend(data.logins);

    if is_first {
        crate::commands::share_values(app, None, data.shared, false);
        pages::send_to_others(app, None, "theme", &data.theme);
    }

    for id in data.plugins {
        if new_plugins.contains(&id) {
            if let Err(error) = plugins::complete(&id).await {
                log::warn!("{id} has no program for this system: {error}");
                summary.incomplete.push(id);
                continue;
            }

            plugins::set_enabled(app, &id, true);
        }
    }

    if !data.notes.is_empty() {
        let _ = app.emit_to(SHELL, "notes", &data.notes);
    }

    publish(app);

    let selected = state.store().saved().selected_id.clone();

    if let Some(id) = selected.filter(|_| is_first) {
        state.views().select(Some(id));
    }

    let app = app.clone();

    tauri::async_runtime::spawn(async move { servers::load_all(&app).await });

    summary
}

// by a file

fn upload() -> PathBuf {
    paths::local().join("transfer").join("backup")
}

/// Puts a file into the folder for downloads, and tells where.
pub async fn back_up(app: &AppHandle, password: &str, notes: Vec<Value>) -> Result<String, String> {
    if password.chars().count() < 4 {
        return Err("transfer-password".into());
    }

    let temporary = Temporary::new().map_err(text)?;

    give(app, &temporary.0, Secret::Password(password), notes).await?;

    let (handle, source) = (app.clone(), temporary.0.clone());

    tauri::async_runtime::spawn_blocking(move || {
        downloads::save_copy(
            &handle,
            &source,
            Path::new(&format!("Sharkord {}.sharkord", today())),
        )
        .map(|path| path.to_string_lossy().into_owned())
    })
    .await
    .map_err(text)?
    .map_err(text)
}

/// The date in UTC, as the name of the file. From the days since 1970.
fn today() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_secs())
        .unwrap_or_default();

    date((seconds / 86_400) as i64)
}

fn date(days: i64) -> String {
    let days = days + 719_468;
    let era = days / 146_097;
    let of_era = days % 146_097;
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };

    format!(
        "{:04}-{month:02}-{day:02}",
        era * 400 + year + i64::from(month <= 2)
    )
}

pub fn take_part(part: &[u8], is_first: bool) -> io::Result<()> {
    let path = upload();

    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }

    File::options()
        .create(true)
        .write(true)
        .append(!is_first)
        .truncate(is_first)
        .open(path)?
        .write_all(part)
}

pub async fn restore(app: &AppHandle, password: &str) -> Result<Summary, String> {
    let file = Temporary(upload());

    take(app, &file.0, Secret::Password(password)).await
}

// by a QR code

/// Where a phone in the same network reaches this computer.
fn addresses() -> Vec<Ipv4Addr> {
    let mut found: Vec<Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|interface| match interface.ip() {
            IpAddr::V4(address) if !address.is_loopback() && !address.is_link_local() => Some(address),
            _ => None,
        })
        .collect();

    // those of a home network first, the others may be of virtual machines
    found.sort_by_key(|address| match address.octets() {
        [192, 168, ..] => 0,
        [10, ..] => 1,
        _ => 2,
    });
    found.truncate(6);

    found
}

/// Waits for a phone. The answer is what the QR code says.
pub async fn offer(app: &AppHandle, direction: Direction, notes: Vec<Value>) -> Result<String, String> {
    let stopped = app.state::<AppState>().transfers.begin();
    let key: Key = bundle::random().map_err(text)?;
    let file = Temporary::new().map_err(text)?;

    if direction == Direction::Send {
        give(app, &file.0, Secret::Key(&key), notes).await?;
    }

    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))
        .await
        .map_err(text)?;
    let port = listener.local_addr().map_err(text)?.port();
    let addresses: Vec<String> = addresses().iter().map(Ipv4Addr::to_string).collect();

    if addresses.is_empty() {
        return Err("transfer-no-network".into());
    }

    let code = url::Url::parse_with_params(
        "sharkord://transfer",
        [
            // from where the phone stands
            (
                "m",
                if direction == Direction::Send {
                    "get"
                } else {
                    "put"
                },
            ),
            ("p", &port.to_string()),
            ("k", &URL_SAFE_NO_PAD.encode(key)),
            ("a", &addresses.join(",")),
            ("n", &device_name()),
        ],
    )
    .map_err(text)?;
    let app = app.clone();

    tauri::async_runtime::spawn(async move {
        let result = tokio::select! {
            result = tokio::time::timeout(PATIENCE, serve(&app, &listener, &key, &file.0, direction)) => result,
            // another one began, or the screen was closed
            _ = stopped => return,
        };
        let (phase, value) = match result {
            Ok(Ok(summary)) => ("done", json!(summary)),
            Ok(Err(error)) => ("failed", json!(error)),
            Err(_) => ("expired", Value::Null),
        };
        let _ = app.emit_to(SHELL, "transfer", json!({ "phase": phase, "value": value }));
    });

    Ok(code.into())
}

struct Asked {
    method: String,
    path: String,
    length: u64,
    /// What came along with the head.
    rest: Vec<u8>,
}

async fn read_head(stream: &mut TcpStream) -> Option<Asked> {
    let mut head = Vec::new();
    let mut buffer = [0; 1024];

    loop {
        let count = stream.read(&mut buffer).await.ok().filter(|count| *count > 0)?;

        head.extend_from_slice(&buffer[..count]);

        if let Some(end) = head.windows(4).position(|part| part == b"\r\n\r\n") {
            let rest = head.split_off(end + 4);
            let text = String::from_utf8(head).ok()?;
            let mut lines = text.lines();
            let mut first = lines.next()?.split(' ');
            let length = lines
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse().ok())
                .unwrap_or_default();

            return Some(Asked {
                method: first.next()?.into(),
                path: first.next()?.into(),
                length,
                rest,
            });
        }

        if head.len() > MAX_HEAD {
            return None;
        }
    }
}

async fn reply(stream: &mut TcpStream, status: &str, body: &str) {
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(answer.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn serve(
    app: &AppHandle,
    listener: &TcpListener,
    key: &Key,
    file: &Path,
    direction: Direction,
) -> Result<Summary, String> {
    let path = format!("/{}", bundle::token(key));

    loop {
        let (mut stream, _) = listener.accept().await.map_err(text)?;
        // someone who only connects does not hold up the phone
        let Ok(Some(asked)) = tokio::time::timeout(Duration::from_secs(5), read_head(&mut stream)).await
        else {
            continue;
        };
        let is_known = asked.path == path;

        match (asked.method.as_str(), direction) {
            // the phone tries each address with this
            ("HEAD", _) if is_known => reply(&mut stream, "200 OK", "").await,
            ("GET", Direction::Send) if is_known => {
                tell(app, "running");

                match send(&mut stream, file).await {
                    Ok(()) => return Ok(Summary::default()),
                    Err(error) => log::warn!("the phone did not get everything: {error}"),
                }
            }
            ("PUT", Direction::Receive) if is_known && asked.length <= MAX_SIZE => {
                tell(app, "running");

                if let Err(error) = receive(&mut stream, file, asked).await {
                    log::warn!("the phone did not send everything: {error}");
                    continue;
                }

                let result = take(app, file, Secret::Key(key)).await;

                match &result {
                    Ok(summary) => reply(&mut stream, "200 OK", &json!(summary).to_string()).await,
                    Err(_) => reply(&mut stream, "400 Bad Request", "{}").await,
                }

                return result;
            }
            _ => reply(&mut stream, "404 Not Found", "").await,
        }
    }
}

fn tell(app: &AppHandle, phase: &str) {
    let _ = app.emit_to(SHELL, "transfer", json!({ "phase": phase, "value": null }));
}

async fn send(stream: &mut TcpStream, path: &Path) -> io::Result<()> {
    let mut file = tokio::fs::File::open(path).await?;
    let size = file.metadata().await?.len();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
    );

    stream.write_all(head.as_bytes()).await?;
    tokio::io::copy(&mut file, stream).await?;
    stream.shutdown().await?;

    // the other side closes once it has everything
    let mut end = [0; 1];
    let _ = tokio::time::timeout(Duration::from_secs(30), stream.read(&mut end)).await;

    Ok(())
}

async fn receive(stream: &mut TcpStream, path: &Path, asked: Asked) -> io::Result<()> {
    let mut file = tokio::fs::File::create(path).await?;
    let start = asked.rest.len() as u64;

    file.write_all(&asked.rest).await?;

    let count = tokio::io::copy(&mut stream.take(asked.length.saturating_sub(start)), &mut file).await?;

    file.flush().await?;

    if start + count < asked.length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }

    Ok(())
}

/// Reads all of a source, for tests and small files.
#[cfg(test)]
fn all(mut source: impl io::Read) -> Vec<u8> {
    let mut bytes = Vec::new();

    source.read_to_end(&mut bytes).unwrap();

    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ways_lead_nowhere_else() {
        for way in [
            "a/../b",
            "/etc/passwd",
            "a//b",
            "c:/x",
            "a\\b",
            "..",
            "a/.",
            "a/b.",
        ] {
            assert!(safe_way(way).is_none(), "{way}");
        }

        assert_eq!(
            safe_way("a/dc.db-blobs/x.png").unwrap(),
            Path::new("a/dc.db-blobs/x.png")
        );
    }

    #[test]
    fn knows_the_date() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(19_782), "2024-02-29");
        assert_eq!(date(20_815), "2026-12-28");
    }

    #[test]
    fn nothing_is_taken_from_a_broken_file() {
        let folder = std::env::temp_dir().join(format!("sharkord-transfer-{}", std::process::id()));
        let (file, beside) = (folder.join("file"), folder.join("beside"));
        let secret = Secret::Password("word");

        fs::create_dir_all(&folder).unwrap();

        let mut writer = Writer::new(File::create(&file).unwrap(), &secret).unwrap();
        let data = br#"{"version":1,"from":"PC","unknown":1,"links":[]}"#;

        writer.add(DATA, data.len() as u64, &data[..]).unwrap();
        writer.add("accounts/delta-chat/a/dc.db", 2, &b"db"[..]).unwrap();
        writer.add("something/else", 2, &b"xx"[..]).unwrap();
        writer.finish().unwrap();

        assert_eq!(read(&file, &secret, &beside).unwrap().from, "PC");
        assert_eq!(
            all(File::open(beside.join("accounts/delta-chat/a/dc.db")).unwrap()),
            b"db"
        );
        assert!(read(&file, &Secret::Password("other"), &beside).is_err());

        let mut writer = Writer::new(File::create(&file).unwrap(), &secret).unwrap();

        writer.add("plugin/delta-chat/../../x", 2, &b"db"[..]).unwrap();
        writer.finish().unwrap();
        assert!(read(&file, &secret, &beside).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }
}
