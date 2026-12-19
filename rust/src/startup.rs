//! Starting with Windows, by the registry's Run list, which Task Manager shows and can turn off. Port of
//! `StartupRegistration`.

use crate::{log, update};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, WIN32_ERROR};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR, w};

const LIST: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const NAME: PCWSTR = w!("GlassDock");
/// The dock then waits for Explorer's taskbar.
pub const AT_LOGON: &str = "--at-logon";

pub fn apply(on: bool) {
    if !update::PUBLISHED {
        // A build being worked on must not be what starts at the next logon, nor end what does.
        return log::info("not a published build; starting with Windows stays as it is");
    }
    let done = if on { add() } else { remove() };
    if done.is_err() {
        let why = done.to_hresult().message();
        log::error(format!(
            "starting with Windows could not be turned {}: {why}",
            if on { "on" } else { "off" }
        ));
    }
}

fn add() -> WIN32_ERROR {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            log::error(format!("where is this program? {e}"));
            return ERROR_FILE_NOT_FOUND;
        }
    };
    let command = HSTRING::from(format!("\"{}\" {AT_LOGON}", exe.display()));
    // The text with the zero at its end.
    let bytes = (command.len() as u32 + 1) * 2;
    let data = Some(command.as_ptr().cast());
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, LIST, NAME, REG_SZ.0, data, bytes) }
}

fn remove() -> WIN32_ERROR {
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, LIST, NAME) } {
        ERROR_FILE_NOT_FOUND => WIN32_ERROR(0),
        done => done,
    }
}
