//! Turns Win+number, Win+T and Win+B into keys that only the dock has (`hotkeys`), when the real combination belongs
//! to somebody else. Explorer never sees the combination, Start does not open when Win is released, and the dock gets
//! a genuine hotkey, which lets it bring windows to the front. It also tells when the Win key goes down and up. When
//! the dock dies the hook goes with it and Windows' own shortcuts are back. Port of `KeyboardHook`.

use crate::keys::{self, TAG};
use crate::log;
use crate::window::HOTKEY_DIRECT;
use std::cell::RefCell;
use std::sync::mpsc::channel;
use std::thread::JoinHandle;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Comes with `HOTKEY_DIRECT` instead of a shortcut when Win went down (1) or up (0).
pub const WIN_KEY: usize = 0xFF;

const TRANSLATE: u32 = WM_APP + 1;
const FLUSH: u32 = WM_APP + 2;
const SUSPEND: u32 = WM_APP + 3;
const RESET: u32 = WM_APP + 4;
const STOP: u32 = WM_APP + 5;

/// Windows drops a hook that was too slow a few times, and says nothing.
const REFRESH_MS: u32 = 5 * 60 * 1000;
/// Longest wait for a sent key to come back through the hook.
const ECHO_MS: u32 = 300;
/// Win+L swallows the release of Win; after this time its state is checked.
const STALE_MS: u32 = 2000;
/// No real key. Pressed while Win is down, it keeps Start from opening.
const MASK: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Private {
    /// The key to press with Win instead.
    Key(u16),
    /// No key was free: the dock is told directly.
    Direct,
}

/// A key and the shortcut it stands for.
#[derive(Clone, Copy, Debug)]
pub struct Translated {
    pub key: u16,
    pub shortcut: usize,
    pub private: Private,
}

pub struct Hook {
    thread: u32,
    ended: Option<JoinHandle<()>>,
    suspended: bool,
}

/// What the hook's thread knows. Only that thread touches it.
#[derive(Default)]
struct State {
    host: isize,
    translated: Vec<Translated>,
    win: bool,
    win_since: u32,
    /// Keys whose press was swallowed, so their release is too.
    held: Vec<u32>,
    /// Sent keys that have not come back yet. Until then released modifiers wait: when the release of Win already
    /// stands behind the number (fast typing, macros), the sent key would come after it and not match any more.
    pending: usize,
    waiting: Vec<u32>,
}

#[derive(Debug, PartialEq)]
enum Verdict {
    Pass,
    Swallow,
}

#[derive(Debug, PartialEq)]
enum Task {
    Win(bool),
    Translate(usize),
    Flush,
}

const WIN: [u32; 2] = [VK_LWIN.0 as u32, VK_RWIN.0 as u32];
/// Shift, Ctrl and Alt, also left and right by themselves.
const MODIFIERS: [std::ops::RangeInclusive<u32>; 2] = [0x10..=0x12, 0xA0..=0xA5];

impl State {
    fn own_key(&self, key: u32) -> bool {
        let same = |t: &Translated| matches!(t.private, Private::Key(k) if u32::from(k) == key);
        key == u32::from(MASK.0) || self.translated.iter().any(same)
    }

    /// `pressed` tells whether Win is really down; asking costs time, so it is only done when in doubt.
    fn key(
        &mut self,
        key: u32,
        down: bool,
        time: u32,
        ours: bool,
        pressed: impl Fn() -> bool,
    ) -> (Verdict, Option<Task>) {
        use Verdict::*;
        if ours {
            // Its release means that Windows has matched the hotkey.
            if !down && self.pending > 0 && self.own_key(key) {
                self.pending -= 1;
                if self.pending == 0 {
                    return (Pass, Some(Task::Flush));
                }
            }
            return (Pass, None);
        }
        let win = WIN.contains(&key);
        let modifier = win || MODIFIERS.iter().any(|m| m.contains(&key));
        if !down && modifier && self.pending > 0 {
            self.waiting.push(key);
            let released = win && std::mem::take(&mut self.win);
            return (Swallow, released.then_some(Task::Win(false)));
        }
        if win {
            if down && !self.win {
                self.win_since = time;
            }
            let changed = std::mem::replace(&mut self.win, down) != down;
            return (Pass, changed.then_some(Task::Win(down)));
        }
        if !down {
            // Even if Win was released first.
            let held = self.held.iter().position(|k| *k == key);
            let verdict = held.map_or(Pass, |at| {
                self.held.swap_remove(at);
                Swallow
            });
            return (verdict, None);
        }
        let at = self.translated.iter().position(|t| u32::from(t.key) == key);
        let Some(at) = at.filter(|_| self.win) else {
            return (Pass, None);
        };
        // Right after the press Windows' own state lags behind.
        if time.wrapping_sub(self.win_since) > STALE_MS && !pressed() {
            self.win = false;
            return (Pass, None);
        }
        if self.held.contains(&key) {
            return (Swallow, None);
        }
        self.held.push(key);
        self.pending += 1;
        (Swallow, Some(Task::Translate(at)))
    }
}

