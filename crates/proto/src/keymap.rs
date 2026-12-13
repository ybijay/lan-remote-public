//! Key code tables. The wire carries USB HID usage IDs (keyboard page 0x07);
//! each server translates them to its own native codes.

/// HID usage → Windows set-1 scan code. Extended keys carry `0xE0` in the high byte.
/// Pause has no usable scan code and returns `None` (inject `VK_PAUSE` instead).
pub fn hid_to_win_scancode(hid: u16) -> Option<u16> {
    const LETTERS: [u16; 26] = [
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, // a-m
        0x31, 0x18, 0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C, // n-z
    ];
    const F13_24: [u16; 12] = [
        0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x76,
    ];
    Some(match hid {
        0x04..=0x1D => LETTERS[(hid - 0x04) as usize],
        0x1E..=0x26 => hid - 0x1E + 0x02, // 1-9
        0x27 => 0x0B,                     // 0
        0x28 => 0x1C,                     // Enter
        0x29 => 0x01,                     // Escape
        0x2A => 0x0E,                     // Backspace
        0x2B => 0x0F,                     // Tab
        0x2C => 0x39,                     // Space
        0x2D => 0x0C,                     // -
        0x2E => 0x0D,                     // =
        0x2F => 0x1A,                     // [
        0x30 => 0x1B,                     // ]
        0x31 | 0x32 => 0x2B,              // \ and non-US #
        0x33 => 0x27,                     // ;
        0x34 => 0x28,                     // '
        0x35 => 0x29,                     // `
        0x36 => 0x33,                     // ,
        0x37 => 0x34,                     // .
        0x38 => 0x35,                     // /
        0x39 => 0x3A,                     // Caps Lock
        0x3A..=0x43 => hid - 0x3A + 0x3B, // F1-F10
        0x44 => 0x57,                     // F11
        0x45 => 0x58,                     // F12
        0x46 => 0xE037,                   // Print Screen
        0x47 => 0x46,                     // Scroll Lock
        0x48 => return None,              // Pause
        0x49 => 0xE052,                   // Insert
        0x4A => 0xE047,                   // Home
        0x4B => 0xE049,                   // Page Up
        0x4C => 0xE053,                   // Delete
        0x4D => 0xE04F,                   // End
        0x4E => 0xE051,                   // Page Down
        0x4F => 0xE04D,                   // Right
        0x50 => 0xE04B,                   // Left
        0x51 => 0xE050,                   // Down
        0x52 => 0xE048,                   // Up
        0x53 => 0xE045,                   // Num Lock (needs E0 when injected)
        0x54 => 0xE035,                   // Keypad /
        0x55 => 0x37,                     // Keypad *
        0x56 => 0x4A,                     // Keypad -
        0x57 => 0x4E,                     // Keypad +
        0x58 => 0xE01C,                   // Keypad Enter
        0x59 => 0x4F,                     // Keypad 1
        0x5A => 0x50,
        0x5B => 0x51,
        0x5C => 0x4B,
        0x5D => 0x4C,
        0x5E => 0x4D,
        0x5F => 0x47,
        0x60 => 0x48,
        0x61 => 0x49,   // Keypad 9
        0x62 => 0x52,   // Keypad 0
        0x63 => 0x53,   // Keypad .
        0x64 => 0x56,   // non-US \ (ISO key)
        0x65 => 0xE05D, // Menu
        0x67 => 0x59,   // Keypad =
        0x68..=0x73 => F13_24[(hid - 0x68) as usize],
        0x87 => 0x73,   // International1 (Ro)
        0x89 => 0x7D,   // International3 (Yen)
        0xE0 => 0x1D,   // Left Ctrl
        0xE1 => 0x2A,   // Left Shift
        0xE2 => 0x38,   // Left Alt
        0xE3 => 0xE05B, // Left Win/Cmd
        0xE4 => 0xE01D, // Right Ctrl
        0xE5 => 0x36,   // Right Shift
        0xE6 => 0xE038, // Right Alt
        0xE7 => 0xE05C, // Right Win/Cmd
        _ => return None,
    })
}

