//! Plugins the app adds to every server. They are Sharkord's own, of which
//! only the part for the client runs here: that is a script, loaded into the
//! pages by `inject/plugins.js`. The part for a server needs a server.
//!
//! The app understands more than Sharkord does: a plugin can also have a part
//! for the app itself, `app/index.js`. That runs in the app's own screens and
//! may bring a program along, see `companion.rs` and `ui/src/extensions`.

use crate::pages;
use crate::paths;
use crate::server_info;
use crate::state::AppState;
use crate::views::SHELL;
use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use std::{fs, io};
use tauri::{async_runtime, AppHandle, Emitter, Manager};

const CATALOG: &str = "https://raw.githubusercontent.com/Sharkord/plugins/refs/heads/main/plugins.json";
const TIMEOUT: Duration = Duration::from_secs(60);
const SDK_VERSION: u32 = 3;

const MANIFEST: &str = "manifest.json";
const SCRIPT: &str = "client/index.js";
const MAX_UNPACKED: u64 = 160 * 1024 * 1024;
const MAX_ARCHIVE: usize = 64 * 1024 * 1024;
const MAX_FILE: u64 = 16 * 1024 * 1024;
const MAX_PROGRAM: u64 = 64 * 1024 * 1024;

/// The version of what the app gives to parts for itself.
const APP_SDK_VERSION: u32 = 1;
const APP: &str = "app";
const APP_SCRIPT: &str = "index.js";
/// `bin/<system>/<program>` in an archive, `bin/<program>` once it is installed.
const PROGRAMS: &str = "bin";
const SYSTEM: &str = if cfg!(windows) { "windows" } else { "linux" };

/// Calls to the part of a plugin that runs on the server.
const SERVER_CALLS: [&str; 2] = ["executePluginAction", "fetchPluginRoute"];

static CHECKED: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Default::default);

/// A name the settings screen has a text for.
type Error = &'static str;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub author: String,
    pub description: String,
    pub version: String,
    pub sdk_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppPart>,
}

/// What a plugin is in the app itself, beyond the SDK of Sharkord.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPart {
    pub sdk_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<Program>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Program {
    /// Without `.exe`, Windows gets that.
    pub name: String,
    /// The environment variable that tells it where to keep its data.
    pub data_variable: String,
    /// The method that waits for the next events, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<String>,
    /// Where each system gets it, for a plugin that came from another one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub downloads: BTreeMap<String, Source>,
}

/// An archive that has the program somewhere in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub url: String,
    /// Of the program itself.
    pub sha256: String,
}

impl Program {
    fn file(&self) -> String {
        format!("{}{}", self.name, std::env::consts::EXE_SUFFIX)
    }
}

