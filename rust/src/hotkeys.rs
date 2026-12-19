//! Win+1…0, Win+T and Win+B for the dock. Each is, if possible, the real combination, taken over from Explorer:
//! that reaches the dock whatever is in front, also a game that runs as administrator. Otherwise it is a key of the
//! dock's own (Win+F13 and the like) that the keyboard hook puts in its place. Port of `HotkeyService` and
//! `ExplorerHotkeys`.

use crate::hook::{Hook, Private, Translated};
use crate::settings::Shortcuts;
use crate::{keys, log, taskbar, tasks};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Owned;

/// The shortcuts by number: those below this are Win+1 to Win+0.
pub const SLOTS: usize = 10;
pub const WIN_T: usize = 10;
pub const WIN_B: usize = 11;
/// Hotkeys get the numbers from here on, eight for each shortcut.
const FIRST_ID: i32 = 0x100;
const IDS_EACH: i32 = 8;

const NONE: HOT_KEY_MODIFIERS = HOT_KEY_MODIFIERS(0);
const BOTH: HOT_KEY_MODIFIERS = HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0);
const SLOT_COMBOS: &[HOT_KEY_MODIFIERS] = &[NONE, MOD_SHIFT, MOD_CONTROL, MOD_ALT, BOTH];
const T_COMBOS: &[HOT_KEY_MODIFIERS] = &[NONE, MOD_SHIFT];
const B_COMBOS: &[HOT_KEY_MODIFIERS] = &[NONE];

/// F13 to F24, then keys without a meaning. Other programs take some of them.
const PRIVATE_KEYS: [std::ops::Range<u16>; 3] = [0x7C..0x88, 0x97..0xA0, 0x88..0x90];
/// Another program's hook may eat a private key, so each is tried once.
const PROBE: Duration = Duration::from_millis(250);
const PROBE_STEP: Duration = Duration::from_millis(10);
const PROBE_ROUNDS: usize = 4;

/// Not documented: Explorer's taskbar registers entry n of its table as hotkey 500 + n, and lets go of one when it
/// gets this message. Nothing gives it back, so Explorer's own Win+number returns only when Explorer restarts.
const EXPLORER_RELEASE: u32 = WM_USER + 231;
const EXPLORER_FIRST_ID: usize = 500;
const EXPLORER_TIMEOUT_MS: u32 = 1000;

struct Wanted {
    shortcut: usize,
    key: u16,
    combos: &'static [HOT_KEY_MODIFIERS],
}

pub struct Hotkeys {
    host: HWND,
    registered: Vec<i32>,
    hook: Option<Hook>,
    /// Win+number works without the hook.
    pub real_slots: bool,
}

fn wanted(settings: &Shortcuts) -> Vec<Wanted> {
    let mut all = Vec::new();
    if settings.win_number == "dock" {
        all.extend((0..SLOTS).map(|shortcut| Wanted {
            shortcut,
            key: u16::from(b'0') + ((shortcut + 1) % SLOTS) as u16,
            combos: SLOT_COMBOS,
        }));
    }
    let letters = [
        (settings.win_t, WIN_T, b'T', T_COMBOS),
        (settings.win_b, WIN_B, b'B', B_COMBOS),
    ];
    for (on, shortcut, key, combos) in letters {
        if on {
            all.push(Wanted {
                shortcut,
                key: key.into(),
                combos,
            });
        }
    }
    all
}

fn id_of(shortcut: usize) -> i32 {
    FIRST_ID + shortcut as i32 * IDS_EACH
}

/// The shortcut that a hotkey's number stands for.
pub fn shortcut_of(id: usize) -> Option<usize> {
    let shortcut = id.checked_sub(FIRST_ID as usize)? / IDS_EACH as usize;
    (shortcut <= WIN_B).then_some(shortcut)
}

impl Hotkeys {
    /// `host` gets WM_HOTKEY, and `HOTKEY_DIRECT` from the hook.
    pub fn new(host: HWND, settings: &Shortcuts) -> Self {
        let mut hotkeys = Self {
            host,
            registered: Vec::new(),
            hook: None,
            real_slots: false,
        };
        let wanted = wanted(settings);
        if wanted.is_empty() {
            log::info("Windows keeps all its shortcuts");
            return hotkeys;
        }
        let count = wanted.len();
        let left = if settings.take_over {
            hotkeys.take_over(wanted)
        } else {
            wanted
        };
        hotkeys.real_slots = left.iter().all(|w| w.shortcut >= SLOTS);
        let translated = hotkeys.replace(&left);
        log::info(format!(
            "shortcuts: {} real, {} through the hook {:x?}",
            count - left.len(),
            left.len(),
            translated.iter().map(|t| t.private).collect::<Vec<_>>()
        ));
        // Also when nothing is translated: it tells about the Win key itself.
        hotkeys.hook = Hook::start(host, translated);
        hotkeys
    }