/// HID usage → macOS virtual key code (`kVK_*`, as used by `CGEventCreateKeyboardEvent`).
/// PC-only keys follow Apple's usual mapping: Print Screen → F13, Scroll Lock → F14,
/// Pause → F15, Insert → Help, Num Lock → Keypad Clear.
pub fn hid_to_mac_keycode(hid: u16) -> Option<u16> {
    const LETTERS: [u16; 26] = [
        0x00, 0x0B, 0x08, 0x02, 0x0E, 0x03, 0x05, 0x04, 0x22, 0x26, 0x28, 0x25, 0x2E, // a-m
        0x2D, 0x1F, 0x23, 0x0C, 0x0F, 0x01, 0x11, 0x20, 0x09, 0x0D, 0x07, 0x10, 0x06, // n-z
    ];
    const DIGITS: [u16; 10] = [0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19, 0x1D]; // 1-9, 0
    const F1_12: [u16; 12] = [
        0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F,
    ];
    Some(match hid {
        0x04..=0x1D => LETTERS[(hid - 0x04) as usize],
        0x1E..=0x27 => DIGITS[(hid - 0x1E) as usize],
        0x28 => 0x24,        // Return
        0x29 => 0x35,        // Escape
        0x2A => 0x33,        // Backspace (Delete)
        0x2B => 0x30,        // Tab
        0x2C => 0x31,        // Space
        0x2D => 0x1B,        // -
        0x2E => 0x18,        // =
        0x2F => 0x21,        // [
        0x30 => 0x1E,        // ]
        0x31 | 0x32 => 0x2A, // \
        0x33 => 0x29,        // ;
        0x34 => 0x27,        // '
        0x35 => 0x32,        // `
        0x36 => 0x2B,        // ,
        0x37 => 0x2F,        // .
        0x38 => 0x2C,        // /
        0x39 => 0x39,        // Caps Lock
        0x3A..=0x45 => F1_12[(hid - 0x3A) as usize],
        0x46 => 0x69, // Print Screen → F13
        0x47 => 0x6B, // Scroll Lock → F14
        0x48 => 0x71, // Pause → F15
        0x49 => 0x72, // Insert → Help
        0x4A => 0x73, // Home
        0x4B => 0x74, // Page Up
        0x4C => 0x75, // Forward Delete
        0x4D => 0x77, // End
        0x4E => 0x79, // Page Down
        0x4F => 0x7C, // Right
        0x50 => 0x7B, // Left
        0x51 => 0x7D, // Down
        0x52 => 0x7E, // Up
        0x53 => 0x47, // Num Lock → Keypad Clear
        0x54 => 0x4B, // Keypad /
        0x55 => 0x43, // Keypad *
        0x56 => 0x4E, // Keypad -
        0x57 => 0x45, // Keypad +
        0x58 => 0x4C, // Keypad Enter
        0x59 => 0x53, // Keypad 1
        0x5A => 0x54,
        0x5B => 0x55,
        0x5C => 0x56,
        0x5D => 0x57,
        0x5E => 0x58,
        0x5F => 0x59,
        0x60 => 0x5B,
        0x61 => 0x5C, // Keypad 9
        0x62 => 0x52, // Keypad 0
        0x63 => 0x41, // Keypad .
        0x64 => 0x0A, // ISO § / non-US backslash
        0x65 => 0x6E, // Menu
        0x67 => 0x51, // Keypad =
        0x68 => 0x69, // F13
        0x69 => 0x6B, // F14
        0x6A => 0x71, // F15
        0x6B => 0x6A, // F16
        0x6C => 0x40, // F17
        0x6D => 0x4F, // F18
        0x6E => 0x50, // F19
        0x6F => 0x5A, // F20
        0x87 => 0x5E, // JIS underscore (Ro)
        0x89 => 0x5D, // JIS Yen
        0xE0 => 0x3B, // Left Control
        0xE1 => 0x38, // Left Shift
        0xE2 => 0x3A, // Left Option
        0xE3 => 0x37, // Left Command
        0xE4 => 0x3E, // Right Control
        0xE5 => 0x3C, // Right Shift
        0xE6 => 0x3D, // Right Option
        0xE7 => 0x36, // Right Command
        _ => return None,
    })
}

/// HID usage → Linux evdev key code (`KEY_*`, as the desktop's remote
/// desktop portal takes them). Most keys equal their set-1 scan code;
/// extended and newer keys have their own codes.
pub fn hid_to_evdev(hid: u16) -> Option<u16> {
    Some(match hid {
        0x46 => 99,                        // Print Screen (KEY_SYSRQ)
        0x48 => 119,                       // Pause
        0x49 => 110,                       // Insert
        0x4A => 102,                       // Home
        0x4B => 104,                       // Page Up
        0x4C => 111,                       // Delete
        0x4D => 107,                       // End
        0x4E => 109,                       // Page Down
        0x4F => 106,                       // Right
        0x50 => 105,                       // Left
        0x51 => 108,                       // Down
        0x52 => 103,                       // Up
        0x53 => 69,                        // Num Lock
        0x54 => 98,                        // Keypad /
        0x58 => 96,                        // Keypad Enter
        0x65 => 127,                       // Menu (KEY_COMPOSE)
        0x67 => 117,                       // Keypad =
        0x68..=0x73 => 183 + (hid - 0x68), // F13-F24
        0x87 => 89,                        // International1 (Ro)
        0x89 => 124,                       // International3 (Yen)
        0xE3 => 125,                       // Left Win/Cmd (KEY_LEFTMETA)
        0xE4 => 97,                        // Right Ctrl
        0xE6 => 100,                       // Right Alt
        0xE7 => 126,                       // Right Win/Cmd
        _ => match hid_to_win_scancode(hid)? {
            sc @ 0..=0x7F => sc,
            _ => return None,
        },
    })
}

