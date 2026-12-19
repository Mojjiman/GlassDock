//! Files held over the dock by another program.

use crate::log;
use crate::window::{self, Event};
use std::cell::Cell;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::core::*;

#[derive(Clone, Debug)]
pub enum Held {
    Over(POINT),
    Left,
    Dropped(POINT, Vec<String>),
}

thread_local! {
    /// The dock's answer to the last place: the other program asks again many times a second.
    static ANSWER: Cell<DROPEFFECT> = const { Cell::new(DROPEFFECT_NONE) };
}

pub fn answer(taken: bool) {
    ANSWER.set(if taken {
        DROPEFFECT_LINK
    } else {
        DROPEFFECT_NONE
    });
}

#[implement(IDropTarget)]
struct Target {
    files: Cell<bool>,
}

const FILES: FORMATETC = FORMATETC {
    cfFormat: CF_HDROP.0,
    ptd: std::ptr::null_mut(),
    dwAspect: DVASPECT_CONTENT.0,
    lindex: -1,
    tymed: TYMED_HGLOBAL.0 as u32,
};

/// The window takes files from now on.
pub fn accept(window: HWND) -> Result<()> {
    let target: IDropTarget = Target {
        files: Cell::new(false),
    }
    .into();
    unsafe { RegisterDragDrop(window, &target) }
}

impl Target_Impl {
    fn over(&self, at: &POINTL, effect: *mut DROPEFFECT) {
        let mut allowed = DROPEFFECT_NONE;
        if self.files.get() {
            window::push(Event::Held(Held::Over(POINT { x: at.x, y: at.y })));
            allowed = ANSWER.get();
        }
        // Some programs only allow copying; the dock does neither, it keeps a link.
        unsafe {
            let offered = *effect;
            *effect = match allowed {
                DROPEFFECT_LINK if offered & DROPEFFECT_LINK == DROPEFFECT_NONE => {
                    offered & DROPEFFECT_COPY
                }
                allowed => allowed,
            };
        }
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Option<&IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        let files = data.is_some_and(|d| unsafe { d.QueryGetData(&FILES) } == S_OK);
        self.files.set(files);
        self.over(at, effect);
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.over(at, effect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        window::push(Event::Held(Held::Left));
        Ok(())
    }

    fn Drop(
        &self,
        data: Option<&IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        self.over(at, effect);
        let files = match data {
            Some(data) if unsafe { *effect } != DROPEFFECT_NONE => names(data)
                .inspect_err(|e| log::warn(format!("dropped files are unreadable: {e}")))
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let at = POINT { x: at.x, y: at.y };
        window::push(Event::Held(Held::Dropped(at, files)));
        Ok(())
    }
}

fn names(data: &IDataObject) -> Result<Vec<String>> {
    unsafe {
        let mut medium = data.GetData(&FILES)?;
        let list = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(list, u32::MAX, None);
        let names = (0..count).map(|i| {
            let mut name = vec![0u16; DragQueryFileW(list, i, None) as usize + 1];
            let length = DragQueryFileW(list, i, Some(&mut name));
            String::from_utf16_lossy(&name[..length as usize])
        });
        let names = names.collect();
        ReleaseStgMedium(&mut medium);
        Ok(names)
    }
}

/// Drags a file out of the dock as Explorer would; returns when it was let go.
pub fn drag_out(window: HWND, path: &str) -> Result<()> {
    use windows::Win32::UI::Shell::*;
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
        let effects = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        SHDoDragDrop(window, &data, None, effects)?;
    }
    Ok(())
}
