//! What lies behind the dock. The glass only knows the wallpaper, so the live backdrop must take over while a
//! window is there; and a maximized window leaves a strip of wallpaper around the pill that wants a band.

use crate::lens::Rect;
use crate::log;
use crate::tasks::{class, cloaked, exe_of};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::WindowsAndMessaging::*;

const TASKBARS: [&str; 2] = ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"];
const DESKTOP: [&str; 2] = ["Progman", "WorkerW"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Behind {
    /// A window reaches behind the pill.
    pub covered: bool,
    pub maximized: bool,
}

struct Search {
    pill: Rect,
    monitor: HMONITOR,
    own: u32,
    covering: Option<HWND>,
    maximized: bool,
}

pub fn look(pill: Rect, monitor: HMONITOR) -> Behind {
    let mut search = Search {
        pill,
        monitor,
        own: std::process::id(),
        covering: None,
        maximized: false,
    };
    // It fails when the search ends early, which is no failure.
    let _ = unsafe { EnumWindows(Some(see), LPARAM(&raw mut search as isize)) };
    if let Some(window) = search.covering {
        let exe = exe_of(window).unwrap_or_default();
        let class = class(window);
        log::debug(format!("behind the dock: {class} of {exe}"));
    }
    Behind {
        covered: search.covering.is_some(),
        maximized: search.maximized,
    }
}

unsafe extern "system" fn see(window: HWND, search: LPARAM) -> BOOL {
    let search = unsafe { &mut *(search.0 as *mut Search) };
    unsafe {
        if !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() || cloaked(window) {
            return true.into();
        }
        let mut owner = 0;
        GetWindowThreadProcessId(window, Some(&mut owner));
        if owner == search.own {
            return true.into();
        }
        // Win+D lifts the desktop over the windows and leaves them as they are. From the top down, whatever comes
        // after the desktop is out of sight.
        if DESKTOP.contains(&class(window).as_str()) && reaches(window, search.pill) {
            return false.into();
        }
        if !search.maximized && IsZoomed(window).as_bool() {
            search.maximized =
                MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) == search.monitor;
        }
        if search.covering.is_none() && covers(window, search.pill) {
            search.covering = Some(window);
        }
    }
    (search.covering.is_none() || !search.maximized).into()
}

fn covers(window: HWND, pill: Rect) -> bool {
    let style = unsafe { GetWindowLongPtrW(window, GWL_EXSTYLE) } as u32;
    // Overlays of games and recorders are drawn but hide nothing.
    if WINDOW_EX_STYLE(style).contains(WS_EX_TRANSPARENT) {
        return false;
    }
    reaches(window, pill) && !TASKBARS.contains(&class(window).as_str())
}

fn reaches(window: HWND, place: Rect) -> bool {
    let mut frame = RECT::default();
    let size = size_of::<RECT>() as u32;
    let known = unsafe {
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut frame).cast(),
            size,
        )
    };
    known.is_ok() && Rect::from(frame).common(place).is_some()
}