    /// Registers the real combinations; returns those that somebody else keeps.
    fn take_over(&mut self, wanted: Vec<Wanted>) -> Vec<Wanted> {
        let mut left = wanted;
        left.retain(|w| !self.register(w.shortcut, w.key, w.combos));
        if left.is_empty() {
            return left;
        }
        release_from_explorer(&left);
        left.retain(|w| !self.register(w.shortcut, w.key, w.combos));
        for w in &left {
            let key = char::from(w.key as u8);
            log::warn(format!(
                "another program keeps Win+{key}; the hook takes it"
            ));
        }
        left
    }

    /// All combinations of a key, or none.
    fn register(&mut self, shortcut: usize, key: u16, combos: &[HOT_KEY_MODIFIERS]) -> bool {
        let before = self.registered.len();
        for (id, combo) in (id_of(shortcut)..).zip(combos) {
            let flags = MOD_WIN | MOD_NOREPEAT | *combo;
            if unsafe { RegisterHotKey(self.host, id, flags, key.into()) }.is_err() {
                for id in self.registered.split_off(before) {
                    self.unregister(id);
                }
                return false;
            }
            self.registered.push(id);
        }
        true
    }

    fn unregister(&self, id: i32) {
        if let Err(e) = unsafe { UnregisterHotKey(self.host, id) } {
            log::warn(format!("hotkey {id:#x} would not go: {e}"));
        }
    }

    /// Gives each shortcut a private key that really arrives.
    fn replace(&mut self, wanted: &[Wanted]) -> Vec<Translated> {
        let mut silent: Vec<u16> = Vec::new();
        let mut found: Vec<Translated> = Vec::new();
        for w in wanted {
            let private = self.find_key(w, &found, &silent);
            found.push(Translated {
                key: w.key,
                shortcut: w.shortcut,
                private,
            });
        }
        // Sent keys never reach a program that runs as administrator, so every one of them would look silent.
        if found.is_empty() || elevated(unsafe { GetForegroundWindow() }) {
            return found;
        }
        for _ in 0..PROBE_ROUNDS {
            let lost = self.probe(&found);
            if lost.is_empty() {
                return found;
            }
            for at in lost {
                let Private::Key(key) = found[at].private else {
                    continue;
                };
                log::warn(format!("Win+{key:#x} never arrives; trying another key"));
                silent.push(key);
                let first = id_of(wanted[at].shortcut);
                let ids = first..first + IDS_EACH;
                let gone = self.registered.extract_if(.., |id| ids.contains(id));
                for id in gone.collect::<Vec<_>>() {
                    self.unregister(id);
                }
                found[at].private = Private::Direct;
                found[at].private = self.find_key(&wanted[at], &found, &silent);
            }
        }
        log::warn("some shortcut keys could not be checked");
        found
    }

    fn find_key(&mut self, w: &Wanted, found: &[Translated], silent: &[u16]) -> Private {
        for key in PRIVATE_KEYS.into_iter().flatten() {
            let used = found.iter().any(|f| f.private == Private::Key(key));
            if !used && !silent.contains(&key) && self.register(w.shortcut, key, w.combos) {
                return Private::Key(key);
            }
        }
        log::warn(format!("no key is free for shortcut {}", w.shortcut));
        Private::Direct
    }

    /// Presses each private key once; returns the places of those whose hotkey does not come.
    fn probe(&self, found: &[Translated]) -> Vec<usize> {
        let mut waiting = Vec::new();
        for (at, f) in found.iter().enumerate() {
            if let Private::Key(key) = f.private {
                waiting.push((at, id_of(f.shortcut) as usize));
                keys::chord(&[VK_LWIN, VIRTUAL_KEY(key)]);
            }
        }
        let since = Instant::now();
        while !waiting.is_empty() && since.elapsed() < PROBE {
            let mut message = MSG::default();
            while unsafe {
                PeekMessageW(&mut message, self.host, WM_HOTKEY, WM_HOTKEY, PM_REMOVE).as_bool()
            } {
                waiting.retain(|(_, id)| *id != message.wParam.0);
            }
            if !waiting.is_empty() {
                std::thread::sleep(PROBE_STEP);
            }
        }
        waiting.into_iter().map(|(at, _)| at).collect()
    }

    /// In a game the hook has nothing to do when the numbers are real hotkeys.
    pub fn suspend(&mut self, on: bool) {
        if let Some(hook) = &mut self.hook {
            hook.suspend(on);
        }
    }

    pub fn reset(&self) {
        if let Some(hook) = &self.hook {
            hook.reset();
        }
    }
}

impl Drop for Hotkeys {
    fn drop(&mut self) {
        self.hook = None;
        for id in std::mem::take(&mut self.registered) {
            self.unregister(id);
        }
    }
}

