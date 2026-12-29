//! Keyboard positions by the names the client uses, `KeyboardEvent.code`.
//! They stay the same whatever language the keyboard is set to.

/// Scan codes of keys Windows calls extended, such as the arrows, have this added.
#[cfg_attr(not(windows), allow(dead_code))]
pub const EXTENDED: u32 = 0x100;

#[rustfmt::skip]
const KEYS: &[(u32, &str)] = &[
    (0x001, "Escape"),
    (0x002, "Digit1"),
    (0x003, "Digit2"),
    (0x004, "Digit3"),
    (0x005, "Digit4"),
    (0x006, "Digit5"),
    (0x007, "Digit6"),
    (0x008, "Digit7"),
    (0x009, "Digit8"),
    (0x00a, "Digit9"),
    (0x00b, "Digit0"),
    (0x00c, "Minus"),
    (0x00d, "Equal"),
    (0x00e, "Backspace"),
    (0x00f, "Tab"),
    (0x010, "KeyQ"),
    (0x011, "KeyW"),
    (0x012, "KeyE"),
    (0x013, "KeyR"),
    (0x014, "KeyT"),
    (0x015, "KeyY"),
    (0x016, "KeyU"),
    (0x017, "KeyI"),
    (0x018, "KeyO"),
    (0x019, "KeyP"),
    (0x01a, "BracketLeft"),
    (0x01b, "BracketRight"),
    (0x01c, "Enter"),
    (0x01d, "ControlLeft"),
    (0x01e, "KeyA"),
    (0x01f, "KeyS"),
    (0x020, "KeyD"),
    (0x021, "KeyF"),
    (0x022, "KeyG"),
    (0x023, "KeyH"),
    (0x024, "KeyJ"),
    (0x025, "KeyK"),
    (0x026, "KeyL"),
    (0x027, "Semicolon"),
    (0x028, "Quote"),
    (0x029, "Backquote"),
    (0x02a, "ShiftLeft"),
    (0x02b, "Backslash"),
    (0x02c, "KeyZ"),
    (0x02d, "KeyX"),
    (0x02e, "KeyC"),
    (0x02f, "KeyV"),
    (0x030, "KeyB"),
    (0x031, "KeyN"),
    (0x032, "KeyM"),
    (0x033, "Comma"),
    (0x034, "Period"),
    (0x035, "Slash"),
    (0x036, "ShiftRight"),
    (0x037, "NumpadMultiply"),
    (0x038, "AltLeft"),
    (0x039, "Space"),
    (0x03a, "CapsLock"),
    (0x03b, "F1"),
    (0x03c, "F2"),
    (0x03d, "F3"),
    (0x03e, "F4"),
    (0x03f, "F5"),
    (0x040, "F6"),
    (0x041, "F7"),
    (0x042, "F8"),
    (0x043, "F9"),
    (0x044, "F10"),
    (0x045, "Pause"),
    (0x046, "ScrollLock"),
    (0x047, "Numpad7"),
    (0x048, "Numpad8"),
    (0x049, "Numpad9"),
    (0x04a, "NumpadSubtract"),
    (0x04b, "Numpad4"),
    (0x04c, "Numpad5"),
    (0x04d, "Numpad6"),
    (0x04e, "NumpadAdd"),
    (0x04f, "Numpad1"),
    (0x050, "Numpad2"),
    (0x051, "Numpad3"),
    (0x052, "Numpad0"),
    (0x053, "NumpadDecimal"),
    (0x056, "IntlBackslash"),
    (0x057, "F11"),
    (0x058, "F12"),
    (0x064, "F13"),
    (0x065, "F14"),
    (0x066, "F15"),
    (0x067, "F16"),
    (0x068, "F17"),
    (0x069, "F18"),
    (0x06a, "F19"),
    (0x06b, "F20"),
    (0x06c, "F21"),
    (0x06d, "F22"),
    (0x06e, "F23"),
    (0x076, "F24"),
    (0x11c, "NumpadEnter"),
    (0x11d, "ControlRight"),
    (0x135, "NumpadDivide"),
    (0x137, "PrintScreen"),
    (0x138, "AltRight"),
    (0x145, "NumLock"),
    (0x147, "Home"),
    (0x148, "ArrowUp"),
    (0x149, "PageUp"),
    (0x14b, "ArrowLeft"),
    (0x14d, "ArrowRight"),
    (0x14f, "End"),
    (0x150, "ArrowDown"),
    (0x151, "PageDown"),
    (0x152, "Insert"),
    (0x153, "Delete"),
    (0x15b, "MetaLeft"),
    (0x15c, "MetaRight"),
    (0x15d, "ContextMenu"),
];

const IS_RELEASE: u16 = 1;
const IS_EXTENDED: u16 = 2;
const PAUSE_KEY: u16 = 0x13;
const NUM_LOCK_KEY: u16 = 0x90;
/// Not a key: some keyboards send a shift nobody pressed around the arrows.
const NO_KEY: u16 = 0xff;

