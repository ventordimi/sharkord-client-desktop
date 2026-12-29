// Every command becomes a permission. The app's own screens and the server
// pages get a set each, in `permissions/`, so a page never reaches the others.
const COMMANDS: &[&str] = &[
    "get_state",
    "add_server",
    "select_server",
    "move_server",
    "show_server_menu",
    "set_server_proxy",
    "get_menu",
    "show_menu",
    "close_menu",
    "choose_in_menu",
    "get_letters",
    "show_letters",
    "hold_letters",
    "type_in_letter",
    "answer_letter",
    "open_letter",
    "close_letter",
    "close_letters",
    "set_screen",
    "show_conversation",
    "close_conversation",
    "show_contact_menu",
    "show_text_menu",
    "show_items_menu",
    "page_picture",
    "show_picker",
    "get_plugins",
    "get_plugin_catalog",
    "install_plugin",
    "install_plugin_archive",
    "set_plugin_enabled",
    "remove_plugin",
    "page_left_conversation",
    "update_settings",
    "answer_pick",
    "set_share_settings",
    "set_shared",
    "set_theme",
    "set_links",
    "ask_page",
    "page_connected",
    "page_mismatch",
    "page_unread",
    "page_connection",
    "page_voice",
    "page_shared",
    "page_direct_messages",
    "page_answer",
    "rail_visible",
    "toggle_rail",
    "open_settings",
    "notify",
    "set_hotkeys",
    "share_start",
    "share_stop",
    "plugin_call",
    "plugin_put_file",
    "plugin_drop_file",
    "plugin_save_file",
    "plugin_export_folder",
    "plugin_saved",
    "plugin_notify",
    "plugin_in_call",
    "get_app_plugins",
    "show_chat_menu",
    "plugin_letter",
    "plugin_clear_letter",
    "plugin_answer_letter",
    "page_read",
    "save_file",
    "transfer_offer",
    "transfer_cancel",
    "backup_create",
    "backup_put_part",
    "backup_restore",
];

fn main() {
    println!("cargo:rerun-if-changed=inject");
    println!("cargo:rerun-if-changed=permissions");

    // Chromium next to the app goes first, then the one of the system: the package
    // `cef` of Arch. It may be newer, its interface stays the same for older apps
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|system| system == "linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN:/usr/lib/cef");
    }

    let manifest = tauri_build::AppManifest::new().commands(COMMANDS);

    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("could not prepare the Tauri build");
}
