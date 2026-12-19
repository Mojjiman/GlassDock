//! A box to type a name in, over a flyout: a real edit control, so that Korean and every other input works.

use crate::lens::Rect;
use crate::log;
use crate::look::{Look, rgb};
use crate::window::{self, Role};
use windows::UI::Color;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_SETSEL, SetWindowTheme};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const UNDERLINE: f32 = 1.5;
const FONT: &str = "Segoe UI Variable Text";
const SEMI_BOLD: i32 = 600;

/// The box's colours, for its window procedure.
#[derive(Clone, Copy)]
pub struct Inks {
    text: COLORREF,
    back: COLORREF,
    pub back_brush: HBRUSH,
    pub line_brush: HBRUSH,
}

impl Inks {
    pub fn new(text: Color, back: Color, line: Color) -> Self {
        let plain = |c: Color| COLORREF(c.R as u32 | (c.G as u32) << 8 | (c.B as u32) << 16);
        unsafe {
            Self {
                text: plain(text),
                back: plain(back),
                back_brush: CreateSolidBrush(plain(back)),
                line_brush: CreateSolidBrush(plain(line)),
            }
        }
    }

    /// Nothing is drawn with them any more.
    pub fn free(self) {
        for brush in [self.back_brush, self.line_brush] {
            delete(HGDIOBJ(brush.0));
        }
    }

    /// What the edit control asks for before it draws.
    pub fn apply(&self, dc: HDC) -> LRESULT {
        unsafe {
            SetTextColor(dc, self.text);
            SetBkColor(dc, self.back);
        }
        LRESULT(self.back_brush.0 as isize)
    }
}

/// A font for an edit control; `size` is in pixels.
pub fn font(size: f32, weight: i32) -> HFONT {
    let mut shape = LOGFONTW {
        lfHeight: -size.round() as i32,
        lfWeight: weight,
        lfCharSet: DEFAULT_CHARSET,
        lfQuality: CLEARTYPE_QUALITY,
        ..Default::default()
    };
    for (to, from) in shape.lfFaceName.iter_mut().zip(FONT.encode_utf16()) {
        *to = from;
    }
    unsafe { CreateFontIndirectW(&shape) }
}

/// Deletes a brush or a font.
pub fn delete(object: HGDIOBJ) {
    if !object.is_invalid() && !unsafe { DeleteObject(object) }.as_bool() {
        log::debug("a drawing tool stayed in memory");
    }
}

pub struct NameBox {
    pub frame: HWND,
    pub edit: HWND,
    font: HFONT,
    inks: Inks,
}

impl NameBox {
    /// `size` is the text's height in pixels.
    pub fn new(
        owner: HWND,
        at: Rect,
        text: &str,
        size: f32,
        look: &Look,
        scale: f32,
    ) -> Result<Self> {
        let back = if look.dark {
            rgb(0x2E, 0x31, 0x40)
        } else {
            rgb(0xF6, 0xF7, 0xFB)
        };
        let style = WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let frame = window::create(Role::Edit, "GlassDock", style, Some(owner))?;
        unsafe {
            let inks = Inks::new(look.text, back, look.accent);
            let font = font(size, SEMI_BOLD);
            let line = (UNDERLINE * scale).round() as i32;
            let (w, h) = (at.width(), at.height());
            let edit = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                &HSTRING::from(text),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                0,
                0,
                w,
                h - line,
                frame,
                None,
                GetModuleHandleW(None)?,
                None,
            )?;
            let this = Self {
                frame,
                edit,
                font,
                inks,
            };
            window::set_edit(Some((edit, inks)));
            if let Err(e) = SetWindowTheme(edit, w!(""), w!("")) {
                log::debug(format!("the name box keeps its theme: {e}"));
            }
            SendMessageW(edit, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
            SetWindowPos(frame, HWND_TOPMOST, at.left, at.top, w, h, SWP_SHOWWINDOW)?;
            if !SetForegroundWindow(frame).as_bool() {
                log::debug("the name box did not come to the front");
            }
            SetFocus(edit)?;
            SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
            Ok(this)
        }
    }

    pub fn text(&self) -> String {
        let mut text = [0u16; 256];
        let length = unsafe { GetWindowTextW(self.edit, &mut text) };
        let text = String::from_utf16_lossy(&text[..length as usize]);
        text.trim().into()
    }
}

impl Drop for NameBox {
    fn drop(&mut self) {
        window::set_edit(None);
        unsafe {
            // Gone already when the flyout below it was closed first.
            if IsWindow(self.frame).as_bool()
                && let Err(e) = DestroyWindow(self.frame)
            {
                log::warn(format!("closing the name box failed: {e}"));
            }
        }
        delete(HGDIOBJ(self.font.0));
        self.inks.free();
    }
}