thread_local!(static STATE: RefCell<State> = RefCell::default());

fn down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.0.into()) < 0 }
}

fn post(thread: u32, message: u32, w: usize) {
    if let Err(e) = unsafe { PostThreadMessageW(thread, message, WPARAM(w), LPARAM(0)) } {
        log::warn(format!(
            "the keyboard hook did not get message {message:#x}: {e}"
        ));
    }
}

/// Runs for every key on the computer: nothing here may wait.
unsafe extern "system" fn hooked(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    let pass = || unsafe { CallNextHookEx(None, code, w, l) };
    if code < 0 {
        return pass();
    }
    // SAFETY: Windows passes this struct to keyboard hooks.
    let key = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
    let pressed = matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
    let ours = key.dwExtraInfo == TAG;
    let win = || down(VK_LWIN) || down(VK_RWIN);
    let (verdict, task, host) = STATE.with_borrow_mut(|state| {
        let (verdict, task) = state.key(key.vkCode, pressed, key.time, ours, win);
        (verdict, task, state.host)
    });
    let own = unsafe { GetCurrentThreadId() };
    match task {
        Some(Task::Win(down)) => tell(host, WIN_KEY, down as isize),
        Some(Task::Translate(at)) => post(own, TRANSLATE, at),
        Some(Task::Flush) => post(own, FLUSH, 0),
        None => {}
    }
    match verdict {
        Verdict::Pass => pass(),
        Verdict::Swallow => LRESULT(1),
    }
}

fn tell(host: isize, w: usize, l: isize) {
    let host = HWND(host as _);
    if let Err(e) = unsafe { PostMessageW(host, HOTKEY_DIRECT, WPARAM(w), LPARAM(l)) } {
        log::warn(format!("the dock did not hear a shortcut: {e}"));
    }
}

fn modifiers() -> u32 {
    [
        (VK_SHIFT, MOD_SHIFT),
        (VK_CONTROL, MOD_CONTROL),
        (VK_MENU, MOD_ALT),
    ]
    .into_iter()
    .filter(|(key, _)| down(*key))
    .fold(0, |all, (_, flag)| all | flag.0)
}

/// Presses the key that stands for the swallowed one.
fn translate(at: usize) {
    let found = STATE.with_borrow(|s| s.translated.get(at).map(|t| (*t, s.host)));
    let Some((wanted, host)) = found else { return };
    match wanted.private {
        Private::Key(key) => keys::chord(&[VIRTUAL_KEY(key)]),
        Private::Direct => {
            tell(host, wanted.shortcut, modifiers() as isize);
            keys::chord(&[MASK]);
        }
    }
}

/// Lets the held-back releases go.
fn flush(late: bool) {
    let (waiting, lost) = STATE.with_borrow_mut(|s| {
        let lost = late && std::mem::take(&mut s.pending) > 0;
        (std::mem::take(&mut s.waiting), lost)
    });
    if lost {
        log::warn("a shortcut key did not come back through the hook in time");
    }
    if !waiting.is_empty() {
        let up = waiting
            .iter()
            .map(|k| keys::key(VIRTUAL_KEY(*k as u16), true));
        keys::send(&up.collect::<Vec<_>>());
    }
}

fn install(on: bool) -> Option<HHOOK> {
    if !on {
        return None;
    }
    let hook = unsafe {
        GetModuleHandleW(None)
            .and_then(|module| SetWindowsHookExW(WH_KEYBOARD_LL, Some(hooked), module, 0))
    };
    hook.inspect_err(|e| log::error(format!("no keyboard hook: {e}")))
        .ok()
}

fn remove(hook: Option<HHOOK>) {
    if let Some(hook) = hook
        && let Err(e) = unsafe { UnhookWindowsHookEx(hook) }
    {
        log::warn(format!("the old keyboard hook would not go: {e}"));
    }
}