/// Windows scan code (extended keys with `0xE0` in the high byte) → HID usage.
pub fn win_scancode_to_hid(sc: u16) -> Option<u16> {
    use std::sync::OnceLock;
    static TABLE: OnceLock<std::collections::HashMap<u16, u16>> = OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut m = std::collections::HashMap::new();
        for hid in 0..=0xE7u16 {
            if let Some(sc) = hid_to_win_scancode(hid) {
                m.entry(sc).or_insert(hid);
            }
        }
        m
    });
    t.get(&sc).copied()
}

/// macOS virtual key code → HID usage.
pub fn mac_keycode_to_hid(kc: u16) -> Option<u16> {
    use std::sync::OnceLock;
    static TABLE: OnceLock<std::collections::HashMap<u16, u16>> = OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut m = std::collections::HashMap::new();
        for hid in 0..=0xE7u16 {
            if let Some(kc) = hid_to_mac_keycode(hid) {
                m.entry(kc).or_insert(hid);
            }
        }
        m
    });
    t.get(&kc).copied()
}

/// HID usage IDs used by name elsewhere.
pub mod hid {
    pub const RIGHT_ARROW: u16 = 0x4F;
    pub const LEFT_ARROW: u16 = 0x50;
    pub const ENTER: u16 = 0x28;
    pub const CAPS_LOCK: u16 = 0x39;
    pub const PAUSE: u16 = 0x48;
    pub const LEFT_ALT: u16 = 0xE2;
    pub const RIGHT_ALT: u16 = 0xE6;
    pub const LEFT_CTRL: u16 = 0xE0;
    pub const LEFT_GUI: u16 = 0xE3;
    pub const RIGHT_CTRL: u16 = 0xE4;
    pub const RIGHT_GUI: u16 = 0xE7;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spot_checks() {
        assert_eq!(hid_to_win_scancode(0x04), Some(0x1E)); // a
        assert_eq!(hid_to_win_scancode(0x1D), Some(0x2C)); // z
        assert_eq!(hid_to_win_scancode(0x1E), Some(0x02)); // 1
        assert_eq!(hid_to_win_scancode(0x27), Some(0x0B)); // 0
        assert_eq!(hid_to_win_scancode(0x43), Some(0x44)); // F10
        assert_eq!(hid_to_win_scancode(0x52), Some(0xE048)); // Up
        assert_eq!(hid_to_win_scancode(0x73), Some(0x76)); // F24
        assert_eq!(hid_to_win_scancode(hid::PAUSE), None);
        assert_eq!(hid_to_mac_keycode(0x04), Some(0x00)); // a
        assert_eq!(hid_to_mac_keycode(0x1D), Some(0x06)); // z
        assert_eq!(hid_to_mac_keycode(0x27), Some(0x1D)); // 0
        assert_eq!(hid_to_mac_keycode(0x45), Some(0x6F)); // F12
        assert_eq!(hid_to_mac_keycode(hid::LEFT_GUI), Some(0x37)); // Cmd
        assert_eq!(hid_to_evdev(0x04), Some(30)); // a (KEY_A)
        assert_eq!(hid_to_evdev(0x29), Some(1)); // Escape
        assert_eq!(hid_to_evdev(0x45), Some(88)); // F12
        assert_eq!(hid_to_evdev(0x52), Some(103)); // Up
        assert_eq!(hid_to_evdev(0x55), Some(55)); // Keypad *
        assert_eq!(hid_to_evdev(0x64), Some(86)); // ISO key (KEY_102ND)
        assert_eq!(hid_to_evdev(0x73), Some(194)); // F24
        assert_eq!(hid_to_evdev(hid::LEFT_GUI), Some(125));
        assert_eq!(hid_to_evdev(hid::RIGHT_ALT), Some(100));
        assert_eq!(hid_to_evdev(hid::PAUSE), Some(119));
        // Every key the other tables know has an evdev code, none twice.
        let mut seen = std::collections::HashSet::new();
        for hid in 0..=0xE7u16 {
            if hid_to_win_scancode(hid).is_some() || hid == hid::PAUSE {
                let ev = hid_to_evdev(hid);
                assert!(ev.is_some(), "no evdev code for {hid:#x}");
                if hid != 0x32 {
                    assert!(seen.insert(ev), "evdev code of {hid:#x} used twice");
                }
            }
        }
        for hid in [0x04, 0x27, 0x2B, 0x4F, 0x58, 0xE0, 0xE7] {
            assert_eq!(
                win_scancode_to_hid(hid_to_win_scancode(hid).unwrap()),
                Some(hid)
            );
            assert_eq!(
                mac_keycode_to_hid(hid_to_mac_keycode(hid).unwrap()),
                Some(hid)
            );
        }
    }
}
