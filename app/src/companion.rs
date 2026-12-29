//! The program a plugin brings along for the app, such as the core of Delta
//! Chat. It runs next to the app and is asked over its standard input and
//! output, one line of JSON-RPC each. It ends when that input does, so with the
//! app. The part of the plugin in the app's own screens speaks to it, this only
//! passes on what they say. Every plugin has a folder of its own for its data.

use crate::downloads;
use crate::paths;
use crate::plugins::{self, Program};
use crate::state::AppState;
use crate::views::SHELL;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::http::{header, Request, Response, StatusCode};
use tauri::{AppHandle, Emitter, Manager, UriSchemeContext, UriSchemeResponder};
use tokio::sync::oneshot;
use url::Url;

pub const SCHEME: &str = "plugin";

/// A part of a film at a time, it is asked for again.
const MAX_PART: u64 = 4 * 1024 * 1024;
/// How long a program has to finish once nobody needs it.
const FAREWELL: Duration = Duration::from_secs(5);

type Answer = Result<Value, String>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the program of a plugin keeps. It stays when the plugin is removed.
fn data(plugin: &str) -> PathBuf {
    paths::local().join("plugin-data").join(plugin)
}

/// Where it was told to keep them.
pub fn accounts(plugin: &str) -> PathBuf {
    adopt_old_data(plugin);

    data(plugin).join("accounts")
}

/// Files on their way into the program, which copies them.
fn outgoing(plugin: &str) -> PathBuf {
    paths::local().join("plugin-outgoing").join(plugin)
}

/// Version 0.8.0 had Delta Chat built in.
fn adopt_old_data(plugin: &str) {
    let old = paths::local().join("deltachat");

    if plugin == "delta-chat" && old.exists() && !data(plugin).exists() {
        let _ = fs::create_dir_all(paths::local().join("plugin-data"));

        if let Err(error) = fs::rename(&old, data(plugin)) {
            log::error!("the accounts of Delta Chat stay where they were: {error}");
        }
    }
}

struct Core {
    /// None once it was told to end.
    input: Mutex<Option<ChildStdin>>,
    child: Mutex<Child>,
    /// Who waits for which answer. None once the program is gone.
    waiting: Mutex<Option<HashMap<u64, oneshot::Sender<Answer>>>>,
    next: AtomicU64,
}

impl Core {
    fn start(plugin: &str, path: &Path, program: &Program) -> Result<Arc<Self>, String> {
        adopt_old_data(plugin);
        fs::create_dir_all(data(plugin)).map_err(|error| error.to_string())?;
        // what an earlier run left behind
        let _ = fs::remove_dir_all(outgoing(plugin));

        let mut command = Command::new(path);

        command
            .current_dir(data(plugin))
            .env(&program.data_variable, data(plugin).join("accounts"))
            .env("RUST_LOG", "warn")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // no console window
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);

        let mut child = command
            .spawn()
            .map_err(|error| format!("{plugin} does not start: {error}"))?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(format!("{plugin} does not listen"));
        };
        let core = Arc::new(Core {
            input: Mutex::new(Some(input)),
            child: child.into(),
            waiting: Mutex::new(Some(HashMap::new())),
            next: AtomicU64::new(1),
        });

        let reader = core.clone();
        let name = plugin.to_string();

        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                reader.receive(&line);
            }

            log::info!("the program of {name} has ended");
            // whoever waits learns it by the sender that is gone
            lock(&reader.waiting).take();
            let _ = lock(&reader.child).wait();
        });

        Ok(core)
    }

    /// Waits, its files can be replaced then.
    fn end(&self) {
        lock(&self.input).take();

        for _ in 0..FAREWELL.as_millis() / 50 {
            if !self.is_running() {
                return;
            }

            std::thread::sleep(Duration::from_millis(50));
        }

        let _ = lock(&self.child).kill();
    }

    fn is_running(&self) -> bool {
        lock(&self.waiting).is_some()
    }

    fn receive(&self, line: &str) {
        let Ok(mut message) = serde_json::from_str::<Value>(line) else {
            log::warn!("a program said something that is no JSON");

            return;
        };
        let Some(id) = message["id"].as_u64() else {
            return;
        };
        let answer = match message.get("error") {
            Some(error) => Err(error["message"].as_str().unwrap_or("unknown error").to_string()),
            None => Ok(message["result"].take()),
        };
        let sender = lock(&self.waiting)
            .as_mut()
            .and_then(|waiting| waiting.remove(&id));

        if let Some(sender) = sender {
            let _ = sender.send(answer);
        }
    }

    async fn ask(self: &Arc<Self>, method: &str, params: Value) -> Answer {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        let mut line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();

        line.push('\n');

        match lock(&self.waiting).as_mut() {
            Some(waiting) => waiting.insert(id, sender),
            None => return Err("the program is not running".into()),
        };

        let core = self.clone();

        // the core reads as it gets to it
        tauri::async_runtime::spawn_blocking(move || {
            let mut input = lock(&core.input);
            let input = input.as_mut().ok_or(std::io::ErrorKind::BrokenPipe)?;

            input.write_all(line.as_bytes()).and_then(|()| input.flush())
        })
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;

        receiver
            .await
            .unwrap_or_else(|_| Err("the program has ended".into()))
    }
}

