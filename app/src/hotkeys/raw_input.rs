//! Hears every key press on the system, as Raw Input.
//!
//! Not with a keyboard hook: Windows stops calling that while a window of the
//! same process is in front if the process takes Raw Input as well, and the
//! window library does. A process has one place for Raw Input of the keyboard,
//! so the library must leave it alone, see `device_event_filter` in `main.rs`.

use super::keys::{self, RawKey};
use super::matcher::{Key, Modifiers};
use std::cell::OnceCell;
use std::mem::size_of;
use std::sync::mpsc::Sender;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, MAPVK_VK_TO_VSC_EX, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN,
    VK_SHIFT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEKEYBOARD,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, HWND_MESSAGE, MSG,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT, WNDCLASSW,
};

const GENERIC_DESKTOP: u16 = 1;
const KEYBOARD: u16 = 6;

thread_local! {
    static KEYS: OnceCell<Sender<Key>> = const { OnceCell::new() };
}

/// Asked anew each time: a release can get lost, on the lock screen for example.
fn is_held(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.0 as i32) < 0 }
}

fn read(input: HRAWINPUT) -> Option<RawKey> {
    let mut data = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let read = unsafe {
        GetRawInputData(
            input,
            RID_INPUT,
            Some((&raw mut data).cast()),
            &mut size,
            size_of::<RAWINPUTHEADER>() as u32,
        )
    };

    if read == u32::MAX || data.header.dwType != RIM_TYPEKEYBOARD.0 {
        return None;
    }

    let key = unsafe { data.data.keyboard };
    let mut raw = RawKey {
        make_code: key.MakeCode,
        flags: key.Flags,
        virtual_key: key.VKey,
    };

    // what other programs press for the user may only name the key
    if raw.make_code == 0 {
        let code = unsafe { MapVirtualKeyW(u32::from(raw.virtual_key), MAPVK_VK_TO_VSC_EX) };

        raw = raw.with_code(code);
    }

    Some(raw)
}

unsafe extern "system" fn on_message(window: HWND, message: u32, wide: WPARAM, long: LPARAM) -> LRESULT {
    if message == WM_INPUT {
        let key = read(HRAWINPUT(long.0 as _)).and_then(|raw| Some((keys::position(&raw)?, raw.is_down())));

        if let Some((position, is_down)) = key {
            let key = Key {
                position,
                modifiers: Modifiers {
                    ctrl: is_held(VK_CONTROL),
                    alt: is_held(VK_MENU),
                    shift: is_held(VK_SHIFT),
                    meta: is_held(VK_LWIN) || is_held(VK_RWIN),
                },
                is_down,
            };

            KEYS.with(|keys| {
                if let Some(keys) = keys.get() {
                    let _ = keys.send(key);
                }
            });
        }
    }

    DefWindowProcW(window, message, wide, long)
}

unsafe fn listen() -> windows::core::Result<()> {
    let class = w!("SharkordHotkeys");
    let module = GetModuleHandleW(None)?;

    RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(on_message),
        hInstance: module.into(),
        lpszClassName: class,
        ..Default::default()
    });

    let window = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        class,
        class,
        WINDOW_STYLE::default(),
        0,
        0,
        0,
        0,
        Some(HWND_MESSAGE),
        None,
        Some(module.into()),
        None,
    )?;

    RegisterRawInputDevices(
        &[RAWINPUTDEVICE {
            usUsagePage: GENERIC_DESKTOP,
            usUsage: KEYBOARD,
            // also while another program is in front
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: window,
        }],
        size_of::<RAWINPUTDEVICE>() as u32,
    )?;
    log::info!("listening for hotkeys");

    let mut message = MSG::default();

    while GetMessageW(&mut message, None, 0, 0).as_bool() {
        DispatchMessageW(&message);
    }

    Ok(())
}

pub fn start(sender: Sender<Key>) {
    std::thread::spawn(move || {
        KEYS.with(|keys| {
            let _ = keys.set(sender);
        });

        if let Err(error) = unsafe { listen() } {
            log::error!("global hotkeys are unavailable: {error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
        KEYEVENTF_SCANCODE,
    };

    fn send(scan_code: u16, flags: KEYBD_EVENT_FLAGS) {
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wScan: scan_code,
                    dwFlags: KEYEVENTF_SCANCODE | flags,
                    ..Default::default()
                },
            },
        };

        unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
    }

    #[test]
    fn hears_presses_and_releases() {
        let (sender, receiver) = mpsc::channel();

        start(sender);
        std::thread::sleep(Duration::from_millis(1500));

        // ctrl+M
        send(0x1d, KEYBD_EVENT_FLAGS::default());
        send(0x32, KEYBD_EVENT_FLAGS::default());

        let next = || receiver.recv_timeout(Duration::from_secs(5)).expect("a key");

        assert_eq!((next().position, next().position), (0x1d, 0x32));
        send(0x32, KEYEVENTF_KEYUP);
        send(0x1d, KEYEVENTF_KEYUP);

        let release = next();

        assert_eq!((release.position, release.is_down), (0x32, false));
    }
}