/// A key the way Raw Input tells it.
#[derive(Debug, Clone, Copy, Default)]
pub struct RawKey {
    pub make_code: u16,
    pub flags: u16,
    pub virtual_key: u16,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl RawKey {
    pub fn is_down(&self) -> bool {
        self.flags & IS_RELEASE == 0
    }

    /// `code` has 0xe0 in its second byte for an extended key.
    pub fn with_code(self, code: u32) -> Self {
        let extended = if code >> 8 == 0xe0 { IS_EXTENDED } else { 0 };

        RawKey {
            make_code: (code & 0xff) as u16,
            flags: self.flags | extended,
            ..self
        }
    }
}

/// The position of a key in the list above.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn position(key: &RawKey) -> Option<u32> {
    let code = u32::from(key.make_code & 0x7f);

    match key.virtual_key {
        NO_KEY => None,
        // these two share a code
        PAUSE_KEY => Some(0x045),
        NUM_LOCK_KEY => Some(EXTENDED + 0x045),
        _ if code == 0 => None,
        // print screen with alt held
        _ if code == 0x54 => Some(EXTENDED + 0x037),
        _ if key.flags & IS_EXTENDED != 0 => Some(EXTENDED + code),
        _ => Some(code),
    }
}

/// The position of a key by the number Linux gives it. The main block has the
/// same numbers as the scan codes, the keys added later do not.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn from_linux(code: u32) -> Option<u32> {
    let position = match code {
        69 => EXTENDED + 0x045,
        96 => EXTENDED + 0x01c,
        97 => EXTENDED + 0x01d,
        98 => EXTENDED + 0x035,
        99 => EXTENDED + 0x037,
        100 => EXTENDED + 0x038,
        102 => EXTENDED + 0x047,
        103 => EXTENDED + 0x048,
        104 => EXTENDED + 0x049,
        105 => EXTENDED + 0x04b,
        106 => EXTENDED + 0x04d,
        107 => EXTENDED + 0x04f,
        108 => EXTENDED + 0x050,
        109 => EXTENDED + 0x051,
        110 => EXTENDED + 0x052,
        111 => EXTENDED + 0x053,
        119 => 0x045,
        125..=127 => EXTENDED + 0x05b + (code - 125),
        183..=193 => 0x064 + (code - 183),
        194 => 0x076,
        1..=68 | 70..=88 => code,
        _ => return None,
    };

    name(position).map(|_| position)
}

pub fn name(scan_code: u32) -> Option<&'static str> {
    KEYS.iter()
        .find(|(code, _)| *code == scan_code)
        .map(|(_, name)| *name)
}

/// Function keys, the modifiers and the like, which type no text.
pub fn writes_nothing(name: &str) -> bool {
    let is_function = name
        .strip_prefix('F')
        .is_some_and(|number| number.parse::<u8>().is_ok());

    is_function
        || name.starts_with("Control")
        || name.starts_with("Alt")
        || name.starts_with("Shift")
        || name.starts_with("Meta")
        || matches!(name, "Pause" | "ScrollLock")
}

pub fn is_known(name: &str) -> bool {
    KEYS.iter().any(|(_, known)| *known == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keys_by_position() {
        assert_eq!(name(0x32), Some("KeyM"));
        assert_eq!(name(0x0b), Some("Digit0"));
        assert_eq!(name(0x44), Some("F10"));
        assert_eq!(name(0x48), Some("Numpad8"));
        assert_eq!(name(EXTENDED + 0x48), Some("ArrowUp"));
        assert_eq!(name(0xff), None);
    }

    #[test]
    fn finds_positions() {
        let position_of = |make_code, flags, virtual_key| {
            position(&RawKey {
                make_code,
                flags,
                virtual_key,
            })
            .and_then(name)
        };

        assert_eq!(position_of(0x32, 0, 0x4d), Some("KeyM"));
        assert_eq!(position_of(0x32, IS_RELEASE, 0x4d), Some("KeyM"));
        assert_eq!(position_of(0x48, IS_EXTENDED, 0x26), Some("ArrowUp"));
        assert_eq!(position_of(0x48, 0, 0x68), Some("Numpad8"));
        assert_eq!(position_of(0x1d, 4, PAUSE_KEY), Some("Pause"));
        assert_eq!(position_of(0x45, 0, NO_KEY), None);
        assert_eq!(position_of(0x45, 0, NUM_LOCK_KEY), Some("NumLock"));
        assert_eq!(position_of(0x2a, IS_EXTENDED, NO_KEY), None);

        let only_named = RawKey::default().with_code(0xe04b);

        assert_eq!(position(&only_named).and_then(name), Some("ArrowLeft"));
    }

    #[test]
    fn reads_the_numbers_of_linux() {
        let name_of = |code| from_linux(code).and_then(name);

        assert_eq!(name_of(50), Some("KeyM"));
        assert_eq!(name_of(69), Some("NumLock"));
        assert_eq!(name_of(103), Some("ArrowUp"));
        assert_eq!(name_of(97), Some("ControlRight"));
        assert_eq!(name_of(119), Some("Pause"));
        assert_eq!(name_of(127), Some("ContextMenu"));
        assert_eq!(name_of(193), Some("F23"));
        assert_eq!(name_of(194), Some("F24"));
        assert_eq!(name_of(200), None);
    }

    #[test]
    fn has_every_key_once() {
        for (index, (code, name)) in KEYS.iter().enumerate() {
            let is_repeated = KEYS[index + 1..].iter().any(|(c, n)| c == code || n == name);

            assert!(!is_repeated, "{name}");
        }
    }
}
