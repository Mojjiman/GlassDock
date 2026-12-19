//! Keeps a strip of the screen free for the dock, so that maximized windows stop at it. The strip always spans the
//! whole edge, because a work area is a rectangle.

use crate::lens::Rect;
use crate::log;
use crate::metrics::Edge;
use crate::window;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;

pub struct AppBar {
    window: HWND,
    at: Option<(Rect, Edge, i32)>,
}

pub fn side(edge: Edge) -> u32 {
    match edge {
        Edge::Left => ABE_LEFT,
        Edge::Top => ABE_TOP,
        Edge::Right => ABE_RIGHT,
        Edge::Bottom => ABE_BOTTOM,
    }
}

impl AppBar {
    /// Windows tells `window` about full-screen programs while a strip is kept.
    pub fn new(window: HWND) -> Self {
        Self { window, at: None }
    }

    fn data(&self) -> APPBARDATA {
        APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.window,
            uCallbackMessage: window::appbar_message(),
            ..Default::default()
        }
    }

    pub fn reserve(&mut self, screen: Rect, edge: Edge, thickness: i32) {
        // Asking for the same place again would be answered with "places changed", endlessly.
        if self.at == Some((screen, edge, thickness)) {
            return;
        }
        let mut data = self.data();
        unsafe {
            if self.at.is_none() && SHAppBarMessage(ABM_NEW, &mut data) == 0 {
                log::warn("Windows keeps no strip for the dock");
                return;
            }
            data.uEdge = side(edge);
            data.rc = native(edge.strip(screen, thickness));
            SHAppBarMessage(ABM_QUERYPOS, &mut data);
            // The answer may lie past another program's bar, but only its near side counts.
            data.rc = native(edge.strip(data.rc.into(), thickness));
            SHAppBarMessage(ABM_SETPOS, &mut data);
        }
        self.at = Some((screen, edge, thickness));
        log::info(format!("kept free for the dock: {:?}", data.rc));
    }

    /// The dock's window moved.
    pub fn moved(&self) {
        if self.at.is_some() {
            unsafe { SHAppBarMessage(ABM_WINDOWPOSCHANGED, &mut self.data()) };
        }
    }

    pub fn release(&mut self) {
        if self.at.take().is_some() {
            unsafe { SHAppBarMessage(ABM_REMOVE, &mut self.data()) };
            log::info("no strip is kept for the dock any more");
        }
    }

    /// A new Explorer knows nothing of the strip.
    pub fn forget(&mut self) {
        self.at = None;
    }
}

impl Drop for AppBar {
    fn drop(&mut self) {
        self.release();
    }
}

fn native(r: Rect) -> RECT {
    RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}