/// By the plugin each belongs to.
#[derive(Default)]
pub struct Companions(Mutex<HashMap<String, Arc<Core>>>);

/// No program runs as long as this is there, and none is started.
pub struct Rest<'a>(#[allow(dead_code)] MutexGuard<'a, HashMap<String, Arc<Core>>>);

impl Companions {
    /// Starts it when it does not run, also after it broke down.
    fn core(&self, app: &AppHandle, plugin: &str) -> Result<Arc<Core>, String> {
        let mut running = lock(&self.0);

        if let Some(core) = running.get(plugin).filter(|core| core.is_running()) {
            return Ok(core.clone());
        }

        let (path, program) = plugins::program(app, plugin).ok_or("this plugin has no program")?;
        let core = Core::start(plugin, &path, &program)?;

        log::info!("the program of {plugin} is started");

        if let Some(method) = program.events {
            tauri::async_runtime::spawn(pass_events(app.clone(), plugin.to_string(), core.clone(), method));
        }
        running.insert(plugin.to_string(), core.clone());

        Ok(core)
    }

    /// Their files can be copied then. Whoever asks one waits until this is over.
    pub fn rest(&self) -> Rest<'_> {
        let mut running = lock(&self.0);

        for (_, core) in running.drain() {
            core.end();
        }

        Rest(running)
    }

    /// Before its files change, or when the plugin is turned off.
    pub fn end(&self, plugin: &str) {
        let core = lock(&self.0).remove(plugin);

        if let Some(core) = core {
            core.end();
        }
    }
}

/// `method` answers with the next events as soon as there are some.
async fn pass_events(app: AppHandle, plugin: String, core: Arc<Core>, method: String) {
    while let Ok(events) = core.ask(&method, json!([])).await {
        let _ = app.emit_to(
            SHELL,
            "plugin-events",
            json!({ "plugin": plugin, "events": events }),
        );
    }

    // the plugin asks anew, which starts it again
    let _ = app.emit_to(SHELL, "plugin-ended", json!({ "plugin": plugin }));
}

pub async fn call(app: &AppHandle, plugin: &str, method: &str, params: Value) -> Answer {
    let (handle, name) = (app.clone(), plugin.to_string());
    let core = tauri::async_runtime::spawn_blocking(move || {
        handle.state::<AppState>().companions.core(&handle, &name)
    })
    .await
    .map_err(|error| error.to_string())??;

    core.ask(method, params).await
}

/// Only what the program of the plugin keeps.
pub fn own_file(plugin: &str, path: &Path) -> Option<PathBuf> {
    let folder = plugins::is_id(plugin)
        .then(|| data(plugin))?
        .canonicalize()
        .ok()?;
    let path = path.canonicalize().ok()?;

    (path.starts_with(folder) && path.is_file()).then_some(path)
}

fn is_file_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Takes a file from the screens in parts, `id` names it. The answer is where it lies.
pub fn take_part(plugin: &str, id: &str, name: &str, part: &[u8], is_first: bool) -> Result<PathBuf, String> {
    if !plugins::is_id(plugin) || !is_file_id(id) {
        return Err("no such file".into());
    }

    let folder = outgoing(plugin).join(id);
    let name = Path::new(name).file_name().ok_or("the file has no name")?;
    let path = folder.join(name);

    fs::create_dir_all(&folder)
        .and_then(|()| {
            fs::File::options()
                .create(true)
                .write(true)
                .append(!is_first)
                .truncate(is_first)
                .open(&path)
        })
        .and_then(|mut file| file.write_all(part))
        .map_err(|error| error.to_string())?;

    Ok(path)
}

pub fn drop_file(plugin: &str, id: &str) {
    if plugins::is_id(plugin) && is_file_id(id) {
        let _ = fs::remove_dir_all(outgoing(plugin).join(id));
    }
}

/// Copies something the program keeps into the user's folder for downloads.
pub fn save(app: &AppHandle, plugin: &str, path: &Path, name: &str) -> Result<(), String> {
    let source = own_file(plugin, path).ok_or("no such file")?;

    downloads::save_copy(app, &source, Path::new(name))
        .map(drop)
        .map_err(|error| error.to_string())
}

