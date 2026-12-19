//! Brings windows to the front although Windows guards the foreground: the documented way first, then stronger
//! ones, each with time to take effect. Never waits in place. Port of `ForegroundActivator`.

use crate::window::{set_timer, stop_timer};
use crate::{keys, log, tasks};
use std::path::Path;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const POLL_MS: u32 = 10;
const STEP: Duration = Duration::from_millis(200);
/// The last step's time; a full-screen game restoring its display mode can take this long.
const GIVE_UP: Duration = Duration::from_millis(1000);
/// Start and search fade out for about 200 ms before they let go of the foreground.
const LAUNCHER_CLOSES: Duration = Duration::from_millis(500);
/// While one of these is in front, nothing else can come to the front.
const LAUNCHERS: [&str; 2] = ["StartMenuExperienceHost.exe", "SearchHost.exe"];

struct Attempt {
    window: isize,
    since: Instant,
    step: usize,
    step_ends: Instant,
}

pub struct Activator {
    host: HWND,
    timer: usize,
    attempt: Option<Attempt>,
    /// What comes forward once Start has gone.
    waiting: Option<(isize, Instant)>,
    /// When Start was last told to close.
    dismissed: Option<Instant>,
}

pub fn front() -> HWND {
    unsafe { GetForegroundWindow() }
}

/// Is it Start's or search's window?
pub fn is_launcher(window: HWND) -> bool {
    let exe = tasks::exe_of(window);
    let name = exe.as_deref().and_then(|e| Path::new(e).file_name());
    name.is_some_and(|name| LAUNCHERS.iter().any(|l| name.eq_ignore_ascii_case(l)))
}

fn describe(window: HWND) -> String {
    let exe = tasks::exe_of(window).unwrap_or_default();
    format!("{:#x} ({exe})", window.0 as isize)
}

impl Activator {
    /// `host` gets this timer while something is under way; hand it to `tick`.
    pub fn new(host: HWND, timer: usize) -> Self {
        Self {
            host,
            timer,
            attempt: None,
            waiting: None,
            dismissed: None,
        }
    }

    pub fn activate(&mut self, window: isize) {
        let hwnd = HWND(window as _);
        let same = self.attempt.as_ref().is_some_and(|a| a.window == window);
        if same || !unsafe { IsWindow(hwnd) }.as_bool() {
            return;
        }
        self.attempt = None;
        if self.dismiss_launcher() {
            self.waiting = Some((window, Instant::now()));
        } else {
            if unsafe { IsIconic(hwnd) }.as_bool() {
                let _ = unsafe { ShowWindowAsync(hwnd, SW_RESTORE) };
            }
            let now = Instant::now();
            let mut attempt = Attempt {
                window,
                since: now,
                step: 0,
                step_ends: now,
            };
            attempt.run();
            self.attempt = Some(attempt);
        }
        set_timer(self.host, self.timer, POLL_MS);
    }

    /// Closes Start or search if it is in front, with the Esc a user would press: it goes to Start, so it cannot
    /// reach a game. A second one after Start has gone would, so there is one per closing. True if it was open.
    pub fn dismiss_launcher(&mut self) -> bool {
        if !is_launcher(front()) {
            return false;
        }
        if self.dismissed.is_none_or(|t| t.elapsed() > LAUNCHER_CLOSES) {
            keys::chord(&[VK_ESCAPE]);
            self.dismissed = Some(Instant::now());
        }
        true
    }

    pub fn tick(&mut self) {
        if let Some((window, since)) = self.waiting {
            if !is_launcher(front()) {
                self.waiting = None;
                self.activate(window);
            } else if since.elapsed() > LAUNCHER_CLOSES {
                self.waiting = None;
                log::warn("Start did not close on Esc; a window stays behind it");
            }
        }
        if self.attempt.as_mut().is_some_and(|a| !a.tick()) {
            self.attempt = None;
        }
        if self.attempt.is_none() && self.waiting.is_none() {
            stop_timer(self.host, self.timer);
        }
    }
}

impl Attempt {
    /// False once it is over.
    fn tick(&mut self) -> bool {
        let window = HWND(self.window as _);
        if !unsafe { IsWindow(window) }.as_bool() {
            return false;
        }
        let took = self.since.elapsed();
        if front() == window {
            if self.step > 0 || took > STEP {
                let ms = took.as_millis();
                log::debug(format!(
                    "window in front at step {} after {ms} ms",
                    self.step
                ));
            }
            return false;
        }
        if Instant::now() < self.step_ends {
            return true;
        }
        if self.step == 3 {
            let (wanted, front) = (describe(window), describe(front()));
            log::warn(format!("could not bring {wanted} forward; {front} stays"));
            return false;
        }
        self.step += 1;
        self.run();
        true
    }

    fn run(&mut self) {
        let window = HWND(self.window as _);
        let sent = unsafe {
            match self.step {
                0 => SetForegroundWindow(window).as_bool(),
                1 => attached(window),
                // A key press counts as the user's and lifts the guard.
                2 => {
                    keys::chord(&[VK_MENU]);
                    SetForegroundWindow(window).as_bool()
                }
                _ => {
                    SwitchToThisWindow(window, true);
                    true
                }
            }
        };
        // A step that was refused needs no time to show.
        let wait = match (sent, self.step) {
            (false, _) => Duration::ZERO,
            (true, 3) => GIVE_UP,
            (true, _) => STEP,
        };
        self.step_ends = Instant::now() + wait;
    }
}

/// Sharing the input state of the thread in front makes the dock count as being in front.
unsafe fn attached(window: HWND) -> bool {
    unsafe {
        let thread = GetWindowThreadProcessId(front(), None);
        let own = GetCurrentThreadId();
        if thread == 0 || thread == own || !AttachThreadInput(own, thread, true).as_bool() {
            return false;
        }
        let raised = BringWindowToTop(window).is_ok();
        let done = SetForegroundWindow(window).as_bool() && raised;
        if !AttachThreadInput(own, thread, false).as_bool() {
            log::warn("letting go of another thread's input failed");
        }
        done
    }
}
