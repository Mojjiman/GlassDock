//! A small window that shows one picture, such as the label over an icon. DWM keeps the picture, so moving the
//! window draws nothing.

use crate::canvas::{Canvas, Picture};
use crate::log;
use crate::scene::size;
use crate::window::{Role, create};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{Compositor, SpriteVisual};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result};

/// What the compositor draws in a window lasts as long as this does.
pub fn attach(compositor: &Compositor, hwnd: HWND) -> Result<DesktopWindowTarget> {
    let interop: ICompositorDesktopInterop = compositor.cast()?;
    unsafe { interop.CreateDesktopWindowTarget(hwnd, true) }
}

pub struct Popup {
    pub hwnd: HWND,
    _target: DesktopWindowTarget,
    visual: SpriteVisual,
    canvas: Canvas,
    picture: Option<Picture>,
    size: (i32, i32),
    at: (i32, i32),
    shown: bool,
}

impl Popup {
    pub fn new(
        compositor: &Compositor,
        canvas: &Canvas,
        role: Role,
        name: &str,
        style: WINDOW_EX_STYLE,
        owner: Option<HWND>,
    ) -> Result<Self> {
        let hwnd = create(role, name, style, owner)?;
        let target = attach(compositor, hwnd)?;
        let visual = compositor.CreateSpriteVisual()?;
        target.SetRoot(&visual)?;
        Ok(Self {
            hwnd,
            _target: target,
            visual,
            canvas: canvas.clone(),
            picture: None,
            size: (0, 0),
            at: (0, 0),
            shown: false,
        })
    }

    pub fn draw(&mut self, width: i32, height: i32, pixels: &[u32]) -> Result<()> {
        if self.size != (width, height) || self.picture.is_none() {
            let picture = self.canvas.picture(width, height)?;
            self.visual.SetBrush(&picture.brush)?;
            self.visual.SetSize(size(width as f32, height as f32))?;
            self.picture = Some(picture);
            self.size = (width, height);
            if self.shown {
                self.set_place(self.at)?;
            }
        }
        match &self.picture {
            Some(picture) => self.canvas.upload(picture, width, pixels),
            None => Ok(()),
        }
    }

    pub fn size(&self) -> (i32, i32) {
        self.size
    }

    /// Its left top corner on the screen.
    pub fn at(&self) -> (i32, i32) {
        self.at
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// Shows the window at this place on the screen without activating it.
    pub fn show(&mut self, at: (i32, i32)) -> Result<()> {
        if self.shown && self.at == at {
            return Ok(());
        }
        self.set_place(at)?;
        self.shown = true;
        Ok(())
    }

    fn set_place(&mut self, at: (i32, i32)) -> Result<()> {
        self.at = at;
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let (width, height) = self.size;
        unsafe { SetWindowPos(self.hwnd, HWND_TOPMOST, at.0, at.1, width, height, flags) }
    }

    pub fn hide(&mut self) {
        if std::mem::take(&mut self.shown) {
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }
}

impl std::ops::Drop for Popup {
    fn drop(&mut self) {
        // Already gone when its owner was destroyed first.
        if unsafe { IsWindow(self.hwnd) }.as_bool()
            && let Err(e) = unsafe { DestroyWindow(self.hwnd) }
        {
            log::warn(format!("closing a popup failed: {e}"));
        }
    }
}
