//! Windows' own pop-up menus, in the dock's theme.

use crate::lens::Rect;
use crate::log;
use crate::metrics::Edge;
use crate::shell::Icon;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub enum Entry<A> {
    Item {
        label: String,
        action: A,
        checked: bool,
        enabled: bool,
        icon: Option<Icon>,
    },
    Line,
    Sub {
        label: String,
        entries: Vec<Entry<A>>,
        enabled: bool,
    },
}

impl<A> Entry<A> {
    pub fn new(label: impl Into<String>, action: A) -> Self {
        Self::Item {
            label: label.into(),
            action,
            checked: false,
            enabled: true,
            icon: None,
        }
    }

    pub fn checked(mut self, on: bool) -> Self {
        if let Self::Item { checked, .. } = &mut self {
            *checked = on;
        }
        self
    }

    pub fn enabled(mut self, on: bool) -> Self {
        match &mut self {
            Self::Item { enabled, .. } | Self::Sub { enabled, .. } => *enabled = on,
            Self::Line => {}
        }
        self
    }

    pub fn icon(mut self, image: Option<Icon>) -> Self {
        if let Self::Item { icon, .. } = &mut self {
            *icon = image;
        }
        self
    }

    pub fn sub(label: &str, entries: Vec<Entry<A>>) -> Self {
        Self::Sub {
            label: label.into(),
            entries,
            enabled: true,
        }
    }
}

/// Where a menu opens: away from the screen edge the dock sits on.
pub enum Anchor {
    Pointer(Edge),
    Tile(Rect, Edge),
}

/// A menu's bitmaps must outlive it.
struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !unsafe { DeleteObject(self.0) }.as_bool() {
            log::warn("a menu icon stayed in memory");
        }
    }
}

struct Root(HMENU);

impl Drop for Root {
    fn drop(&mut self) {
        // Takes the submenus with it.
        if let Err(e) = unsafe { DestroyMenu(self.0) } {
            log::warn(format!("closing a menu failed: {e}"));
        }
    }
}

/// Shows the menu and waits for the user; none when it was closed without a choice.
pub fn show<A>(
    owner: HWND,
    entries: Vec<Entry<A>>,
    anchor: Anchor,
    dark: bool,
) -> Result<Option<A>> {
    follow_theme(dark);
    let mut actions = Vec::new();
    let mut bitmaps = Vec::new();
    let menu = Root(unsafe { CreatePopupMenu()? });
    fill(menu.0, entries, &mut actions, &mut bitmaps)?;
    let (x, y, align) = place(anchor)?;
    let chosen = unsafe {
        // Without the foreground the menu would not close on a click elsewhere.
        if !SetForegroundWindow(owner).as_bool() {
            log::debug("the menu opens without the foreground");
        }
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | align;
        let chosen = TrackPopupMenuEx(menu.0, flags.0, x, y, owner, None);
        // Documented: lets the menu's owner lose the foreground properly.
        if let Err(e) = PostMessageW(owner, WM_NULL, WPARAM(0), LPARAM(0)) {
            log::debug(format!("after a menu: {e}"));
        }
        chosen.0 as usize
    };
    Ok(match chosen {
        0 => None,
        n => Some(actions.swap_remove(n - 1)),
    })
}

fn place(anchor: Anchor) -> Result<(i32, i32, TRACK_POPUP_MENU_FLAGS)> {
    let align = |edge: Edge| match edge {
        Edge::Bottom => TPM_LEFTALIGN | TPM_BOTTOMALIGN,
        Edge::Top | Edge::Left => TPM_LEFTALIGN | TPM_TOPALIGN,
        Edge::Right => TPM_RIGHTALIGN | TPM_TOPALIGN,
    };
    Ok(match anchor {
        Anchor::Pointer(edge) => {
            let mut p = POINT::default();
            unsafe { GetCursorPos(&mut p)? };
            (p.x, p.y, align(edge))
        }
        Anchor::Tile(r, edge) => {
            let (x, y) = match edge {
                Edge::Bottom | Edge::Right => (r.left, r.top),
                Edge::Top => (r.left, r.bottom),
                Edge::Left => (r.right, r.top),
            };
            (x, y, align(edge))
        }
    })
}

fn fill<A>(
    menu: HMENU,
    entries: Vec<Entry<A>>,
    actions: &mut Vec<A>,
    bitmaps: &mut Vec<Bitmap>,
) -> Result<()> {
    let flag = |on: bool, flag: MENU_ITEM_FLAGS| if on { flag } else { MF_STRING };
    for entry in entries {
        unsafe {
            match entry {
                Entry::Line => AppendMenuW(menu, MF_SEPARATOR, 0, None)?,
                Entry::Sub {
                    label,
                    entries,
                    enabled,
                } => {
                    let sub = CreatePopupMenu()?;
                    fill(sub, entries, actions, bitmaps)?;
                    let flags = MF_POPUP | flag(!enabled, MF_GRAYED);
                    AppendMenuW(menu, flags, sub.0 as usize, &written(&label))?;
                }
                Entry::Item {
                    label,
                    action,
                    checked,
                    enabled,
                    icon,
                } => {
                    actions.push(action);
                    let id = actions.len();
                    let flags = flag(checked, MF_CHECKED) | flag(!enabled, MF_GRAYED);
                    AppendMenuW(menu, flags, id, &written(&label))?;
                    if let Some(bitmap) = icon.as_ref().and_then(to_bitmap) {
                        let info = MENUITEMINFOW {
                            cbSize: size_of::<MENUITEMINFOW>() as u32,
                            fMask: MIIM_BITMAP,
                            hbmpItem: bitmap.0,
                            ..Default::default()
                        };
                        bitmaps.push(bitmap);
                        SetMenuItemInfoW(menu, id as u32, false, &info)?;
                    }
                }
            }
        }
    }
    Ok(())
}

/// A lone & would vanish and underline the next letter.
fn written(label: &str) -> HSTRING {
    HSTRING::from(label.replace('&', "&&"))
}

fn to_bitmap(icon: &Icon) -> Option<Bitmap> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: icon.size,
            biHeight: -icon.size,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = std::ptr::null_mut();
    unsafe {
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut pixels, None, 0)
            .inspect_err(|e| log::warn(format!("a menu icon failed: {e}")))
            .ok()?;
        std::ptr::copy_nonoverlapping(icon.pixels.as_ptr(), pixels.cast(), icon.pixels.len());
        Some(Bitmap(bitmap))
    }
}

/// Windows has no documented switch for dark menus; these two have been exported by number since 2019 and
/// Explorer itself uses them. Without them the menus are just light.
fn follow_theme(dark: bool) {
    const SET_PREFERRED_APP_MODE: usize = 135;
    const FLUSH_MENU_THEMES: usize = 136;
    const FORCE_DARK: i32 = 2;
    const FORCE_LIGHT: i32 = 3;
    unsafe {
        let Ok(library) = LoadLibraryW(w!("uxtheme.dll")) else {
            return;
        };
        let find = |number: usize| GetProcAddress(library, PCSTR(number as *const u8));
        if let (Some(set), Some(flush)) = (find(SET_PREFERRED_APP_MODE), find(FLUSH_MENU_THEMES)) {
            let set: extern "system" fn(i32) -> i32 = std::mem::transmute(set);
            let flush: extern "system" fn() = std::mem::transmute(flush);
            set(if dark { FORCE_DARK } else { FORCE_LIGHT });
            flush();
        }
    }
}
