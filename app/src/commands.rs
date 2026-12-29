//! What the webviews can ask for. All of it is async and so off the main
//! thread. The permissions keep the two groups apart, see `build.rs`.

use crate::clipboard;
use crate::companion;
use crate::downloads;
use crate::hotkeys;
use crate::language;
use crate::letters::{self, Act, Letter, Picture};
use crate::menu::{self, Action, Chat, Items, Menu, Text};
use crate::notifications;
use crate::overlay;
use crate::pages;
use crate::picker::Offer;
use crate::plugins::{self, Manifest, Plugin};
use crate::popups;
use crate::proxy::Proxy;
use crate::reported;
use crate::requests;
use crate::servers;
use crate::shared::{self, Link, Theme, Values};
use crate::state::{publish, snapshot, update_page, AppState, Snapshot, Unread};
use crate::store::{Settings, ShareSettings};
use crate::transfer::{self, Direction, Summary};
use crate::views::{Screen, SHELL};
use crate::window;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sharkord_capture::{Options, Share};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use tauri::ipc::{InvokeBody, Request};
use tauri::{AppHandle, Emitter, Manager, Webview};
use tauri_plugin_autostart::ManagerExt;

const MAX_URL: usize = 8 * 1024;
const MAX_TEXT: usize = 256 * 1024;

pub fn handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        get_state,
        add_server,
        select_server,
        move_server,
        show_server_menu,
        set_server_proxy,
        get_menu,
        show_menu,
        close_menu,
        choose_in_menu,
        get_letters,
        show_letters,
        hold_letters,
        type_in_letter,
        answer_letter,
        open_letter,
        close_letter,
        close_letters,
        set_screen,
        show_conversation,
        close_conversation,
        show_contact_menu,
        show_text_menu,
        show_items_menu,
        page_picture,
        show_picker,
        get_plugins,
        get_plugin_catalog,
        install_plugin,
        install_plugin_archive,
        set_plugin_enabled,
        remove_plugin,
        page_left_conversation,
        update_settings,
        answer_pick,
        set_share_settings,
        set_shared,
        set_theme,
        set_links,
        ask_page,
        page_connected,
        page_mismatch,
        page_unread,
        page_connection,
        page_voice,
        page_shared,
        page_direct_messages,
        page_answer,
        rail_visible,
        toggle_rail,
        open_settings,
        notify,
        set_hotkeys,
        share_start,
        share_stop,
        plugin_call,
        plugin_put_file,
        plugin_drop_file,
        plugin_save_file,
        plugin_export_folder,
        plugin_saved,
        plugin_notify,
        plugin_letter,
        plugin_clear_letter,
        plugin_answer_letter,
        page_read,
        save_file,
        transfer_offer,
        transfer_cancel,
        backup_create,
        backup_put_part,
        backup_restore,
        plugin_in_call,
        get_app_plugins,
        show_chat_menu,
    ]
}

// the app's own screens

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Everything {
    state: Snapshot,
    offers: Option<Vec<Offer>>,
    direct_messages: HashMap<String, Value>,
}

#[tauri::command]
async fn get_state(app: AppHandle) -> Everything {
    Everything {
        state: snapshot(&app),
        offers: app.state::<AppState>().picker.offers(),
        direct_messages: app.state::<AppState>().direct_messages().clone(),
    }
}

#[tauri::command]
async fn add_server(app: AppHandle, address: String, proxy: Option<Proxy>) -> Result<(), String> {
    servers::add(&app, &address, proxy).await.map_err(str::to_string)
}

#[tauri::command]
async fn select_server(app: AppHandle, id: String) {
    servers::select(&app, &id).await;
}

#[tauri::command]
async fn move_server(app: AppHandle, id: String, index: usize) {
    app.state::<AppState>()
        .store()
        .update(|saved| saved.move_to(&id, index));
    publish(&app);
}

#[tauri::command]
async fn show_server_menu(app: AppHandle, id: String) {
    menu::open(&app, Menu::Server(id));
}

