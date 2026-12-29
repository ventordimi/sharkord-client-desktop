//! Hears key presses through X11, as raw XInput events. The keys are only
//! watched. Under Wayland this reaches them while an X11 program is in front,
//! which this one is, but not while a native Wayland program is.

use super::keys;
use super::matcher::{Key, Modifiers};
use std::sync::mpsc::Sender;
use x11rb::connection::Connection;
use x11rb::protocol::xinput::{self, ConnectionExt as _, EventMask, XIEventMask};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::Event;

/// X11 counts the keys of Linux from here.
const FIRST_KEYCODE: u32 = 8;
/// All master devices, so one press is told once.
const ALL_MASTER_DEVICES: u16 = 1;

const CONTROL: [u8; 2] = [29, 97];
const ALT: [u8; 2] = [56, 100];
const SHIFT: [u8; 2] = [42, 54];
const META: [u8; 2] = [125, 126];

/// Whether one of two keys is down in the answer to `query_keymap`.
fn is_held(keymap: &[u8; 32], keys: [u8; 2]) -> bool {
    keys.iter().any(|key| {
        let code = usize::from(*key) + FIRST_KEYCODE as usize;

        keymap[code / 8] & (1 << (code % 8)) != 0
    })
}

fn listen(sender: Sender<Key>) -> Result<(), Box<dyn std::error::Error>> {
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection.setup().roots[screen].root;

    // raw events came with this version
    connection.xinput_xi_query_version(2, 1)?.reply()?;
    connection
        .xinput_xi_select_events(
            root,
            &[EventMask {
                deviceid: ALL_MASTER_DEVICES,
                mask: vec![XIEventMask::RAW_KEY_PRESS | XIEventMask::RAW_KEY_RELEASE],
            }],
        )?
        .check()?;
    log::info!("listening for hotkeys");

    loop {
        let (event, is_down): (xinput::RawKeyPressEvent, bool) = match connection.wait_for_event()? {
            Event::XinputRawKeyPress(event) => (event, true),
            Event::XinputRawKeyRelease(event) => (event, false),
            _ => continue,
        };
        let Some(position) = event.detail.checked_sub(FIRST_KEYCODE).and_then(keys::from_linux) else {
            continue;
        };
        // asked anew each time, a release can get lost
        let keymap = connection.query_keymap()?.reply()?.keys;
        let key = Key {
            position,
            modifiers: Modifiers {
                ctrl: is_held(&keymap, CONTROL),
                alt: is_held(&keymap, ALT),
                shift: is_held(&keymap, SHIFT),
                meta: is_held(&keymap, META),
            },
            is_down,
        };

        sender.send(key)?;
    }
}

pub fn start(sender: Sender<Key>) {
    std::thread::spawn(move || {
        if let Err(error) = listen(sender) {
            log::error!("global hotkeys are unavailable: {error}");
        }
    });
}
