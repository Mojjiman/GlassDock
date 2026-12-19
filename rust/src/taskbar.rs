//! Explorer and its taskbar stay alive, so that every Windows shortcut keeps working, but out of sight: auto-hide
//! frees the room it takes, hiding its window makes it invisible, and it is hidden again whenever Explorer shows it.
//! What was changed is written down first, so that the watchdog, the next start or `--restore-taskbar` can undo it
//! after a crash or a power cut. Port of `TaskbarHider`, `TaskbarRestorer`, `TaskbarJournal` and `ExplorerTaskbars`.

use crate::json::Value;
use crate::settings::{root, write_atomic};
use crate::window::{self, set_timer, stop_timer};
use crate::{log, tasks};
use std::path::PathBuf;
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::HWINEVENTHOOK;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub const PRIMARY: PCWSTR = w!("Shell_TrayWnd");
const SECONDARY: PCWSTR = w!("Shell_SecondaryTrayWnd");
/// Explorer's window with the buttons of the open programs.
const TASK_BAND: &str = "MSTaskSwWClass";
/// The property of a tray window that names who gets programs' ITaskbarList calls (badges, progress).
pub const BAND_PROPERTY: PCWSTR = w!("TaskbandHWND");

const POLL_MS: u32 = 250;
const VERIFY_MS: u32 = 500;

// ---- Explorer's windows ---------------------------------------------------------------------------------

/// Explorer's own taskbars of this class, never another program's imitation (or the dock's).
fn explorers(class: PCWSTR) -> Vec<HWND> {
    let mut found = Vec::new();
    let mut last = HWND::default();
    while let Ok(next) = unsafe { FindWindowExW(None, last, class, None) } {
        last = next;
        let exe = tasks::exe_of(next).unwrap_or_default();
        if process_of(next) != std::process::id()
            && exe.to_ascii_lowercase().ends_with(r"\explorer.exe")
        {
            found.push(next);
        }
    }
    found
}

pub fn primary() -> Option<HWND> {
    explorers(PRIMARY).first().copied()
}

pub fn process_of(window: HWND) -> u32 {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut id)) };
    id
}

/// Explorer's task band, a few levels below its tray.
pub fn task_band(tray: HWND) -> Option<HWND> {
    unsafe extern "system" fn look(window: HWND, found: LPARAM) -> BOOL {
        if tasks::class(window) != TASK_BAND {
            return true.into();
        }
        unsafe { *(found.0 as *mut Option<HWND>) = Some(window) };
        false.into()
    }
    let mut found: Option<HWND> = None;
    // Also "fails" when the search ends early because it found something.
    let _ = unsafe { EnumChildWindows(tray, Some(look), LPARAM(&raw mut found as isize)) };
    found
}

/// Points programs' ITaskbarList calls back at Explorer. Without it they would go nowhere until Explorer restarts.
pub fn give_back_band() {
    let Some(tray) = primary() else { return };
    let now = HWND(unsafe { GetPropW(tray, BAND_PROPERTY) }.0);
    if !now.is_invalid() && unsafe { IsWindow(now) }.as_bool() {
        return;
    }
    let Some(band) = task_band(tray) else {
        log::warn("Explorer's task band was not found; ITaskbarList calls go nowhere");
        return;
    };
    match unsafe { SetPropW(tray, BAND_PROPERTY, HANDLE(band.0)) } {
        Ok(()) => log::info("ITaskbarList calls go to Explorer again"),
        Err(e) => log::warn(format!("giving ITaskbarList back to Explorer failed: {e}")),
    }
}

fn appbar(state: u32) -> APPBARDATA {
    APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        // Named, so that the dock's own tray passes the question on to Explorer.
        hWnd: primary().unwrap_or_default(),
        lParam: LPARAM(state as isize),
        ..Default::default()
    }
}

fn state() -> u32 {
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut appbar(0)) as u32 }
}

/// It counts for every one of Explorer's taskbars.
fn set_state(state: u32) {
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut appbar(state)) };
}

// ---- what was changed -----------------------------------------------------------------------------------

/// The same file as the C# dock's, so that either can undo what the other left behind.
pub struct Journal {
    owner: u32,
    /// Tells the owner from a later process with the same number.
    started: f64,
    state: u32,
}

fn journal_file() -> PathBuf {
    root().join("state").join("taskbar-journal.json")
}