fn kind_of(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        _ => "application/octet-stream",
    }
}

/// `bytes=5-`, `bytes=5-9`: the first and the last byte.
fn parse_range(range: &str, size: u64) -> Option<(u64, u64)> {
    let (first, last) = range.strip_prefix("bytes=")?.split_once('-')?;
    let first: u64 = first.parse().ok()?;
    let last = last.parse().unwrap_or(u64::MAX).min(size.checked_sub(1)?);

    (first <= last).then_some((first, last.min(first + MAX_PART - 1)))
}

/// A script or a style of the plugin's part for the app.
fn code(app: &AppHandle, plugin: &str, name: &str) -> std::io::Result<Response<Vec<u8>>> {
    let bytes = plugins::app_file(app, plugin, name).ok_or(std::io::ErrorKind::NotFound)?;
    let kind = if name.ends_with(".css") {
        "text/css"
    } else {
        "text/javascript"
    };

    Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(header::CACHE_CONTROL, "no-store")
        .body(bytes)
        .map_err(std::io::Error::other)
}

fn kept_file(plugin: &str, path: &Path, range: Option<&str>) -> std::io::Result<Response<Vec<u8>>> {
    let path = own_file(plugin, path).ok_or(std::io::ErrorKind::NotFound)?;
    let mut file = fs::File::open(&path)?;
    let size = file.metadata()?.len();
    let response = Response::builder()
        .header(header::CONTENT_TYPE, kind_of(&path))
        .header(header::ACCEPT_RANGES, "bytes")
        .header("X-Content-Type-Options", "nosniff")
        // for the copy of a picture, only the app's own screens get here
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        // what people send must not run
        .header(header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox");
    let mut body = Vec::new();
    let response = match range.and_then(|range| parse_range(range, size)) {
        Some((first, last)) => {
            file.seek(SeekFrom::Start(first))?;
            file.take(last - first + 1).read_to_end(&mut body)?;
            response
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_RANGE, format!("bytes {first}-{last}/{size}"))
        }
        None => {
            file.read_to_end(&mut body)?;
            response
        }
    };

    response.body(body).map_err(std::io::Error::other)
}

/// `http://plugin.localhost/<plugin>/app/<turn>/<file>` is its code, with another
/// turn it starts anew,
/// `http://plugin.localhost/<plugin>/data?path=<file>` what its program keeps.
fn find(app: &AppHandle, uri: &str, range: Option<&str>) -> std::io::Result<Response<Vec<u8>>> {
    let not_found = || std::io::Error::from(std::io::ErrorKind::NotFound);
    let url = Url::parse(uri).map_err(|_| not_found())?;
    let parts: Vec<_> = url.path_segments().ok_or_else(not_found)?.collect();

    match parts[..] {
        [plugin, "app", _, name] => code(app, plugin, name),
        [plugin, "data"] => {
            let (_, path) = url
                .query_pairs()
                .find(|(name, _)| name == "path")
                .ok_or_else(not_found)?;

            kept_file(plugin, Path::new(path.as_ref()), range)
        }
        _ => Err(not_found()),
    }
}

pub fn answer(
    context: UriSchemeContext<'_, tauri::DynRuntime>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = context.app_handle().clone();
    let is_shell = context.webview_label() == SHELL;

    tauri::async_runtime::spawn_blocking(move || {
        let range = request
            .headers()
            .get(header::RANGE)
            .and_then(|range| range.to_str().ok());
        let response = if is_shell {
            find(&app, &request.uri().to_string(), range).ok()
        } else {
            None
        };
        let response = response.unwrap_or_else(|| {
            let mut response = Response::new(Vec::new());

            *response.status_mut() = StatusCode::NOT_FOUND;

            response
        });

        responder.respond(response);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_parts_a_player_asks_for() {
        assert_eq!(parse_range("bytes=0-", 10), Some((0, 9)));
        assert_eq!(parse_range("bytes=2-4", 10), Some((2, 4)));
        assert_eq!(parse_range("bytes=2-99", 10), Some((2, 9)));
        assert_eq!(parse_range("bytes=0-", u64::MAX), Some((0, MAX_PART - 1)));
        assert_eq!(parse_range("bytes=10-", 10), None);
        assert_eq!(parse_range("bytes=0-", 0), None);
        assert_eq!(parse_range("lines=0-", 10), None);
    }

    #[test]
    fn gives_out_no_other_files() {
        assert!(own_file("x", Path::new("/etc/passwd")).is_none());
        assert!(take_part("x", "../x", "a", b"", true).is_err());
        assert!(take_part("x", "a", "..", b"", true).is_err());
        assert!(take_part("../x", "a", "a", b"", true).is_err());
    }
}
