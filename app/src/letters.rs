//! Notifications of messages. Done the way Telegram Desktop does them: with the
//! picture of who wrote, an answer right there, and gone as soon as the chat is read,
//! wherever that was. One for each chat, with its last messages.

use crate::language;
use crate::notifications;
use crate::paths;
use crate::popups;
use crate::server_info;
use crate::servers;
use crate::state::AppState;
use crate::window::MAIN;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Manager, UserAttentionType};

const LINES: usize = 4;
const PICTURE: u32 = 96;
const MAX_PICTURE: usize = 8 * 1024 * 1024;
const PICTURE_PATIENCE: Duration = Duration::from_secs(3);

/// Where a picture comes from.
pub enum Picture {
    /// Of a person on the server the message is from.
    Url(String),
    File(PathBuf),
}

pub struct Letter {
    /// The server or the plugin.
    pub from: String,
    pub chat: String,
    /// Some are told of twice.
    pub id: Option<String>,
    pub sender: String,
    /// The channel or the group, none between two people.
    pub place: Option<String>,
    /// The name of the server.
    pub source: String,
    pub text: String,
    pub picture: Option<Picture>,
    pub can_answer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Open,
    Answer(String),
    Read,
}

pub type OnAct = Arc<dyn Fn(Act) + Send + Sync>;

/// What the notification says at the moment.
#[derive(Clone)]
struct Shown {
    title: String,
    source: String,
    lines: VecDeque<String>,
    picture: Option<PathBuf>,
    can_answer: bool,
    on_act: OnAct,
}

type Key = (String, String);

#[derive(Default)]
struct Letters {
    shown: HashMap<Key, Shown>,
    told: VecDeque<String>,
}

static LETTERS: LazyLock<Mutex<Letters>> = LazyLock::new(Default::default);
static ORDER: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(Default::default);

fn letters() -> MutexGuard<'static, Letters> {
    LETTERS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The words on the buttons.
#[derive(Clone, Copy)]
pub struct Words {
    pub answer: &'static str,
    pub read: &'static str,
    pub unsent: &'static str,
    pub attachment: &'static str,
}

fn words(app: &AppHandle) -> Words {
    let chosen = app.state::<AppState>().store().saved().settings.language.clone();

    match language::of_app(chosen.as_deref()) {
        "ru" => Words {
            answer: "Ответить",
            read: "Прочитано",
            unsent: "Не отправлено",
            attachment: "Вложение",
        },
        _ => Words {
            answer: "Reply",
            read: "Mark as read",
            unsent: "Not sent",
            attachment: "An attachment",
        },
    }
}

fn is_new(letter: &Letter) -> bool {
    let Some(id) = &letter.id else {
        return true;
    };
    let name = format!("{}/{id}", letter.from);
    let mut letters = letters();

    if letters.told.contains(&name) {
        return false;
    }

    if letters.told.len() >= 300 {
        letters.told.pop_front();
    }

    letters.told.push_back(name);

    true
}

fn cut(text: &str, length: usize) -> String {
    text.trim().chars().take(length).collect()
}

pub fn show(app: &AppHandle, letter: Letter, on_act: OnAct) {
    if !is_new(&letter) || !notifications::may_show(&letter.from) {
        return;
    }

    let app = app.clone();

    tauri::async_runtime::spawn(async move {
        // in the order they came, a picture can take a moment
        let _turn = ORDER.lock().await;
        let words = words(&app);
        let picture = match &letter.picture {
            Some(picture) => tokio::time::timeout(PICTURE_PATIENCE, load(&app, &letter.from, picture))
                .await
                .ok()
                .flatten(),
            None => None,
        };
        let text = match cut(&letter.text, 300) {
            text if text.is_empty() => words.attachment.to_string(),
            text => text,
        };
        let sender = cut(&letter.sender, 100);
        let key = (letter.from.clone(), letter.chat.clone());

        ask_for_attention(&app);

        if popups::are_wanted(&app) {
            popups::show(
                &app,
                popups::Message {
                    title: letter
                        .place
                        .as_ref()
                        .map_or_else(|| sender.clone(), |place| cut(place, 100)),
                    text: match letter.place {
                        Some(_) => format!("{sender}: {text}"),
                        None => text,
                    },
                    from: letter.from,
                    chat: letter.chat,
                    source: cut(&letter.source, 60),
                    picture,
                    can_answer: letter.can_answer,
                    on_act,
                },
            );

            return;
        }

        let shown = {
            let mut letters = letters();
            let shown = letters.shown.entry(key.clone()).or_insert_with(|| Shown {
                title: String::new(),
                source: String::new(),
                lines: VecDeque::new(),
                picture: None,
                can_answer: false,
                on_act: on_act.clone(),
            });

            shown.title = match &letter.place {
                Some(place) => cut(place, 100),
                None => sender.clone(),
            };
            shown.lines.push_back(match letter.place {
                Some(_) => format!("{sender}: {text}"),
                None => text,
            });

            while shown.lines.len() > LINES {
                shown.lines.pop_front();
            }

            shown.source = cut(&letter.source, 60);
            shown.picture = picture;
            shown.can_answer = letter.can_answer;
            shown.on_act = on_act;

            shown.clone()
        };

        present(&key, &shown, words);
    });
}