fn run() {
    unsafe {
        if let Err(e) = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) {
            log::debug(format!("the keyboard hook runs at normal priority: {e}"));
        }
        let mut on = true;
        let mut hook = install(on);
        let refresh = SetTimer(None, 0, REFRESH_MS, None);
        let mut echo = 0;
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let (id, w) = (message.message, message.wParam.0);
            match id {
                TRANSLATE => {
                    // The key's return ends the waiting; the timer is for one that never returns.
                    echo = SetTimer(None, echo, ECHO_MS, None);
                    translate(w);
                    continue;
                }
                FLUSH => {
                    flush(false);
                    continue;
                }
                WM_TIMER if echo != 0 && w == echo => {
                    if let Err(e) = KillTimer(None, echo) {
                        log::debug(format!("a timer would not stop: {e}"));
                    }
                    echo = 0;
                    flush(true);
                    continue;
                }
                STOP => break,
                SUSPEND => on = w == 0,
                RESET => STATE.with_borrow_mut(|s| {
                    s.win = false;
                    s.held.clear();
                }),
                WM_TIMER if w == refresh => {}
                _ => continue,
            }
            // The new one first, so that no key slips by.
            remove(std::mem::replace(&mut hook, install(on)));
        }
        flush(true);
        remove(hook);
    }
}

impl Hook {
    /// `host` gets `HOTKEY_DIRECT` messages.
    pub fn start(host: HWND, translated: Vec<Translated>) -> Option<Self> {
        let host = host.0 as isize;
        let (ready, started) = channel();
        let thread = std::thread::Builder::new().name("keyboard hook".into());
        let ended = thread.spawn(move || {
            STATE.with_borrow_mut(|s| (s.host, s.translated) = (host, translated));
            // A thread can only be sent messages once it has asked for one.
            let mut message = MSG::default();
            let thread = unsafe {
                let _ = PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE);
                GetCurrentThreadId()
            };
            if ready.send(thread).is_ok() {
                run();
            }
        });
        let ended = ended
            .inspect_err(|e| log::error(format!("no thread for the keyboard hook: {e}")))
            .ok()?;
        Some(Self {
            thread: started.recv().ok()?,
            ended: Some(ended),
            suspended: false,
        })
    }

    /// Nothing is hooked while suspended.
    pub fn suspend(&mut self, on: bool) {
        if std::mem::replace(&mut self.suspended, on) != on {
            log::info(format!("the keyboard hook is suspended: {on}"));
            post(self.thread, SUSPEND, on as usize);
        }
    }

    /// After the lock screen or sleep, which swallow releases.
    pub fn reset(&self) {
        post(self.thread, RESET, 0);
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        post(self.thread, STOP, 0);
        if self.ended.take().is_some_and(|t| t.join().is_err()) {
            log::error("the keyboard hook's thread had crashed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: u32 = 0x31;
    const F13: u32 = 0x7C;
    const LEFT: u32 = VK_LWIN.0 as u32;

    fn state() -> State {
        State {
            translated: vec![Translated {
                key: ONE as u16,
                shortcut: 0,
                private: Private::Key(F13 as u16),
            }],
            ..State::default()
        }
    }

    fn press(s: &mut State, key: u32, down: bool) -> (Verdict, Option<Task>) {
        s.key(key, down, 0, false, || true)
    }

    #[test]
    fn a_number_alone_stays_and_with_win_is_translated() {
        let mut s = state();
        assert_eq!(press(&mut s, ONE, true), (Verdict::Pass, None));
        assert_eq!(press(&mut s, ONE, false), (Verdict::Pass, None));
        assert_eq!(press(&mut s, LEFT, true).1, Some(Task::Win(true)));
        let translated = (Verdict::Swallow, Some(Task::Translate(0)));
        assert_eq!(press(&mut s, ONE, true), translated);
        assert_eq!(press(&mut s, ONE, true), (Verdict::Swallow, None));
        assert_eq!(press(&mut s, ONE, false), (Verdict::Swallow, None));
    }

    #[test]
    fn win_waits_until_the_sent_key_is_back() {
        let mut s = state();
        press(&mut s, LEFT, true);
        press(&mut s, ONE, true);
        let up = press(&mut s, LEFT, false);
        assert_eq!(up, (Verdict::Swallow, Some(Task::Win(false))));
        assert_eq!(s.waiting, [LEFT]);
        assert_eq!(s.key(F13, true, 0, true, || true).1, None);
        assert_eq!(s.key(F13, false, 0, true, || true).1, Some(Task::Flush));
        assert_eq!(press(&mut s, ONE, false).0, Verdict::Swallow);
    }

    #[test]
    fn a_win_key_released_unseen_is_noticed_later() {
        let mut s = state();
        press(&mut s, LEFT, true);
        let late = s.key(ONE, true, STALE_MS + 1, false, || false);
        assert_eq!(late, (Verdict::Pass, None));
        assert!(!s.win);
    }
}