/// What an archive has that the app keeps.
struct Unpacked {
    manifest: Manifest,
    /// For the pages of the servers, as in Sharkord.
    script: Option<String>,
    /// Name and content of the files for the app itself.
    app: Vec<(String, Vec<u8>)>,
    program: Option<Vec<u8>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plugin {
    #[serde(flatten)]
    manifest: Manifest,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Release {
    version: String,
    download_url: String,
    checksum: String,
}

#[derive(Deserialize)]
struct Entry {
    plugin: EntryPlugin,
    versions: Vec<Release>,
}

#[derive(Deserialize)]
struct EntryPlugin {
    id: String,
}

pub fn is_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// One name without a folder, so that it can not lead anywhere else.
fn is_file_name(name: &str) -> bool {
    (1..=100).contains(&name.len())
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn is_variable(name: &str) -> bool {
    // not one that changes how a program is started
    name.len() > 4
        && name.bytes().all(|byte| byte.is_ascii_uppercase() || byte == b'_')
        && !name.starts_with("LD_")
}

fn folder() -> PathBuf {
    paths::config().join("plugins")
}

pub fn folder_of(id: &str) -> PathBuf {
    folder().join(id)
}

/// Whether a folder is an installed plugin, one that came from another device.
pub fn check(folder: &Path, id: &str) -> bool {
    let manifest = fs::read(folder.join(MANIFEST))
        .ok()
        .and_then(|text| serde_json::from_slice::<Manifest>(&text).ok());

    manifest.is_some_and(|manifest| {
        let program = manifest.app.as_ref().and_then(|part| part.program.as_ref());

        is_id(id)
            && manifest.id == id
            && manifest.sdk_version == SDK_VERSION
            && manifest
                .app
                .as_ref()
                .is_none_or(|part| part.sdk_version == APP_SDK_VERSION)
            && program
                .is_none_or(|program| is_file_name(&program.name) && is_variable(&program.data_variable))
    })
}

fn sum_of(content: &[u8]) -> String {
    Sha256::digest(content)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Gets the program for this system when there is none.
pub async fn complete(id: &str) -> Result<(), Error> {
    let manifest = read(&folder())
        .into_iter()
        .find(|manifest| manifest.id == id)
        .ok_or("plugin-invalid")?;
    let Some(program) = manifest.app.and_then(|part| part.program) else {
        return Ok(());
    };
    let target = folder().join(id).join(PROGRAMS).join(program.file());

    if target.exists() {
        return Ok(());
    }

    let source = program.downloads.get(SYSTEM).ok_or("plugin-other-system")?;
    let archive = download(&client()?, &source.url).await?;
    let mut entries = tar::Archive::new(GzDecoder::new(Cursor::new(archive)).take(MAX_UNPACKED));
    let mut content = Vec::new();

    for entry in entries.entries().map_err(|_| "plugin-invalid")? {
        let entry = entry.map_err(|_| "plugin-invalid")?;
        let is_it = entry.path().is_ok_and(|path| {
            path.file_name()
                .is_some_and(|name| name == program.file().as_str())
        });

        if is_it && entry.size() <= MAX_PROGRAM {
            entry
                .take(MAX_PROGRAM)
                .read_to_end(&mut content)
                .map_err(|_| "plugin-invalid")?;
            break;
        }
    }

    if !sum_of(&content).eq_ignore_ascii_case(&source.sha256) {
        return Err("plugin-invalid");
    }

    let write = || -> io::Result<()> {
        fs::create_dir_all(folder().join(id).join(PROGRAMS))?;
        fs::write(&target, &content)?;
        #[cfg(unix)]
        fs::set_permissions(&target, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;

        Ok(())
    };

    write().map_err(|_| "plugin-not-written")
}

/// Takes the files out of an archive and checks them. No path of the archive is
/// ever used for a file on the disk, only names that were looked at.
fn unpack(archive: &[u8]) -> Result<Unpacked, Error> {
    if archive.len() > MAX_ARCHIVE {
        return Err("plugin-invalid");
    }

    let is_packed = archive.starts_with(&[0x1f, 0x8b]);
    let unpacked: Box<dyn Read> = if is_packed {
        Box::new(GzDecoder::new(Cursor::new(archive)))
    } else {
        Box::new(Cursor::new(archive))
    };
    // however small it is packed, no more than this is unpacked
    let reader = unpacked.take(MAX_UNPACKED);
    let mut manifest = None;
    let mut script = None;
    let mut app = Vec::new();
    let mut programs = HashMap::new();

    for entry in tar::Archive::new(reader)
        .entries()
        .map_err(|_| "plugin-invalid")?
    {
        let entry = entry.map_err(|_| "plugin-invalid")?;
        let path = entry.path().map_err(|_| "plugin-invalid")?.to_path_buf();
        // the files lie in a folder with the plugin's name
        let inside: Vec<_> = path
            .components()
            .filter(|part| !matches!(part, std::path::Component::CurDir))
            .skip(1)
            .filter_map(|part| part.as_os_str().to_str())
            .collect();
        let (target, name, limit) = match inside[..] {
            [MANIFEST] => (&mut manifest, None, MAX_FILE),
            ["client", "index.js"] => (&mut script, None, MAX_FILE),
            [APP, name] if is_file_name(name) => {
                app.push((name.to_string(), Vec::new()));
                (&mut None, app.last_mut().map(|(_, content)| content), MAX_FILE)
            }
            [PROGRAMS, SYSTEM, name] => (
                &mut None,
                Some(programs.entry(name.to_string()).or_default()),
                MAX_PROGRAM,
            ),
            _ => continue,
        };

        if entry.size() > limit {
            return Err("plugin-invalid");
        }

        let mut content = Vec::new();

        entry
            .take(limit)
            .read_to_end(&mut content)
            .map_err(|_| "plugin-invalid")?;

        match name {
            Some(place) => *place = content,
            None => *target = Some(String::from_utf8(content).map_err(|_| "plugin-invalid")?),
        }
    }

    let manifest: Manifest =
        serde_json::from_str(&manifest.ok_or("plugin-invalid")?).map_err(|_| "plugin-invalid")?;

    if !is_id(&manifest.id) || manifest.name.is_empty() {
        return Err("plugin-invalid");
    }

    if manifest.sdk_version != SDK_VERSION {
        return Err("plugin-other-sdk");
    }

    let mut program = None;

    if let Some(part) = &manifest.app {
        if part.sdk_version != APP_SDK_VERSION {
            return Err("plugin-other-sdk");
        }

        if !app.iter().any(|(name, _)| name == APP_SCRIPT) {
            return Err("plugin-invalid");
        }

        if let Some(wanted) = &part.program {
            if !is_file_name(&wanted.name) || !is_variable(&wanted.data_variable) {
                return Err("plugin-invalid");
            }

            program = Some(programs.remove(&wanted.file()).ok_or("plugin-other-system")?);
        }
    } else {
        app.clear();

        if script.is_none() {
            return Err("plugin-needs-server");
        }
    }

    if script
        .iter()
        .any(|script| SERVER_CALLS.iter().any(|call| script.contains(call)))
    {
        return Err("plugin-needs-server");
    }

    Ok(Unpacked {
        manifest,
        script,
        app,
        program,
    })
}

/// Only what Sharkord itself knows, for the catalog of its community. A part
/// for the app can do anything on the computer, the user brings that along.
fn without_app(mut unpacked: Unpacked) -> Result<Unpacked, Error> {
    unpacked.manifest.app = None;
    unpacked.app.clear();
    unpacked.program = None;

    match unpacked.script {
        Some(_) => Ok(unpacked),
        None => Err("plugin-needs-server"),
    }
}

fn write(folder: &Path, unpacked: &Unpacked) -> io::Result<()> {
    let Unpacked {
        manifest,
        script,
        app,
        program,
    } = unpacked;
    let folder = folder.join(&manifest.id);

    // nothing of an older version stays
    if let Err(error) = fs::remove_dir_all(&folder) {
        if error.kind() != io::ErrorKind::NotFound {
            return Err(error);
        }
    }

    fs::create_dir_all(&folder)?;

    if let Some(script) = script {
        fs::create_dir_all(folder.join("client"))?;
        fs::write(folder.join(SCRIPT), script)?;
    }

    if !app.is_empty() {
        fs::create_dir_all(folder.join(APP))?;
    }

    for (name, content) in app {
        fs::write(folder.join(APP).join(name), content)?;
    }

    if let (Some(content), Some(wanted)) = (
        program,
        manifest.app.as_ref().and_then(|part| part.program.as_ref()),
    ) {
        let path = folder.join(PROGRAMS).join(wanted.file());

        fs::create_dir_all(folder.join(PROGRAMS))?;
        fs::write(&path, content)?;
        #[cfg(unix)]
        fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    }

    // the last one, without it there is no plugin
    fs::write(folder.join(MANIFEST), serde_json::to_vec_pretty(manifest)?)
}

fn read(folder: &Path) -> Vec<Manifest> {
    let mut manifests: Vec<Manifest> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| fs::read(entry.path().join(MANIFEST)).ok())
        .filter_map(|text| serde_json::from_slice(&text).ok())
        .filter(|manifest: &Manifest| is_id(&manifest.id))
        .collect();

    manifests.sort_by(|a, b| a.name.cmp(&b.name));

    manifests
}

pub fn list(app: &AppHandle) -> Vec<Plugin> {
    let enabled = app.state::<AppState>().store().saved().plugins.clone();

    read(&folder())
        .into_iter()
        .map(|manifest| Plugin {
            enabled: enabled.contains(&manifest.id),
            manifest,
        })
        .collect()
}

fn all_enabled(app: &AppHandle) -> impl Iterator<Item = Manifest> {
    list(app)
        .into_iter()
        .filter(|plugin| plugin.enabled)
        .map(|plugin| plugin.manifest)
}

/// What the pages of the servers load.
pub fn enabled(app: &AppHandle) -> Vec<Manifest> {
    all_enabled(app)
        .filter(|manifest| folder().join(&manifest.id).join(SCRIPT).exists())
        .collect()
}

/// What the app's own screens load.
pub fn enabled_in_app(app: &AppHandle) -> Vec<Manifest> {
    all_enabled(app)
        .filter(|manifest| manifest.app.is_some())
        .collect()
}

fn find_in_app(app: &AppHandle, id: &str) -> Option<AppPart> {
    enabled_in_app(app)
        .into_iter()
        .find(|manifest| manifest.id == id)?
        .app
}

pub fn app_file(app: &AppHandle, id: &str, name: &str) -> Option<Vec<u8>> {
    find_in_app(app, id)?;

    is_file_name(name)
        .then(|| fs::read(folder().join(id).join(APP).join(name)).ok())
        .flatten()
}

/// Where the program of a plugin is, while the plugin is enabled.
pub fn program(app: &AppHandle, id: &str) -> Option<(PathBuf, Program)> {
    let program = find_in_app(app, id)?.program?;

    Some((folder().join(id).join(PROGRAMS).join(program.file()), program))
}

pub fn script(id: &str) -> Option<Vec<u8>> {
    is_id(id)
        .then(|| fs::read(folder().join(id).join(SCRIPT)).ok())
        .flatten()
}

fn publish(app: &AppHandle) {
    pages::send_to_others(app, None, "plugins", &enabled(app));
    let _ = app.emit_to(SHELL, "app-plugins", enabled_in_app(app));
}

/// Like in Sharkord a new plugin waits to be enabled.
fn keep(app: &AppHandle, unpacked: &Unpacked) -> Result<Manifest, Error> {
    let manifest = &unpacked.manifest;

    app.state::<AppState>().companions.end(&manifest.id);
    write(&folder(), unpacked).map_err(|error| {
        log::error!("could not write a plugin: {error}");

        "plugin-not-written"
    })?;
    log::info!("the plugin {} {} is installed", manifest.id, manifest.version);
    publish(app);

    Ok(manifest.clone())
}

/// From a file, which names itself. What it replaces has to be enabled again,
/// or it would run as the plugin the user trusted.
pub fn install_upload(app: &AppHandle, archive: &[u8]) -> Result<Manifest, Error> {
    let unpacked = unpack(archive)?;

    if folder().join(&unpacked.manifest.id).exists() {
        set_enabled(app, &unpacked.manifest.id, false);
    }

    keep(app, &unpacked)
}

async fn download(client: &reqwest::Client, url: &str) -> Result<Vec<u8>, Error> {
    let response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(unreachable)?;

    server_info::body(response, MAX_ARCHIVE)
        .await
        .ok_or("plugin-invalid")
}

fn unreachable(error: reqwest::Error) -> Error {
    log::warn!("no plugin from the catalog: {error}");

    "plugin-unreachable"
}

fn client() -> Result<reqwest::Client, Error> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .https_only(true)
        .build()
        .map_err(unreachable)
}

async fn fetch_catalog(client: &reqwest::Client) -> Result<Vec<Value>, Error> {
    let catalog = download(client, CATALOG).await?;

    serde_json::from_slice(&catalog).map_err(|_| "plugin-unreachable")
}

/// Whether a release works without a server. The archives are small and
/// never change, so each is looked at once.
async fn works_here(client: reqwest::Client, url: String) -> bool {
    let known = CHECKED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&url)
        .copied();

    if let Some(works) = known {
        return works;
    }

    // it may be the connection, installing says more
    let Ok(archive) = download(&client, &url).await else {
        return true;
    };
    let works = unpack(&archive).and_then(without_app).is_ok();

    CHECKED
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(url, works);

    works
}

/// The catalog as it is, except that releases which can not work in the app
/// say they are for no SDK. The screen shows them as incompatible then.
pub async fn catalog() -> Result<Vec<Value>, Error> {
    let client = client()?;
    let checks: Vec<_> = fetch_catalog(&client)
        .await?
        .into_iter()
        .map(|mut entry| {
            let client = client.clone();

            async_runtime::spawn(async move {
                let versions = entry.get_mut("versions").and_then(Value::as_array_mut);
                let newest = versions
                    .iter()
                    .flat_map(|versions| versions.iter())
                    .filter(|version| version["sdkVersion"] == SDK_VERSION)
                    .max_by_key(|version| version["timestamp"].as_u64())
                    .and_then(|version| version["downloadUrl"].as_str())
                    .map(str::to_string);

                if let (Some(versions), Some(url)) = (versions, newest) {
                    if !works_here(client, url).await {
                        for version in versions {
                            version["sdkVersion"] = 0.into();
                        }
                    }
                }

                entry
            })
        })
        .collect();
    let mut entries = Vec::new();

    for check in checks {
        entries.extend(check.await);
    }

    Ok(entries)
}

/// From the catalog of Sharkord, which also says what the archive must be.
pub async fn install(app: &AppHandle, id: &str, version: &str) -> Result<Manifest, Error> {
    let client = client()?;
    let release = fetch_catalog(&client)
        .await?
        .into_iter()
        .filter_map(|entry| serde_json::from_value::<Entry>(entry).ok())
        .find(|entry| entry.plugin.id == id)
        .and_then(|entry| {
            entry
                .versions
                .into_iter()
                .find(|release| release.version == version)
        })
        .ok_or("plugin-unreachable")?;
    let archive = download(&client, &release.download_url).await?;
    let sum = sum_of(&archive);

    if !release
        .checksum
        .trim_start_matches("sha256:")
        .eq_ignore_ascii_case(&sum)
    {
        return Err("plugin-invalid");
    }

    // the manifest names the folder, it must not be that of another plugin
    let unpacked = without_app(unpack(&archive)?)?;

    if unpacked.manifest.id != id {
        return Err("plugin-invalid");
    }

    keep(app, &unpacked)
}

pub fn set_enabled(app: &AppHandle, id: &str, is_enabled: bool) {
    app.state::<AppState>().store().update(|saved| {
        saved.plugins.retain(|known| known != id);

        if is_enabled {
            saved.plugins.push(id.to_string());
        }
    });

    if !is_enabled {
        app.state::<AppState>().companions.end(id);
    }

    publish(app);
}

pub fn remove(app: &AppHandle, id: &str) -> Result<(), Error> {
    if !is_id(id) {
        return Err("plugin-invalid");
    }

    app.state::<AppState>()
        .store()
        .update(|saved| saved.plugins.retain(|known| known != id));
    app.state::<AppState>().companions.end(id);

    if let Err(error) = fs::remove_dir_all(folder().join(id)) {
        log::warn!("could not remove a plugin: {error}");
    }

    publish(app);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(files: &[(&str, &str)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());

        for (path, text) in files {
            let mut header = tar::Header::new_gnu();

            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            header.as_gnu_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
            header.set_cksum();
            builder.append(&header, text.as_bytes()).unwrap();
        }

        builder.into_inner().unwrap()
    }

    fn manifest(id: &str, sdk: u32) -> String {
        format!(
            r#"{{"id":"{id}","name":"N","author":"A","description":"D","version":"1.0.0","sdkVersion":{sdk}}}"#
        )
    }

    /// `cargo test -- --ignored`, needs the internet.
    #[test]
    #[ignore]
    fn reads_the_real_catalog() {
        let entries = async_runtime::block_on(catalog()).unwrap();

        for entry in entries {
            println!("{} {}", entry["plugin"]["id"], entry["versions"][0]["sdkVersion"]);
        }
    }

    #[test]
    fn unpacks_a_plugin() {
        let archive = pack(&[
            ("x/manifest.json", &manifest("x", 3)),
            ("x/client/index.js", "export {}"),
            ("x/server/index.js", "anything"),
        ]);
        let found = unpack(&archive).unwrap();

        assert_eq!(
            (found.manifest.id.as_str(), found.script.as_deref()),
            ("x", Some("export {}"))
        );
        assert!(found.app.is_empty());
    }

    const WITH_APP: &str = r#"{"id":"x","name":"N","author":"A","description":"D","version":"1.0.0","sdkVersion":3,
        "app":{"sdkVersion":1,"program":{"name":"core","dataVariable":"CORE_DATA","events":"next"}}}"#;

    #[test]
    fn unpacks_a_part_for_the_app() {
        let program = format!("x/bin/{SYSTEM}/core{}", std::env::consts::EXE_SUFFIX);
        let archive = pack(&[
            ("x/manifest.json", WITH_APP),
            ("x/app/index.js", "1"),
            ("x/app/style.css", "2"),
            ("x/app/../../evil.js", "3"),
            (&program, "4"),
            ("x/bin/another/core", "5"),
        ]);
        let found = unpack(&archive).unwrap();
        let names: Vec<_> = found.app.iter().map(|(name, _)| name.as_str()).collect();

        assert_eq!(names, ["index.js", "style.css"]);
        assert_eq!(found.program.as_deref(), Some(&b"4"[..]));

        let folder = std::env::temp_dir().join(format!("sharkord-app-plugin-{}", std::process::id()));

        write(&folder, &found).unwrap();
        assert!(folder
            .join("x/bin")
            .join(
                found
                    .manifest
                    .app
                    .as_ref()
                    .unwrap()
                    .program
                    .as_ref()
                    .unwrap()
                    .file()
            )
            .exists());
        let _ = fs::remove_dir_all(folder);

        // the catalog of Sharkord brings no programs
        assert!(without_app(found).is_err());
        assert!(unpack(&pack(&[("x/manifest.json", WITH_APP), ("x/app/index.js", "1")])).is_err());
    }

    #[test]
    fn a_program_can_not_be_named_as_it_likes() {
        assert!(is_file_name("core-1.2"));
        assert!(!is_file_name("../core") && !is_file_name("..") && !is_file_name("a/b") && !is_file_name(""));
        assert!(is_variable("DC_ACCOUNTS_PATH"));
        assert!(!is_variable("LD_PRELOAD") && !is_variable("PATH") && !is_variable("a=b"));
    }

    #[test]
    fn refuses_what_does_not_work_here() {
        let check = |id: &str, sdk, script: Option<&str>| {
            let manifest = manifest(id, sdk);
            let mut files = vec![("x/manifest.json", manifest.as_str())];

            files.extend(script.map(|script| ("x/client/index.js", script)));

            unpack(&pack(&files)).err().unwrap()
        };

        assert_eq!(check("../x", 3, Some("")), "plugin-invalid");
        assert_eq!(check("x", 2, Some("")), "plugin-other-sdk");
        assert_eq!(check("x", 3, None), "plugin-needs-server");
        assert_eq!(
            check("x", 3, Some("a.executePluginAction(1)")),
            "plugin-needs-server"
        );
        assert_eq!(unpack(b"no archive").err().unwrap(), "plugin-invalid");
    }

    #[test]
    fn files_from_outside_are_never_written() {
        let folder = std::env::temp_dir().join(format!("sharkord-plugins-{}", std::process::id()));
        let archive = pack(&[
            ("../../evil.txt", "evil"),
            ("x/manifest.json", &manifest("x", 3)),
            ("x/client/index.js", "1"),
        ]);
        let found = unpack(&archive).unwrap();

        write(&folder, &found).unwrap();
        assert_eq!(read(&folder), [found.manifest]);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        let _ = fs::remove_dir_all(folder);
    }
}