#[tauri::command]
async fn set_server_proxy(app: AppHandle, id: String, proxy: Option<Proxy>) -> Result<(), String> {
    servers::set_proxy(&app, &id, proxy).await.map_err(str::to_string)
}

// the window of the menus

// the window of the notifications, see `popups.rs`

#[tauri::command]
async fn get_letters() -> Value {
    popups::current()
}

#[tauri::command]
async fn show_letters(app: AppHandle, width: f64, height: f64) -> Result<(), String> {
    popups::place(&app, width, height).map_err(|error| error.to_string())
}

#[tauri::command]
async fn hold_letters(is_held: bool) {
    popups::hold(is_held);
}

#[tauri::command]
async fn type_in_letter(app: AppHandle, is_typing: bool) {
    popups::set_typing(&app, is_typing);
}

#[tauri::command]
async fn answer_letter(app: AppHandle, id: u64, text: String) {
    if !text.trim().is_empty() {
        popups::act(&app, id, Act::Answer(text));
    }
}

#[tauri::command]
async fn open_letter(app: AppHandle, id: u64) {
    popups::act(&app, id, Act::Open);
}

#[tauri::command]
async fn close_letter(app: AppHandle, id: u64) {
    popups::dismiss(&app, id);
}

#[tauri::command]
async fn close_letters(app: AppHandle) {
    popups::dismiss_all(&app);
}

#[tauri::command]
async fn get_menu(app: AppHandle) -> Option<Value> {
    menu::current(&app)
}

#[tauri::command]
async fn show_menu(app: AppHandle, width: f64, height: f64) -> Result<(), String> {
    menu::show(&app, width, height).map_err(|error| error.to_string())
}

#[tauri::command]
async fn close_menu(app: AppHandle) {
    menu::close(&app);
}

#[tauri::command]
async fn choose_in_menu(app: AppHandle, action: Action, minutes: Option<u32>) {
    menu::choose(&app, action, minutes).await;
}

#[tauri::command]
async fn set_screen(app: AppHandle, screen: Screen) {
    servers::show_screen(&app, screen).await;
}

#[tauri::command]
async fn show_conversation(app: AppHandle, server_id: String, user_id: i64) -> Result<(), String> {
    servers::show_conversation(&app, &server_id, user_id).await
}

/// The page takes the whole window from now on.
#[tauri::command]
async fn close_conversation(app: AppHandle) {
    servers::leave_conversation(&app).await;
}

/// What someone in the list of conversations is to a link.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Role {
    Free,
    Main,
    Linked,
}

/// For someone in the list of conversations.
#[tauri::command]
async fn show_contact_menu(app: AppHandle, key: String, role: Role) {
    let menu = match role {
        Role::Free => Menu::Contact(key),
        Role::Main => Menu::MainAccount(key),
        Role::Linked => Menu::Account(key),
    };

    menu::open(&app, menu);
}

/// For selected text and text fields, in the app's screens and on a page.
#[tauri::command]
async fn show_text_menu(webview: Webview, app: AppHandle, can_copy: bool, can_edit: bool) {
    if is_in_background(&webview) {
        return;
    }

    menu::open(
        &app,
        Menu::Text(Text {
            webview: webview.label().into(),
            can_copy,
            can_edit,
        }),
    );
}

/// For a message, a link, a file and whatever else has no menu of its own.
#[tauri::command]
async fn show_items_menu(webview: Webview, app: AppHandle, items: Items) {
    let is_too_long = items.url.len() > MAX_URL || items.text.len() > MAX_TEXT;

    if is_in_background(&webview) || items.actions.is_empty() || is_too_long {
        return;
    }

    menu::open(
        &app,
        Menu::Items(Items {
            webview: webview.label().into(),
            ..items
        }),
    );
}