impl Journal {
    fn load() -> Option<Self> {
        let text = match std::fs::read_to_string(journal_file()) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                log::error(format!("the taskbar journal is unreadable: {e}"));
                return Some(Self::unknown());
            }
        };
        match Value::parse(&text) {
            Ok(all) => Some(Self::read(&all)),
            Err(e) => {
                log::error(format!("the taskbar journal is broken: {e}"));
                Some(Self::unknown())
            }
        }
    }

    /// Shown and without auto-hide, as Windows comes.
    fn unknown() -> Self {
        Self {
            owner: 0,
            started: 0.0,
            state: ABS_ALWAYSONTOP,
        }
    }

    fn read(all: &Value) -> Self {
        let number = |name| all.get(name).number();
        Self {
            owner: number("ownerPid").unwrap_or(0.0) as u32,
            started: number("ownerStartFileTime").unwrap_or(0.0),
            state: number("originalAppBarState").map_or(ABS_ALWAYSONTOP, |n| n as u32),
        }
    }

    fn written(&self) -> Value {
        let mut all = Value::default();
        all.set("version", 1);
        all.set("ownerPid", f64::from(self.owner));
        all.set("ownerStartFileTime", self.started);
        all.set("originalAppBarState", f64::from(self.state));
        *all.entry("hiddenClasses") = Value::List(vec!["Shell_TrayWnd".into()]);
        all
    }

    fn owner_lives(&self) -> bool {
        self.owner != 0 && started(self.owner) == Some(self.started)
    }
}

/// When a process that still runs was started. One that has ended can be asked as long as somebody holds on to it.
fn started(process: u32) -> Option<f64> {
    unsafe {
        let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
        let process = Owned::new(OpenProcess(access, false, process).ok()?);
        if WaitForSingleObject(*process, 0) == WAIT_OBJECT_0 {
            return None;
        }
        let mut times = [FILETIME::default(); 4];
        let [born, ended, kernel, user] = &mut times;
        GetProcessTimes(*process, born, ended, kernel, user).ok()?;
        let born = u64::from(times[0].dwHighDateTime) << 32 | u64::from(times[0].dwLowDateTime);
        // Rounded like the number in the file, so the two can be compared.
        Some(born as f64)
    }
}