/// The window blinks in the taskbar until the user looks.
fn ask_for_attention(app: &AppHandle) {
    let Some(window) = app.get_window(MAIN) else {
        return;
    };

    if !window.is_focused().unwrap_or(true) {
        let _ = window.request_user_attention(Some(UserAttentionType::Informational));
    }
}

fn present(key: &Key, shown: &Shown, words: Words) {
    let (own, on_act) = (key.clone(), shown.on_act.clone());
    let done = Arc::new(move |act: Option<Act>| {
        // whatever was done with it, it is off the screen
        letters().shown.remove(&own);

        if let Some(act) = act {
            on_act(act);
        }
    });

    if let Err(error) = system::show(key, shown, words, done) {
        log::warn!("could not show a notification: {error}");
    }
}

/// An answer did not reach the server. The user thinks it did, so this has to be said.
pub fn tell_unsent(app: &AppHandle, from: &str, chat: &str, title: &str, text: &str, on_act: OnAct) {
    let words = words(app);
    let line = format!("⚠ {}: {}", words.unsent, cut(text, 200));

    if popups::are_wanted(app) {
        popups::show(
            app,
            popups::Message {
                from: from.to_string(),
                chat: chat.to_string(),
                title: title.to_string(),
                source: String::new(),
                text: line,
                picture: None,
                can_answer: true,
                on_act,
            },
        );

        return;
    }

    let shown = Shown {
        title: title.to_string(),
        source: String::new(),
        lines: VecDeque::from([line]),
        picture: None,
        can_answer: true,
        on_act,
    };
    let key = (from.to_string(), chat.to_string());

    letters().shown.insert(key.clone(), shown.clone());
    present(&key, &shown, words);
}

/// The chat was read here or on another device.
pub fn clear(app: &AppHandle, from: &str, chat: &str) {
    popups::clear(app, from, Some(chat));
    clear_of_system(from, chat);
}

fn clear_of_system(from: &str, chat: &str) {
    let key = (from.to_string(), chat.to_string());

    letters().shown.remove(&key);
    system::close(&key);
}

/// Of a server that was taken out.
pub fn clear_all_of(app: &AppHandle, from: &str) {
    popups::clear(app, from, None);

    let keys: HashSet<Key> = letters()
        .shown
        .keys()
        .filter(|(id, _)| id == from)
        .cloned()
        .collect();

    for (from, chat) in keys {
        clear_of_system(&from, &chat);
    }
}

// pictures

