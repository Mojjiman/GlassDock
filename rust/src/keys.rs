//! Keys pressed for the user: Windows' own panels open by their shortcuts. Each is tagged, so that the dock's
//! keyboard hook lets it through.

use crate::log;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Error;

/// "GLDS"
pub const TAG: usize = 0x474C_4453;

pub fn key(key: VIRTUAL_KEY, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    if matches!(key, VK_LWIN | VK_RWIN | VK_RCONTROL | VK_RMENU) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                dwExtraInfo: TAG,
                ..Default::default()
            },
        },
    }
}

pub fn send(inputs: &[INPUT]) {
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        let error = Error::from_win32();
        log::warn(format!("sent {sent} of {} keys: {error}", inputs.len()));
    }
}

/// Presses the keys in order and releases them in reverse.
pub fn chord(keys: &[VIRTUAL_KEY]) {
    let down = keys.iter().map(|k| key(*k, false));
    let up = keys.iter().rev().map(|k| key(*k, true));
    send(&down.chain(up).collect::<Vec<_>>());
}

pub fn open_start() {
    chord(&[VK_LWIN]);
}
pub fn open_power_menu() {
    chord(&[VK_LWIN, VK_X]);
}
pub fn open_notifications() {
    chord(&[VK_LWIN, VK_N]);
}
pub fn open_quick_settings() {
    chord(&[VK_LWIN, VK_A]);
}
pub fn show_desktop() {
    chord(&[VK_LWIN, VK_D]);
}