fn show(window: HWND, on: bool) {
    let how = if on { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
    let flags = how | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    if let Err(e) = unsafe { SetWindowPos(window, None, 0, 0, 0, 0, flags) } {
        log::warn(format!("showing Explorer's taskbar ({on}) failed: {e}"));
    }
}

fn restore(journal: &Journal, why: &str) {
    log::info(format!(
        "giving Explorer its taskbar back ({why}); it was in state {}",
        journal.state
    ));
    for class in [PRIMARY, SECONDARY] {
        explorers(class).into_iter().for_each(|bar| show(bar, true));
    }
    give_back_band();
    set_state(journal.state);
    let now = state();
    if now != journal.state {
        log::warn(format!("the taskbar is in state {now} after that"));
    }
    if let Err(e) = std::fs::remove_file(journal_file())
        && e.kind() != std::io::ErrorKind::NotFound
    {
        log::error(format!("deleting the taskbar journal failed: {e}"));
    }
}

/// Undoes what a dock left behind that is gone.
pub fn recover(why: &str) {
    match Journal::load() {
        Some(journal) if !journal.owner_lives() => restore(&journal, why),
        _ => {}
    }
}

/// Puts the taskbar back if this dock has hidden it.
pub fn restore_now(why: &str) {
    if let Some(journal) = Journal::load() {
        restore(&journal, why);
    }
}

/// The same, but not for another dock's.
pub fn restore_own(why: &str) {
    match Journal::load() {
        Some(journal) if journal.owner == std::process::id() => restore(&journal, why),
        _ => {}
    }
}

/// `--restore-taskbar`: whatever happened, the taskbar shows again.
pub fn restore_by_hand() {
    let journal = Journal::load().unwrap_or_else(|| Journal {
        state: state(),
        ..Journal::unknown()
    });
    restore(&journal, "command line");
}

// ---- hiding ---------------------------------------------------------------------------------------------

/// Hides Explorer's taskbar as long as it lives.
pub struct Hider {
    host: HWND,
    /// The timers that poll and verify.
    timers: [usize; 2],
    journal: Journal,
    tray: Option<HWND>,
    hook: Option<HWINEVENTHOOK>,
}

impl Hider {
    /// `host` gets these timers; hand them to `tick`. None when a crash could not be undone, as nothing is hidden then.
    pub fn new(host: HWND, timers: [usize; 2]) -> Option<Self> {
        let own = std::process::id();
        // A journal that is there holds the real state: the taskbar is already changed by now.
        let before = Journal::load().map_or_else(state, |j| j.state);
        let journal = Journal {
            owner: own,
            started: started(own).unwrap_or(0.0),
            state: before,
        };
        if let Err(e) = write_atomic(&journal_file(), &journal.written().pretty(), false) {
            log::error(format!(
                "the taskbar stays, as writing its journal failed: {e}"
            ));
            return None;
        }
        log::info(format!(
            "hiding Explorer's taskbar; it is in state {before}"
        ));
        let mut hider = Self {
            host,
            timers,
            journal,
            tray: None,
            hook: None,
        };
        hider.begin(before);
        set_timer(host, timers[0], POLL_MS);
        Some(hider)
    }

    fn begin(&mut self, before: u32) {
        set_state(ABS_AUTOHIDE | before & ABS_ALWAYSONTOP);
        self.tray = primary();
        self.hide("at first");
        if let Some(old) = self.hook.take() {
            window::unwatch(old);
        }
        // Without it the poll still finds the taskbar, a little later.
        self.hook = self.tray.and_then(|tray| {
            window::watch_process(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, process_of(tray))
        });
        set_timer(self.host, self.timers[1], VERIFY_MS);
    }

    fn hide(&self, why: &str) {
        let Some(tray) = self.tray else { return };
        if unsafe { IsWindowVisible(tray) }.as_bool() {
            show(tray, false);
            log::debug(format!("hid Explorer's taskbar ({why})"));
        }
    }

    /// Explorer showed this window.
    pub fn shown(&self, window: isize) {
        if self.tray.is_some_and(|t| t.0 as isize == window) {
            self.hide("it was shown");
        }
    }

    /// The screens or settings changed, after which Explorer arranges its bar anew.
    pub fn again(&self, why: &str) {
        self.hide(why);
    }

    pub fn tick(&mut self, timer: usize) {
        if timer == self.timers[0] {
            if self.tray.is_none_or(|t| !unsafe { IsWindow(t) }.as_bool()) {
                self.tray = primary();
            }
            return self.hide("poll");
        }
        stop_timer(self.host, timer);
        let now = state();
        if now & ABS_AUTOHIDE != 0 {
            return log::info("Explorer's taskbar is hidden and leaves its room free");
        }
        log::warn(format!("auto-hide was not taken (state {now}); once more"));
        set_state(ABS_AUTOHIDE | now & ABS_ALWAYSONTOP);
        if state() & ABS_AUTOHIDE == 0 {
            log::error(
                "Explorer keeps its taskbar's room; turning on auto-hide in Windows' settings helps",
            );
        }
    }

    /// A new Explorer has made a new taskbar.
    pub fn explorer_restarted(&mut self) {
        self.begin(state());
    }
}

impl Drop for Hider {
    fn drop(&mut self) {
        for timer in self.timers {
            stop_timer(self.host, timer);
        }
        if let Some(hook) = self.hook.take() {
            window::unwatch(hook);
        }
        restore(&self.journal, "the dock lets go of it");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_journal_of_the_other_dock() {
        let text = r#"{ "version": 1, "ownerPid": 4242, "ownerStartFileTime": 134105184001234567,
            "originalAppBarState": 3, "hiddenClasses": ["Shell_TrayWnd"] }"#;
        let journal = Journal::read(&Value::parse(text).unwrap());
        assert_eq!((journal.owner, journal.state), (4242, 3));
        assert_eq!(journal.started, 134105184001234567u64 as f64);
        let again = Journal::read(&Value::parse(&journal.written().pretty()).unwrap());
        assert_eq!((again.owner, again.state), (4242, 3));
        assert_eq!(again.started, journal.started);
    }

    #[test]
    fn a_process_lives_only_with_its_own_start_time() {
        let own = std::process::id();
        let mut journal = Journal {
            owner: own,
            started: started(own).unwrap(),
            state: 0,
        };
        assert!(journal.owner_lives());
        journal.started += 1e7;
        assert!(!journal.owner_lives());
    }
}