/// Does the window's program run as administrator? False when nobody knows.
fn elevated(window: HWND) -> bool {
    let ask = || -> windows::core::Result<u32> {
        unsafe {
            let id = taskbar::process_of(window);
            let process = Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id)?);
            let mut token = HANDLE::default();
            OpenProcessToken(*process, TOKEN_QUERY, &mut token)?;
            let token = Owned::new(token);
            let (mut answer, mut length) = (TOKEN_ELEVATION::default(), 0);
            let size = size_of::<TOKEN_ELEVATION>() as u32;
            let to = (&raw mut answer).cast();
            GetTokenInformation(*token, TokenElevation, Some(to), size, &mut length)?;
            Ok(answer.TokenIsElevated)
        }
    };
    ask().is_ok_and(|on| on != 0)
}

// ---- Explorer's hotkeys ---------------------------------------------------------------------------------

fn release_from_explorer(wanted: &[Wanted]) {
    let Some(tray) = taskbar::primary() else {
        return log::warn("Explorer's taskbar was not found; it keeps its shortcuts");
    };
    let Some(exe) = tasks::exe_of(tray) else {
        return log::warn("Explorer's file was not found; it keeps its shortcuts");
    };
    let table = match std::fs::read(&exe) {
        Ok(bytes) => hotkey_table(&bytes),
        Err(e) => return log::error(format!("{exe} is unreadable: {e}")),
    };
    // Every known version has Win+1; without it this is something else that looks alike.
    if !table.contains(&(MOD_WIN.0, b'1'.into())) {
        return log::warn(format!(
            "no table of shortcuts in {exe}; Explorer keeps them"
        ));
    }
    let mut asked = 0;
    let keys = wanted
        .iter()
        .flat_map(|w| w.combos.iter().map(|c| (MOD_WIN.0 | c.0, w.key)));
    for at in keys.filter_map(|k| table.iter().position(|t| *t == k)) {
        let id = EXPLORER_FIRST_ID + at;
        let answered = unsafe {
            SendMessageTimeoutW(
                tray,
                EXPLORER_RELEASE,
                WPARAM(id),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                EXPLORER_TIMEOUT_MS,
                None,
            )
        };
        if answered.0 == 0 {
            log::warn(format!("Explorer did not answer about hotkey {id}"));
        } else {
            asked += 1;
        }
    }
    log::info(format!("asked Explorer to let go of {asked} shortcuts"));
}

/// The longest run of records {key, 0, 0, 0, modifiers, 0, 0, 0} with the Win key in explorer.exe.
fn hotkey_table(bytes: &[u8]) -> Vec<(u32, u16)> {
    let (mut best, mut run) = (0..0, 0..0);
    for (i, r) in bytes.chunks_exact(8).enumerate() {
        let zeros = [1, 2, 3, 5, 6, 7].iter().all(|k| r[*k] == 0);
        let win = u32::from(r[4]) & MOD_WIN.0 != 0 && r[4] & 0xF0 == 0;
        if r[0] == 0 || !zeros || !win {
            run = i + 1..i + 1;
            continue;
        }
        run.end = i + 1;
        if run.len() > best.len() {
            best = run.clone();
        }
    }
    let record = |i: usize| (bytes[i * 8 + 4].into(), bytes[i * 8].into());
    best.map(record).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_run_from_one_to_zero() {
        let settings = Shortcuts {
            win_number: "dock".into(),
            win_t: true,
            win_b: false,
            take_over: true,
            suspend_in_fullscreen: false,
        };
        let keys: Vec<u8> = wanted(&settings).iter().map(|w| w.key as u8).collect();
        assert_eq!(keys, b"1234567890T");
    }

    #[test]
    fn a_hotkeys_number_leads_back_to_its_shortcut() {
        assert_eq!(shortcut_of(0x100), Some(0));
        assert_eq!(shortcut_of(id_of(WIN_B) as usize), Some(WIN_B));
        assert_eq!(shortcut_of(id_of(WIN_B + 1) as usize), None);
        assert_eq!(shortcut_of(0xFF), None);
    }

    #[test]
    fn finds_the_longest_table_in_a_file() {
        let mut file = vec![0xCC; 16];
        file.extend([b'X', 0, 0, 0, 8, 0, 0, 0]);
        file.extend([1; 8]);
        for key in *b"123" {
            file.extend([key, 0, 0, 0, 8, 0, 0, 0]);
        }
        file.extend([b'T', 0, 0, 0, 12, 0, 0, 0, 9, 9]);
        let table = hotkey_table(&file);
        assert_eq!(table.len(), 4);
        assert_eq!(table[0], (8, b'1'.into()));
        assert_eq!(table[3], (12, b'T'.into()));
    }

    /// Depends on the Windows it runs on: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn this_windows_has_the_table() {
        let table = hotkey_table(&std::fs::read(r"C:\Windows\explorer.exe").unwrap());
        let win_1 = table.iter().position(|t| *t == (MOD_WIN.0, b'1'.into()));
        assert!(win_1.is_some(), "{table:x?}");
        println!("{} entries, Win+1 at {win_1:?}", table.len());
    }
}