fn hash(text: &str) -> String {
    Sha256::digest(text)
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A small round one as a file, which is how notifications take them.
async fn load(app: &AppHandle, from: &str, picture: &Picture) -> Option<PathBuf> {
    // the part behind it changes with every login
    let name = match picture {
        Picture::Url(url) => hash(&format!("{from} {}", url.split('?').next()?)),
        Picture::File(path) => hash(&path.to_string_lossy()),
    };
    let target = paths::local().join("faces").join(format!("{name}.png"));

    if target.exists() {
        return Some(target);
    }

    let bytes = match picture {
        Picture::Url(url) => fetch(app, from, url).await?,
        Picture::File(path) => tokio::fs::read(path).await.ok()?,
    };

    tauri::async_runtime::spawn_blocking(move || draw(&bytes, &target).then_some(target))
        .await
        .ok()?
}

/// Only from the server itself, and through its proxy.
async fn fetch(app: &AppHandle, from: &str, url: &str) -> Option<Vec<u8>> {
    let server = app.state::<AppState>().server(from)?;
    let is_own = url::Url::parse(url).ok()?.origin() == url::Url::parse(&server.url).ok()?.origin();

    if !is_own {
        return None;
    }

    let port = servers::relay(app, &server).await.ok()?;
    let response = server_info::client(port, PICTURE_PATIENCE)
        .ok()?
        .get(url)
        .send()
        .await
        .ok()?;

    if !response.status().is_success() {
        return None;
    }

    server_info::body(response, MAX_PICTURE).await
}

fn draw(bytes: &[u8], target: &Path) -> bool {
    let Ok(picture) = image::load_from_memory(bytes) else {
        return false;
    };
    let mut picture = picture
        .resize_to_fill(PICTURE, PICTURE, image::imageops::FilterType::Triangle)
        .into_rgba8();
    let center = (f64::from(PICTURE) - 1.0) / 2.0;

    for (x, y, pixel) in picture.enumerate_pixels_mut() {
        let distance = (f64::from(x) - center).hypot(f64::from(y) - center);
        let inside = (center + 0.5 - distance).clamp(0.0, 1.0);

        pixel[3] = (f64::from(pixel[3]) * inside) as u8;
    }

    target
        .parent()
        .is_some_and(|folder| std::fs::create_dir_all(folder).is_ok())
        && picture.save(target).is_ok()
}

// answers to servers

/// Typed text as the client would send it, a paragraph for each line.
pub fn to_html(text: &str) -> String {
    text.trim()
        .lines()
        .map(|line| {
            let line = line
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;");

            format!("<p>{line}</p>")
        })
        .collect()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub channel_id: i64,
    #[serde(default)]
    pub message_id: Option<i64>,
    #[serde(default)]
    pub parent_message_id: Option<i64>,
    #[serde(default)]
    pub is_dm: bool,
}

/// What the buttons of the notification of a server do.
pub fn of_server(app: &AppHandle, server_id: &str, title: &str, target: Value) -> OnAct {
    let (app, id, title) = (app.clone(), server_id.to_string(), title.to_string());

    Arc::new(move |act| {
        let (app, id, title, target) = (app.clone(), id.clone(), title.clone(), target.clone());

        tauri::async_runtime::spawn(async move {
            let Ok(place) = serde_json::from_value::<Target>(target.clone()) else {
                return notifications::open(app, id, target);
            };
            let result = match &act {
                Act::Open => return notifications::open(app, id, target),
                Act::Read => {
                    crate::requests::ask_as(
                        &app,
                        &id,
                        "notice-action",
                        "read",
                        serde_json::json!({ "channelId": place.channel_id }),
                    )
                    .await
                }
                Act::Answer(text) => {
                    let mut message = serde_json::json!({ "channelId": place.channel_id, "content": to_html(text), "files": [] });

                    if let Some(parent) = place.parent_message_id {
                        message["parentMessageId"] = parent.into();
                    }

                    // among many people it has to be clear what this is about
                    if let Some(quoted) = place.message_id.filter(|_| !place.is_dm) {
                        message["replyToMessageId"] = quoted.into();
                    }

                    let args = serde_json::json!({ "channelId": place.channel_id, "message": message });

                    crate::requests::ask_as(&app, &id, "notice-action", "send", args).await
                }
            };

            if let (Err(error), Act::Answer(text)) = (result, act) {
                log::warn!("could not answer from a notification: {error}");

                let on_act = of_server(&app, &id, &title, target);

                tell_unsent(&app, &id, &place.channel_id.to_string(), &title, &text, on_act);
            }
        });
    })
}

/// The plugin does it in the screens of the app.
pub fn of_plugin(app: &AppHandle, plugin: &str, chat: &str, title: &str, target: Value) -> OnAct {
    let (app, plugin, chat, title) = (
        app.clone(),
        plugin.to_string(),
        chat.to_string(),
        title.to_string(),
    );

    Arc::new(move |act| {
        let (app, plugin, chat, title, target) = (
            app.clone(),
            plugin.clone(),
            chat.clone(),
            title.clone(),
            target.clone(),
        );

        tauri::async_runtime::spawn(async move {
            let text = match &act {
                Act::Open => return notifications::open_in_app(&app, &plugin, &target).await,
                Act::Answer(text) => Some(text.clone()),
                Act::Read => None,
            };
            let result = crate::requests::ask_plugin(&app, &plugin, text.as_deref(), &target).await;

            if let (Err(error), Some(text)) = (result, text) {
                log::warn!("{plugin} could not answer from a notification: {error}");

                let on_act = of_plugin(&app, &plugin, &chat, &title, target);

                tell_unsent(&app, &plugin, &chat, &title, &text, on_act);
            }
        });
    })
}

type Done = Arc<dyn Fn(Option<Act>) + Send + Sync>;

#[cfg(windows)]
mod system {
    use super::{hash, Act, Done, Key, Shown, Words};
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex};
    use windows::core::{Interface, Result, HSTRING};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::{IPropertyValue, TypedEventHandler};
    use windows::UI::Notifications::{
        ToastActivatedEventArgs, ToastDismissalReason, ToastDismissedEventArgs, ToastNotification,
        ToastNotificationManager,
    };

    /// They tell nothing once they are dropped.
    static KEPT: LazyLock<Mutex<HashMap<String, ToastNotification>>> = LazyLock::new(Default::default);

    fn escape(text: &str) -> String {
        text.chars()
            // the others are not allowed in XML at all
            .filter(|c| *c == '\n' || !c.is_control())
            .collect::<String>()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }

    fn xml(shown: &Shown, words: Words) -> String {
        let text = shown
            .lines
            .iter()
            .map(|line| escape(line))
            .collect::<Vec<_>>()
            .join("\n");
        let picture = shown
            .picture
            .as_ref()
            .and_then(|path| url::Url::from_file_path(path).ok())
            .map(|url| {
                format!(
                    r#"<image placement="appLogoOverride" hint-crop="circle" src="{}"/>"#,
                    escape(url.as_str())
                )
            })
            .unwrap_or_default();
        let source = match shown.source.as_str() {
            "" => String::new(),
            source => format!(r#"<text placement="attribution">{}</text>"#, escape(source)),
        };
        let actions = if shown.can_answer {
            format!(
                r#"<actions><input id="text" type="text" placeHolderContent="{0}"/><action content="{0}" arguments="answer" hint-inputId="text" activationType="background"/><action content="{1}" arguments="read" activationType="background"/></actions>"#,
                escape(words.answer),
                escape(words.read)
            )
        } else {
            String::new()
        };

        format!(
            r#"<toast launch="open"><visual><binding template="ToastGeneric"><text>{}</text><text>{text}</text>{source}{picture}</binding></visual>{actions}<audio silent="true"/></toast>"#,
            escape(&shown.title)
        )
    }

    /// Windows allows few letters there.
    fn names((from, chat): &Key) -> (String, String) {
        (hash(&format!("{from}/{chat}")), hash(from))
    }

    pub fn show(key: &Key, shown: &Shown, words: Words, done: Done) -> std::result::Result<(), String> {
        try_show(key, shown, words, done).map_err(|error| error.to_string())
    }

    fn try_show(key: &Key, shown: &Shown, words: Words, done: Done) -> Result<()> {
        let document = XmlDocument::new()?;

        document.LoadXml(&HSTRING::from(xml(shown, words)))?;

        let toast = ToastNotification::CreateToastNotification(&document)?;
        let (tag, group) = names(key);
        let (on_done, own) = (done.clone(), tag.clone());

        toast.SetTag(&HSTRING::from(&tag))?;
        toast.SetGroup(&HSTRING::from(&group))?;
        toast.Activated(&TypedEventHandler::new(
            move |_, args: windows::core::Ref<'_, windows::core::IInspectable>| {
                let act = args
                    .as_ref()
                    .and_then(|args| args.cast::<ToastActivatedEventArgs>().ok())
                    .and_then(|args| {
                        let name = args.Arguments().ok()?.to_string();

                        match name.as_str() {
                            "read" => Some(Act::Read),
                            "answer" => {
                                let text = args
                                    .UserInput()
                                    .and_then(|input| input.Lookup(&HSTRING::from("text")))
                                    .and_then(|value| value.cast::<IPropertyValue>())
                                    .and_then(|value| value.GetString())
                                    .ok()?
                                    .to_string();

                                // nothing was typed
                                Some(if text.trim().is_empty() {
                                    Act::Open
                                } else {
                                    Act::Answer(text)
                                })
                            }
                            _ => Some(Act::Open),
                        }
                    });

                kept().remove(&own);
                on_done(act.or(Some(Act::Open)));

                Ok(())
            },
        ))?;

        let own = tag.clone();

        toast.Dismissed(&TypedEventHandler::new(
            move |_, args: windows::core::Ref<'_, ToastDismissedEventArgs>| {
                // one that timed out is still in the action center, and can be answered there
                if args.as_ref().and_then(|args| args.Reason().ok())
                    == Some(ToastDismissalReason::UserCanceled)
                {
                    kept().remove(&own);
                    done(None);
                }

                Ok(())
            },
        ))?;
        kept().insert(tag, toast.clone());
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(crate::notifications::APP_ID))?
            .Show(&toast)
    }

    fn kept() -> std::sync::MutexGuard<'static, HashMap<String, ToastNotification>> {
        KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn close(key: &Key) {
        let (tag, group) = names(key);

        if kept().remove(&tag).is_none() {
            return;
        }

        let result = ToastNotificationManager::History().and_then(|history| {
            history.RemoveGroupedTagWithId(
                &HSTRING::from(tag),
                &HSTRING::from(group),
                &HSTRING::from(crate::notifications::APP_ID),
            )
        });

        if let Err(error) = result {
            log::warn!("could not take a notification away: {error}");
        }
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::{Act, Done, Key, Shown, Words};
    use std::collections::{HashMap, HashSet};
    use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::Value;

    const NAME: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";

    struct Open {
        number: u32,
        done: Done,
    }

    static OPEN: LazyLock<Mutex<HashMap<Key, Open>>> = LazyLock::new(Default::default);

    fn open() -> MutexGuard<'static, HashMap<Key, Open>> {
        OPEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    struct Bus {
        proxy: Proxy<'static>,
        /// What this desktop can do.
        can: HashSet<String>,
    }

    fn bus() -> Result<&'static Bus, String> {
        static BUS: OnceLock<Bus> = OnceLock::new();

        if let Some(bus) = BUS.get() {
            return Ok(bus);
        }

        let connect = || -> zbus::Result<Bus> {
            let connection = Connection::session()?;
            let proxy = Proxy::new(&connection, NAME, PATH, NAME)?;
            let can: Vec<String> = proxy.call("GetCapabilities", &())?;
            let signals = proxy.receive_all_signals()?;

            std::thread::spawn(move || {
                for signal in signals {
                    let header = signal.header();
                    let name = header.member().map(|name| name.to_string()).unwrap_or_default();

                    hear(&name, &signal);
                }
            });

            Ok(Bus {
                proxy,
                can: can.into_iter().collect(),
            })
        };
        let bus = connect().map_err(|error| error.to_string())?;

        Ok(BUS.get_or_init(|| bus))
    }

    fn take(number: u32) -> Option<Done> {
        let mut open = open();
        let key = open
            .iter()
            .find(|(_, entry)| entry.number == number)
            .map(|(key, _)| key.clone())?;

        open.remove(&key).map(|entry| entry.done)
    }

    fn hear(name: &str, signal: &zbus::Message) {
        match name {
            "ActionInvoked" => {
                let Ok((number, action)) = signal.body().deserialize::<(u32, String)>() else {
                    return;
                };
                let act = match action.as_str() {
                    "default" => Act::Open,
                    "mail-mark-read" => Act::Read,
                    // the text comes with a signal of its own
                    _ => return,
                };

                finish(number, Some(act));
            }
            "NotificationReplied" => {
                if let Ok((number, text)) = signal.body().deserialize::<(u32, String)>() {
                    finish(number, Some(Act::Answer(text)));
                }
            }
            "NotificationClosed" => {
                let Ok((number, reason)) = signal.body().deserialize::<(u32, u32)>() else {
                    return;
                };

                // one that ran out waits in the list of the desktop, and can be used there
                if reason != 1 {
                    finish(number, None);
                }
            }
            _ => {}
        }
    }

    fn finish(number: u32, act: Option<Act>) {
        if let Some(done) = take(number) {
            // some desktops leave it there
            if act.is_some() {
                let _ = bus().map(|bus| bus.proxy.call_noreply("CloseNotification", &(number,)));
            }

            done(act);
        }
    }

    /// Desktops read markup in the text, what people wrote is none.
    fn escape(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    pub fn show(key: &Key, shown: &Shown, words: Words, done: Done) -> Result<(), String> {
        let bus = bus()?;
        let before = open().get(key).map_or(0, |entry| entry.number);
        let lines: Vec<&str> = shown.lines.iter().map(String::as_str).collect();
        let text = lines.join("\n");
        let body = if bus.can.contains("body-markup") {
            escape(&text)
        } else {
            text
        };
        let title = match shown.source.as_str() {
            "" => shown.title.clone(),
            source => format!("{} · {source}", shown.title),
        };
        let mut actions = Vec::new();

        if bus.can.contains("actions") {
            actions.extend(["default", "Sharkord"]);

            if shown.can_answer {
                if bus.can.contains("inline-reply") {
                    actions.extend(["inline-reply", words.answer]);
                }

                actions.extend(["mail-mark-read", words.read]);
            }
        }

        let picture = shown
            .picture
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        let mut hints: HashMap<&str, Value> = HashMap::from([
            ("category", Value::from("im.received")),
            ("desktop-entry", Value::from("sharkord")),
            // the client plays its own
            ("suppress-sound", Value::from(true)),
            ("x-kde-reply-placeholder-text", Value::from(words.answer)),
            ("x-kde-origin-name", Value::from(shown.source.as_str())),
        ]);

        if let Some(picture) = &picture {
            hints.insert("image-path", Value::from(picture.as_str()));
        }

        let number: u32 = bus
            .proxy
            .call(
                "Notify",
                &("Sharkord", before, "sharkord", title, body, actions, hints, -1i32),
            )
            .map_err(|error| error.to_string())?;

        open().insert(key.clone(), Open { number, done });

        Ok(())
    }

    pub fn close(key: &Key) {
        let Some(entry) = open().remove(key) else {
            return;
        };

        if let Ok(bus) = bus() {
            let _ = bus.proxy.call_noreply("CloseNotification", &(entry.number,));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_is_text() {
        assert_eq!(
            to_html(" a <b>\n\"c\" & d "),
            "<p>a &lt;b&gt;</p><p>&quot;c&quot; &amp; d</p>"
        );
    }

    #[test]
    fn draws_a_round_picture() {
        let target = std::env::temp_dir().join(format!("sharkord-face-{}.png", std::process::id()));
        let mut source = std::io::Cursor::new(Vec::new());

        image::RgbImage::from_pixel(300, 200, image::Rgb([200, 0, 0]))
            .write_to(&mut source, image::ImageFormat::Jpeg)
            .unwrap();
        assert!(draw(source.get_ref(), &target));

        let drawn = image::open(&target).unwrap().into_rgba8();

        assert_eq!(drawn.dimensions(), (PICTURE, PICTURE));
        assert_eq!(drawn.get_pixel(0, 0)[3], 0);
        assert_eq!(drawn.get_pixel(PICTURE / 2, PICTURE / 2)[3], 255);
        assert!(!draw(b"no picture", &target));
        std::fs::remove_file(target).unwrap();
    }

    /// With a bus and something that shows notifications, `SHARKORD_BUS=1`.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_desktop_hears_and_answers() {
        if std::env::var_os("SHARKORD_BUS").is_none() {
            return;
        }

        let (sender, acts) = std::sync::mpsc::channel();
        let shown = |line: &str| Shown {
            title: "Ann".into(),
            source: "Home".into(),
            lines: VecDeque::from([line.to_string()]),
            picture: None,
            can_answer: true,
            on_act: Arc::new(|_| {}),
        };
        let words = Words {
            answer: "Reply",
            read: "Read",
            unsent: "",
            attachment: "",
        };
        let done = |name: &'static str| -> Done {
            let sender = sender.clone();

            Arc::new(move |act| sender.send((name, act)).unwrap())
        };
        let key = |chat: &str| ("s".to_string(), chat.to_string());

        // the other side answers according to the text
        for (chat, text) in [
            ("1", "please open"),
            ("2", "please read"),
            ("3", "please answer"),
            ("4", "please dismiss"),
        ] {
            system::show(&key(chat), &shown(text), words, done(text)).unwrap();
        }

        let mut heard: Vec<_> = (0..4)
            .map(|_| acts.recv_timeout(Duration::from_secs(5)).unwrap())
            .collect();

        heard.sort_by_key(|(name, _)| *name);
        assert_eq!(
            heard,
            [
                ("please answer", Some(Act::Answer("hi <there>".into()))),
                ("please dismiss", None),
                ("please open", Some(Act::Open)),
                ("please read", Some(Act::Read)),
            ]
        );
        system::show(&key("5"), &shown("first & <b>"), words, done("5")).unwrap();
        system::show(&key("5"), &shown("second"), words, done("5")).unwrap();
        system::close(&key("5"));
    }
}
