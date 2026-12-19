//! Decides whether a game, video or presentation fills the dock's screen. Windows' hints say when to look; what
//! counts is the window itself. Port of `FullscreenMonitor`.

use crate::activate::{front, is_launcher};
use crate::lens::Rect;
use crate::log;
use crate::tasks::{class, cloaked, exe_of};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// What the shell's hook says about a window that starts or stops filling its screen; not in the headers.
pub const HSHELL_ENTERS: u32 = 53;
pub const HSHELL_LEAVES: u32 = 54;

const IGNORED: [&str; 6] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "XamlExplorerHostIslandWindow",
    "Windows.UI.Core.CoreWindow",
];

#[derive(Default)]
pub struct Fullscreen {
    /// Windows that fill their screen, the one in front last.
    known: Vec<isize>,
    /// Windows the shell named.
    named: Vec<isize>,
}

impl Fullscreen {
    pub fn named(&mut self, window: isize, fills: bool) {
        self.named.retain(|w| *w != window);
        if fills {
            self.named.push(window);
        } else {
            self.known.retain(|w| *w != window);
        }
    }

    /// Does anything fill this monitor now? `in_use`: the user is at the dock, which then stays over the game.
    pub fn check(&mut self, monitor: HMONITOR, screen: Rect, in_use: bool) -> bool {
        let front = front();
        let fills = |window: isize, named: bool| {
            let window = HWND(window as _);
            fills(window, named) && monitor_of(window) == monitor && area(window).holds(screen)
        };
        self.named
            .retain(|w| unsafe { IsWindow(HWND(*w as _)) }.as_bool());
        // A game stays full-screen behind a small window of another program that lies over everything.
        let aside = front.is_invalid()
            || monitor_of(front) != monitor
            || own(front)
            || is_launcher(front)
            || on_top(front);
        let at_front = front.0 as isize;
        let named = &self.named;
        self.known
            .retain(|w| (*w == at_front || aside) && fills(*w, named.contains(w)));
        if !self.known.contains(&at_front) && fills(at_front, named.contains(&at_front)) {
            let exe = exe_of(front).unwrap_or_default();
            log::debug(format!("{} of {exe} fills the screen", class(front)));
            self.known.push(at_front);
        }
        // The game is still there behind Start, but the user asked for the shell.
        let full = !self.known.is_empty() || presents();
        full && !in_use && !own(front) && !is_launcher(front)
    }
}

fn presents() -> bool {
    let state = unsafe { SHQueryUserNotificationState() };
    matches!(
        state,
        Ok(QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE)
    )
}

fn monitor_of(window: HWND) -> HMONITOR {
    unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) }
}

fn own(window: HWND) -> bool {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process == std::process::id()
}

fn on_top(window: HWND) -> bool {
    let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32;
    WINDOW_EX_STYLE(style).contains(WS_EX_TOPMOST)
}

/// The frame of a maximized window hangs over the screen's edges, so it would pass for full-screen; only the
/// shell can tell the two apart.
fn fills(window: HWND, named: bool) -> bool {
    unsafe {
        IsWindowVisible(window).as_bool()
            && !IsIconic(window).as_bool()
            && (named || !IsZoomed(window).as_bool())
            && !cloaked(window)
            && !own(window)
            && !IGNORED.contains(&class(window).as_str())
    }
}

fn area(window: HWND) -> Rect {
    let mut area = RECT::default();
    // A window that closed meanwhile holds nothing.
    let _ = unsafe { GetWindowRect(window, &mut area) };
    area.into()
}
