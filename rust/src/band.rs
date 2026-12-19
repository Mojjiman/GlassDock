//! Fills the strip under a maximized window. Such a window stops at the room kept for the dock, so the wallpaper
//! would show around the pill; a band in the dock's glass makes it read like a taskbar.

use crate::lens::Rect;
use crate::log;
use crate::look::{Look, fade};
use crate::popup::attach;
use crate::scene::{frosted, size};
use crate::window::{self, PICTURE, Role};
use windows::UI::Color;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::Result;

/// The pill's light tint over a whole edge would only look like a blurred wallpaper.
const LEAST_ALPHA: u8 = 0xC0;

pub struct Band {
    hwnd: HWND,
    _target: DesktopWindowTarget,
    frost: Option<(SpriteVisual, CompositionRoundedRectangleGeometry)>,
    tint: CompositionColorBrush,
}

fn colour(look: &Look) -> Color {
    fade(look.tint, look.tint.A.max(LEAST_ALPHA))
}

impl Band {
    pub fn new(compositor: &Compositor, look: &Look) -> Result<Self> {
        let hwnd = window::create(Role::Picture, "GlassDock Band", PICTURE, None)?;
        let target = attach(compositor, hwnd)?;
        let root = compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let layers = root.Children()?;
        let mut frost = None;
        if look.backdrop {
            window::use_backdrop(hwnd);
            let found = frosted(compositor, 0.0)?;
            layers.InsertAtTop(&found.0)?;
            frost = Some(found);
        }
        let tint = compositor.CreateSpriteVisual()?;
        tint.SetRelativeSizeAdjustment(size(1.0, 1.0))?;
        let brush = compositor.CreateColorBrushWithColor(colour(look))?;
        tint.SetBrush(&brush)?;
        root.SetRelativeSizeAdjustment(size(1.0, 1.0))?;
        layers.InsertAtTop(&tint)?;
        Ok(Self {
            hwnd,
            _target: target,
            frost,
            tint: brush,
        })
    }

    pub fn thin(&self, look: &Look) -> Result<()> {
        self.tint.SetColor(colour(look))
    }

    /// Shows it right below the dock's own window.
    pub fn show(&self, at: Rect, dock: HWND) -> Result<()> {
        let (w, h) = (at.width(), at.height());
        if let Some((visual, shape)) = &self.frost {
            visual.SetSize(size(w as f32, h as f32))?;
            shape.SetSize(size(w as f32, h as f32))?;
        }
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        unsafe { SetWindowPos(self.hwnd, dock, at.left, at.top, w, h, flags) }
    }
}

impl Drop for Band {
    fn drop(&mut self) {
        if let Err(e) = unsafe { DestroyWindow(self.hwnd) } {
            log::warn(format!("closing the band failed: {e}"));
        }
    }
}