/// The picture that was picked to be copied, as a PNG file in base64.
#[tauri::command]
async fn page_picture(webview: Webview, png: String) -> Result<(), String> {
    if !webview.state::<AppState>().pictures.is_expected(webview.label()) {
        return Err("nobody asked for a picture".into());
    }

    tauri::async_runtime::spawn_blocking(move || clipboard::copy_picture(&png))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
async fn get_plugins(app: AppHandle) -> Vec<Plugin> {
    plugins::list(&app)
}

#[tauri::command]
async fn get_plugin_catalog() -> Result<Vec<Value>, String> {
    plugins::catalog().await.map_err(str::to_string)
}

#[tauri::command]
async fn install_plugin(app: AppHandle, id: String, version: String) -> Result<Manifest, String> {
    plugins::install(&app, &id, &version)
        .await
        .map_err(str::to_string)
}

/// The archive is the body of the call.
#[tauri::command]
async fn install_plugin_archive(app: AppHandle, request: Request<'_>) -> Result<Manifest, String> {
    // some ways to the app only carry JSON, it is a list of numbers then
    let archive = match request.body() {
        InvokeBody::Raw(archive) => archive.clone(),
        InvokeBody::Json(list) => {
            serde_json::from_value(list.clone()).map_err(|_| "plugin-invalid".to_string())?
        }
    };

    plugins::install_upload(&app, &archive).map_err(str::to_string)
}

#[tauri::command]
async fn set_plugin_enabled(app: AppHandle, id: String, enabled: bool) {
    plugins::set_enabled(&app, &id, enabled);
}

#[tauri::command]
async fn remove_plugin(app: AppHandle, id: String) -> Result<(), String> {
    plugins::remove(&app, &id).map_err(str::to_string)
}

/// The window of the picker has drawn itself.
#[tauri::command]
async fn show_picker(app: AppHandle) -> Result<(), String> {
    overlay::show(&app).map_err(|error| error.to_string())
}

#[tauri::command]
async fn update_settings(app: AppHandle, settings: Settings, auto_start: bool) {
    let state = app.state::<AppState>();
    let connect_all = settings.connect_all;
    let language = settings.language.clone();
    let is_other_language = state.store().saved().settings.language != language;

    state
        .close_to_tray
        .store(settings.close_to_tray, Ordering::Relaxed);
    state.store().update(|saved| saved.settings = settings);

    let autostart = app.autostart();

    if autostart.is_enabled().unwrap_or(false) != auto_start {
        let result = if auto_start {
            autostart.enable()
        } else {
            autostart.disable()
        };

        if let Err(error) = result {
            log::error!("could not change the autostart: {error}");
        }
    }

    publish(&app);

    if is_other_language {
        menu::change_language(&app);
        pages::send_to_others(&app, None, "language", &language::of_pages(language.as_deref()));
    }

    if connect_all {
        servers::load_all(&app).await;
    }
}

#[tauri::command]
async fn answer_pick(app: AppHandle, id: Option<String>) {
    let picker = &app.state::<AppState>().picker;

    match id {
        Some(id) => picker.choose(&id),
        None => picker.cancel(),
    }
}

#[tauri::command]
async fn set_share_settings(app: AppHandle, share: ShareSettings) {
    app.state::<AppState>()
        .store()
        .update(|saved| saved.share = share);
    publish(&app);
}

/// Settings for all servers. `from` is the page they come from, if any.
pub fn share_values(app: &AppHandle, from: Option<&str>, values: Values, only_missing: bool) {
    let values = shared::tidy(values);
    let state = app.state::<AppState>();
    let changed = state
        .store()
        .update(|saved| shared::merge(&mut saved.shared, values, only_missing));

    if changed.is_empty() {
        return;
    }

    if let Some(bindings) = changed.get(shared::HOTKEYS) {
        state.hotkeys.set(bindings);
    }

    pages::send_to_others(app, from, "shared", &changed);
    publish(app);
}

#[tauri::command]
async fn set_shared(app: AppHandle, values: Values) {
    share_values(&app, None, values, false);
}

#[tauri::command]
async fn set_theme(app: AppHandle, theme: Theme) {
    let is_changed = app.state::<AppState>().store().update(|saved| {
        let is_changed = saved.theme != theme;

        saved.theme = theme.clone();

        is_changed
    });

    if is_changed {
        pages::send_to_others(&app, None, "theme", &theme);
    }
}

#[tauri::command]
async fn set_links(app: AppHandle, links: Vec<Link>) {
    app.state::<AppState>()
        .store()
        .update(|saved| saved.links = shared::tidy_links(links));
    publish(&app);
}

/// See `app/inject/direct-messages.js` for what a page can be asked.
#[tauri::command]
async fn ask_page(app: AppHandle, server_id: String, kind: String, args: Value) -> Result<Value, String> {
    if kind == "login" {
        return Err("that stays with the page".into());
    }

    requests::ask(&app, &server_id, &kind, args).await
}

// the servers' pages

/// The server a page belongs to, never taken from what the page says.
fn server_of(webview: &Webview) -> Result<String, String> {
    webview
        .state::<AppState>()
        .views()
        .server_of(webview.label())
        .ok_or_else(|| "not a server's page".into())
}

fn update(webview: &Webview, change: impl FnOnce(&mut crate::state::Page)) -> Result<(), String> {
    update_page(webview.app_handle(), &server_of(webview)?, change);

    Ok(())
}

#[tauri::command]
async fn page_connected(webview: Webview) -> Result<(), String> {
    update(&webview, |page| page.mismatch = None)?;

    // a page that was loaded again still has the first ones
    let app = webview.app_handle();
    let theme = app.state::<AppState>().store().saved().theme.clone();

    pages::send_to(&webview, "muted", &servers::is_muted(app, &server_of(&webview)?));
    pages::send_to(&webview, "theme", &theme);
    pages::send_to(&webview, "plugins", &plugins::enabled(app));

    Ok(())
}

#[tauri::command]
async fn page_mismatch(webview: Webview, mismatch: String) -> Result<(), String> {
    update(&webview, |page| page.mismatch = Some(mismatch))
}

#[tauri::command]
async fn page_unread(webview: Webview, unread: Unread) -> Result<(), String> {
    update(&webview, |page| page.unread = unread)
}

#[tauri::command]
async fn page_connection(webview: Webview, connection: String) -> Result<(), String> {
    update(&webview, |page| page.connection = Some(connection))
}

fn leave_calls(app: &AppHandle, servers: Vec<String>) {
    for id in servers {
        log::info!("leaving the call on another server");
        pages::send(app, &id, "leave-voice", &());
        app.state::<AppState>().shares.end_all_of(&id);
        update_page(app, &id, |page| page.in_voice = false);
    }
}

/// One conversation at a time: joining one leaves the others, on whatever server.
#[tauri::command]
async fn page_voice(webview: Webview, active: bool) -> Result<(), String> {
    let app = webview.app_handle();
    let id = server_of(&webview)?;

    if active {
        let state = app.state::<AppState>();
        let is_open = state.views().open_server() == Some(&id);
        let was_in_voice = state.pages().get(&id).is_some_and(|page| page.in_voice);

        // nobody joins a call on a server that is not on screen
        if !is_open && !was_in_voice {
            return Ok(());
        }

        let others: Vec<String> = app
            .state::<AppState>()
            .pages()
            .iter()
            .filter(|(other, page)| **other != id && page.in_voice)
            .map(|(other, _)| other.clone())
            .collect();

        leave_calls(app, others);
        let _ = app.emit_to(SHELL, "leave-call", ());
    }

    update(&webview, |page| page.in_voice = active)
}

/// The user changed a setting on one server. A page in the background can
/// only fill in what is missing, nobody is changing anything there.
#[tauri::command]
async fn page_shared(webview: Webview, values: Values) -> Result<(), String> {
    let app = webview.app_handle();
    let id = server_of(&webview)?;
    let state = app.state::<AppState>();
    let is_open = state.views().open_server() == Some(&id);
    let current = state.store().saved().shared.clone();
    let mut values = shared::from_page(values, &current);

    // a server in the background does not choose the microphone, and nobody but
    // its own server changes that of a running call
    let is_other_in_voice = state
        .pages()
        .iter()
        .any(|(other, page)| *other != id && page.in_voice);

    if !is_open || is_other_in_voice {
        shared::leave_devices(&mut values);
    }

    share_values(app, Some(&id), values, !is_open);

    Ok(())
}

/// What pictures of a server behind a proxy have to start with.
fn picture_prefix(app: &AppHandle, id: &str) -> Option<String> {
    let server = app.state::<AppState>().server(id)?;

    server.proxy.map(|_| pages::picture_url(id))
}

#[tauri::command]
async fn page_direct_messages(webview: Webview, value: Value) -> Result<(), String> {
    let app = webview.app_handle();
    let id = server_of(&webview)?;
    let prefix = picture_prefix(app, &id);
    let Some(value) = reported::direct_messages(value, prefix.as_deref()) else {
        return Err("not a list of conversations".into());
    };
    let _ = app.emit_to(
        SHELL,
        "direct-messages",
        json!({ "serverId": id, "value": value }),
    );

    app.state::<AppState>().direct_messages().insert(id, value);

    Ok(())
}

/// Something else than the conversation was opened in the page.
#[tauri::command]
async fn page_left_conversation(webview: Webview) -> Result<(), String> {
    let app = webview.app_handle();
    let id = server_of(&webview)?;
    let is_shown = app.state::<AppState>().views().conversation() == Some(&id);

    if is_shown {
        servers::select(app, &id).await;
    }

    Ok(())
}

#[tauri::command]
async fn page_answer(webview: Webview, id: u64, value: Value, error: Option<String>) -> Result<(), String> {
    let server_id = server_of(&webview)?;
    let prefix = picture_prefix(webview.app_handle(), &server_id);
    let value = reported::answer(value, prefix.as_deref());
    let answer = error.map_or(Ok(value), Err);

    webview
        .state::<AppState>()
        .requests
        .answer(&server_id, id, answer);

    Ok(())
}

#[tauri::command]
async fn rail_visible(app: AppHandle) -> bool {
    !app.state::<AppState>().store().saved().rail_hidden
}

/// A page in the background has no say in what is on screen.
fn is_in_background(webview: &Webview) -> bool {
    server_of(webview).is_ok_and(|id| webview.state::<AppState>().views().open_server() != Some(&id))
}

#[tauri::command]
async fn toggle_rail(webview: Webview, app: AppHandle) {
    if is_in_background(&webview) {
        return;
    }

    let state = app.state::<AppState>();
    let is_hidden = state.store().update(|saved| {
        saved.rail_hidden = !saved.rail_hidden;

        saved.rail_hidden
    });

    state.views().set_rail_hidden(is_hidden);
    pages::send_to_others(&app, None, "rail-visible", &!is_hidden);

    publish(&app);
}

#[tauri::command]
async fn open_settings(webview: Webview, app: AppHandle) {
    if is_in_background(&webview) {
        return;
    }

    servers::show_screen(&app, Screen::Settings).await;
    publish(&app);
}

fn cut(text: &str, length: usize) -> String {
    text.chars().take(length).collect()
}

/// Who a message is from, as `inject/notices.js` finds out.
#[derive(Deserialize)]
struct Sender {
    name: String,
    picture: Option<String>,
}

#[tauri::command]
async fn notify(
    webview: Webview,
    title: String,
    body: String,
    target: Value,
    sender: Option<Sender>,
    channel: Option<String>,
) -> Result<(), String> {
    let app = webview.app_handle();
    let id = server_of(&webview)?;

    if servers::is_muted(app, &id) {
        return Ok(());
    }

    let number = |name: &str| target[name].as_i64().map(|number| number.to_string());
    let is_direct = target["isDm"] == true;
    let place = channel
        .filter(|_| sender.is_some() && !is_direct)
        .map(|name| format!("#{name}"));
    let (name, picture) = match sender {
        Some(sender) => (sender.name, sender.picture),
        None => (title, None),
    };
    let title = place.clone().unwrap_or_else(|| name.clone());
    let on_act = letters::of_server(app, &id, &title, target.clone());

    letters::show(
        app,
        Letter {
            chat: number("channelId").unwrap_or_default(),
            id: number("messageId"),
            sender: name,
            place,
            // the user has to see who speaks, a server can write anything
            source: app
                .state::<AppState>()
                .server(&id)
                .map(|server| server.name)
                .unwrap_or_default(),
            text: body,
            picture: picture.map(Picture::Url),
            can_answer: number("channelId").is_some(),
            from: id,
        },
        on_act,
    );

    Ok(())
}

/// The messages of a channel were read, here or on another device.
#[tauri::command]
async fn page_read(webview: Webview, channel_id: i64) -> Result<(), String> {
    letters::clear(
        webview.app_handle(),
        &server_of(&webview)?,
        &channel_id.to_string(),
    );

    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyRequest {
    action_id: String,
    combo: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyError {
    action_id: String,
    reason: &'static str,
}

/// The hotkeys themselves are shared settings. A page only learns here which
/// of its own can not work.
#[tauri::command]
async fn set_hotkeys(bindings: Vec<HotkeyRequest>) -> Vec<HotkeyError> {
    bindings
        .into_iter()
        .filter(|binding| !hotkeys::is_supported(&binding.combo))
        .map(|binding| HotkeyError {
            action_id: binding.action_id,
            reason: "unsupported",
        })
        .collect()
}

// parts of plugins for the app itself, see `plugins.rs` and `companion.rs`

/// One method of the plugin's program, by the name that has there.
#[tauri::command]
async fn plugin_call(app: AppHandle, plugin: String, method: String, params: Value) -> Result<Value, String> {
    companion::call(&app, &plugin, &method, params).await
}

fn header<'a>(request: &'a Request<'_>, name: &str) -> &'a str {
    request
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

/// A part of a file is the body of the call, large ones do not fit in one.
#[tauri::command]
async fn plugin_put_file(request: Request<'_>) -> Result<String, String> {
    let part = match request.body() {
        InvokeBody::Raw(part) => part.clone(),
        InvokeBody::Json(list) => serde_json::from_value(list.clone()).map_err(|error| error.to_string())?,
    };
    // a header takes no other letters than those of an address
    let name = url::form_urlencoded::parse(header(&request, "name").as_bytes())
        .next()
        .map(|(name, _)| name.into_owned())
        .unwrap_or_default();
    let plugin = header(&request, "plugin").to_string();
    let id = header(&request, "id").to_string();
    let is_first = header(&request, "first") == "1";

    tauri::async_runtime::spawn_blocking(move || companion::take_part(&plugin, &id, &name, &part, is_first))
        .await
        .map_err(|error| error.to_string())?
        .map(|path| path.to_string_lossy().into_owned())
}

#[tauri::command]
async fn plugin_drop_file(plugin: String, id: String) {
    companion::drop_file(&plugin, &id);
}

/// Something the program keeps, into the user's folder for downloads.
#[tauri::command]
async fn plugin_save_file(app: AppHandle, plugin: String, path: PathBuf, name: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || companion::save(&app, &plugin, &path, &name))
        .await
        .map_err(|error| error.to_string())?
}

/// Where a program may write something for the user.
#[tauri::command]
async fn plugin_export_folder(app: AppHandle) -> Option<PathBuf> {
    downloads::folder(&app)
}

/// It has written a file there.
#[tauri::command]
async fn plugin_saved(app: AppHandle, path: PathBuf) {
    let is_there = downloads::folder(&app).is_some_and(|folder| path.starts_with(folder));

    if is_there {
        let _ = tauri::async_runtime::spawn_blocking(move || downloads::tell(&app, Some(path))).await;
    }
}

/// `target` goes back to the screens when it is clicked.
#[tauri::command]
async fn plugin_notify(app: AppHandle, plugin: String, title: String, body: String, target: Value) {
    if !notifications::may_show(SHELL) {
        return;
    }

    notifications::show(&cut(&title, 120), &cut(&body, 500), move || {
        tauri::async_runtime::spawn(async move { notifications::open_in_app(&app, &plugin, &target).await });
    });
}

/// A message in a chat of a plugin, see `ui/src/notices.js`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PluginLetter {
    chat: String,
    account: String,
    group: Option<String>,
    sender: String,
    /// A file its program keeps.
    picture: Option<PathBuf>,
    text: String,
    target: Value,
}

#[tauri::command]
async fn plugin_letter(app: AppHandle, plugin: String, letter: PluginLetter) {
    let title = letter.group.clone().unwrap_or_else(|| letter.sender.clone());
    let on_act = letters::of_plugin(&app, &plugin, &letter.chat, &title, letter.target);
    let picture = letter
        .picture
        .and_then(|path| companion::own_file(&plugin, &path))
        .map(Picture::File);

    letters::show(
        &app,
        Letter {
            from: plugin,
            chat: letter.chat,
            id: None,
            sender: letter.sender,
            place: letter.group,
            source: letter.account,
            text: letter.text,
            picture,
            can_answer: true,
        },
        on_act,
    );
}

#[tauri::command]
async fn plugin_clear_letter(app: AppHandle, plugin: String, chat: String) {
    letters::clear(&app, &plugin, &chat);
}

#[tauri::command]
async fn plugin_answer_letter(app: AppHandle, plugin: String, id: u64, error: Option<String>) {
    let answer = error.map_or(Ok(Value::Null), Err);

    app.state::<AppState>().requests.answer(&plugin, id, answer);
}

/// The body of a call, some ways to the app only carry JSON.
fn bytes_of(request: &Request<'_>) -> Result<Vec<u8>, String> {
    match request.body() {
        InvokeBody::Raw(bytes) => Ok(bytes.clone()),
        InvokeBody::Json(list) => serde_json::from_value(list.clone()).map_err(|error| error.to_string()),
    }
}

/// A header takes no other letters than those of an address.
fn name_in(request: &Request<'_>) -> String {
    url::form_urlencoded::parse(header(request, "name").as_bytes())
        .next()
        .map(|(name, _)| name.into_owned())
        .unwrap_or_default()
}

/// Something the screens keep themselves, into the folder for downloads.
#[tauri::command]
async fn save_file(app: AppHandle, request: Request<'_>) -> Result<(), String> {
    let (bytes, name) = (bytes_of(&request)?, name_in(&request));

    tauri::async_runtime::spawn_blocking(move || downloads::save_bytes(&app, &bytes, name.as_ref()))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

// to and from other devices, see `transfer.rs`

#[tauri::command]
async fn transfer_offer(app: AppHandle, direction: Direction, notes: Vec<Value>) -> Result<String, String> {
    transfer::offer(&app, direction, notes).await
}

#[tauri::command]
async fn transfer_cancel(app: AppHandle) {
    app.state::<AppState>().transfers.cancel();
}

#[tauri::command]
async fn backup_create(app: AppHandle, password: String, notes: Vec<Value>) -> Result<String, String> {
    transfer::back_up(&app, &password, notes).await
}

#[tauri::command]
async fn backup_put_part(request: Request<'_>) -> Result<(), String> {
    let (part, is_first) = (bytes_of(&request)?, header(&request, "first") == "1");

    tauri::async_runtime::spawn_blocking(move || transfer::take_part(&part, is_first))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn backup_restore(app: AppHandle, password: String) -> Result<Summary, String> {
    transfer::restore(&app, &password).await
}

/// There is one call at a time, whoever is in one of a server leaves it.
#[tauri::command]
async fn plugin_in_call(app: AppHandle, active: bool) {
    let state = app.state::<AppState>();

    state.in_app_call.store(active, Ordering::Relaxed);

    if !active {
        state.shares.end_all_of(SHELL);

        return;
    }

    let servers = state
        .pages()
        .iter()
        .filter(|(_, page)| page.in_voice)
        .map(|(id, _)| id.clone())
        .collect();

    leave_calls(&app, servers);
}

#[tauri::command]
async fn get_app_plugins(app: AppHandle) -> Vec<Manifest> {
    plugins::enabled_in_app(&app)
}

#[tauri::command]
async fn show_chat_menu(app: AppHandle, chat: Chat) {
    menu::open(&app, Menu::Chat(chat));
}

const SHARE_FRAME_RATE: u32 = 60;
const LARGEST_SHARE: (usize, usize) = (3840, 2160);

fn share_options(settings: ShareSettings, has_cursor: bool) -> Options {
    let height = match settings.height as usize {
        0 => LARGEST_SHARE.1,
        height => height.clamp(360, LARGEST_SHARE.1),
    };

    Options {
        // twice as wide as usual, or very wide monitors would lose lines
        max_width: (height * 32 / 9).min(LARGEST_SHARE.0),
        max_height: height,
        frame_rate: SHARE_FRAME_RATE,
        has_cursor,
        has_audio: settings.has_sound,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareStarted {
    key: String,
    has_audio: bool,
}

/// Asks what to share and starts it. None when the user closed the picker.
#[cfg(not(target_os = "linux"))]
fn offers() -> Vec<Offer> {
    sharkord_capture::list_sources().iter().map(Offer::from).collect()
}

/// Chromium has a picker of its own for the picture, but no sound. So the app
/// asks for that alone, a page must not hear programs without being let.
#[cfg(target_os = "linux")]
fn offers() -> Vec<Offer> {
    let programs = sharkord_capture::list_programs()
        .inspect_err(|error| log::warn!("could not list the programs with sound: {error}"))
        .unwrap_or_default();

    Offer::sounds(&programs)
}

#[cfg(not(target_os = "linux"))]
fn start_share(choice: &str, options: Options) -> Result<Share, String> {
    let subject = sharkord_capture::Subject::parse(choice).ok_or("nothing to share")?;

    Share::start(subject, options)
}

#[cfg(target_os = "linux")]
fn start_share(choice: &str, _: Options) -> Result<Share, String> {
    let program = choice.strip_prefix("program:").map(str::to_string);

    Share::start_sound(program)
}

/// Calls of plugins share from the app's own screens.
fn share_owner(webview: &Webview) -> Result<String, String> {
    if webview.label() == SHELL {
        return Ok(SHELL.into());
    }

    server_of(webview)
}

#[tauri::command]
async fn share_start(webview: Webview, has_cursor: bool) -> Result<Option<ShareStarted>, String> {
    let app = webview.app_handle();
    let state = app.state::<AppState>();
    let id = share_owner(&webview)?;
    let is_open = || id == SHELL || state.views().open_server() == Some(&id);

    // a server in the background could ask in the name of the one on screen,
    // and a page does not bring back a window that the user put away
    if !is_open() || !window::is_on_screen(app) {
        return Ok(None);
    }

    let offers = tauri::async_runtime::spawn_blocking(offers)
        .await
        .map_err(|error| error.to_string())?;

    // listing takes a moment, the user may be elsewhere by now
    if !is_open() {
        return Ok(None);
    }

    let answer = state.picker.ask(offers);

    window::show(app);
    overlay::open(app).map_err(|error| error.to_string())?;

    let choice = answer.await;

    // not when a newer question is up
    if !state.picker.is_open() {
        overlay::close(app);
        // the keyboard goes back to the page
        state.views().apply();
    }

    let Ok(choice) = choice else {
        return Ok(None);
    };
    let options = share_options(state.store().saved().share, has_cursor);
    let chosen = choice.clone();
    let share = tauri::async_runtime::spawn_blocking(move || start_share(&chosen, options))
        .await
        .map_err(|error| error.to_string())?
        .inspect_err(|error| log::error!("could not share: {error}"))?;
    let has_audio = share.has_audio();
    let key = state.shares.add(&id, share)?;

    log::info!("sharing {choice}, with sound: {has_audio}");

    Ok(Some(ShareStarted { key, has_audio }))
}

#[tauri::command]
async fn share_stop(webview: Webview, key: String) -> Result<(), String> {
    webview
        .state::<AppState>()
        .shares
        .end(&share_owner(&webview)?, &key);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(height: u32) -> (usize, usize) {
        let options = share_options(
            ShareSettings {
                height,
                has_sound: true,
            },
            true,
        );

        (options.max_width, options.max_height)
    }

    #[test]
    fn turns_the_quality_into_limits() {
        assert_eq!(size(720), (2560, 720));
        assert_eq!(size(1080), (3840, 1080));
        assert_eq!(size(0), LARGEST_SHARE);
        assert_eq!(size(u32::MAX), LARGEST_SHARE);
    }
}
