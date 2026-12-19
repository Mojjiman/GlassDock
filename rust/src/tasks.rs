//! The open windows that belong on a taskbar (docs/design.md §6.2).

use crate::shell::text_property;
use std::collections::HashMap;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// The desktop, the taskbars, and the inside of Store apps (their frame window stands for them).
const SHELL_CLASSES: [&str; 5] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// An HWND, kept as a number so it can go to the icon thread.
    pub handle: isize,
    pub aumid: Option<String>,
    pub exe: Option<String>,
    pub title: String,
}

struct Facts {
    visible: bool,
    /// Suspended apps and windows on another virtual desktop.
    cloaked: bool,
    style: WINDOW_EX_STYLE,
    owned: bool,
    class: String,
    empty: bool,
}

fn belongs_on_taskbar(w: &Facts) -> bool {
    let forced = w.style.contains(WS_EX_APPWINDOW);
    let helper =
        w.owned || w.style.contains(WS_EX_TOOLWINDOW) || w.style.contains(WS_EX_NOACTIVATE);
    w.visible
        && !w.cloaked
        && !w.empty
        && (forced || !helper)
        && !SHELL_CLASSES.contains(&w.class.as_str())
}

pub fn class(h: HWND) -> String {
    let mut class = [0u16; 256];
    let length = unsafe { GetClassNameW(h, &mut class) } as usize;
    String::from_utf16_lossy(&class[..length])
}

/// There, but not drawn.
pub fn cloaked(h: HWND) -> bool {
    let mut cloaked = 0u32;
    let known =
        unsafe { DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4) }.is_ok();
    known && cloaked != 0
}

fn facts(h: HWND) -> Facts {
    let mut area = RECT::default();
    unsafe {
        // A window that closed meanwhile has no size and drops out as empty.
        let sized = GetWindowRect(h, &mut area).is_ok();
        Facts {
            visible: IsWindowVisible(h).as_bool(),
            cloaked: cloaked(h),
            style: WINDOW_EX_STYLE(GetWindowLongPtrW(h, GWL_EXSTYLE) as u32),
            owned: GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()),
            class: class(h),
            empty: !sized || area.right <= area.left || area.bottom <= area.top,
        }
    }
}

/// Remembers each window's exe, which cannot change while the window lives.
#[derive(Default)]
pub struct Tasks {
    exes: HashMap<isize, Option<String>>,
}

impl Tasks {
    /// The taskbar windows, front to back.
    pub fn list(&mut self) -> Result<Vec<Window>> {
        let mut all: Vec<HWND> = Vec::new();
        unsafe { EnumWindows(Some(collect), LPARAM(&raw mut all as isize))? };
        all.retain(|&h| belongs_on_taskbar(&facts(h)));
        self.exes
            .retain(|handle, _| all.iter().any(|h| h.0 as isize == *handle));
        let windows = all.into_iter().map(|h| {
            let handle = h.0 as isize;
            let exe = self.exes.entry(handle).or_insert_with(|| exe_of(h)).clone();
            Window {
                handle,
                aumid: app_id(h),
                exe,
                title: title(h),
            }
        });
        Ok(windows.collect())
    }
}

unsafe extern "system" fn collect(h: HWND, list: LPARAM) -> BOOL {
    unsafe { (*(list.0 as *mut Vec<HWND>)).push(h) };
    true.into()
}

/// The window in front, or the one that owns it (a dialog counts as its app's window).
pub fn foreground() -> isize {
    unsafe { GetAncestor(GetForegroundWindow(), GA_ROOTOWNER) }.0 as isize
}

fn title(h: HWND) -> String {
    let mut text = [0u16; 512];
    let length = unsafe { GetWindowTextW(h, &mut text) } as usize;
    String::from_utf16_lossy(&text[..length])
}

fn app_id(h: HWND) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
        text_property(&store, &PKEY_AppUserModel_ID)
    }
}

/// None when the window closed meanwhile or Windows does not let us ask.
pub fn exe_of(h: HWND) -> Option<String> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    exe_of_process(pid)
}

pub fn exe_of_process(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    let buffer = PWSTR(path.as_mut_ptr());
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let process = Owned::new(process);
        QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, buffer, &mut length).ok()?;
    }
    Some(String::from_utf16_lossy(&path[..length as usize]))
}

/// The "File description" of an exe, which is the name Windows shows for it.
pub fn description(exe: &str) -> Option<String> {
    version_text(exe, "FileDescription")
}

/// For programs that ship a blank description, as SteelSeries Sonar does.
pub fn product(exe: &str) -> Option<String> {
    version_text(exe, "ProductName")
}

fn version_text(exe: &str, what: &str) -> Option<String> {
    let file = HSTRING::from(exe);
    unsafe {
        let size = GetFileVersionInfoSizeW(&file, None);
        if size == 0 {
            return None;
        }
        let mut info = vec![0u8; size as usize];
        GetFileVersionInfoW(&file, 0, size, info.as_mut_ptr().cast()).ok()?;
        let query = |block: &str| {
            let (mut at, mut length) = (std::ptr::null_mut(), 0);
            let block = HSTRING::from(block);
            VerQueryValueW(info.as_ptr().cast(), &block, &mut at, &mut length)
                .as_bool()
                .then_some((at, length as usize))
        };
        let (languages, bytes) = query(r"\VarFileInfo\Translation")?;
        if bytes < 4 {
            return None;
        }
        let [language, codepage] = *languages.cast::<[u16; 2]>();
        let block = format!(r"\StringFileInfo\{language:04x}{codepage:04x}\{what}");
        let (text, length) = query(&block)?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(text.cast(), length));
        let text = text.trim_end_matches('\0').trim();
        (!text.is_empty()).then(|| text.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> Facts {
        Facts {
            visible: true,
            cloaked: false,
            style: WINDOW_EX_STYLE(0),
            owned: false,
            class: "App".into(),
            empty: false,
        }
    }

    #[test]
    fn ordinary_windows_belong_and_helpers_do_not() {
        assert!(belongs_on_taskbar(&app()));
        let others = [
            Facts {
                visible: false,
                ..app()
            },
            Facts {
                cloaked: true,
                ..app()
            },
            Facts {
                empty: true,
                ..app()
            },
            Facts {
                owned: true,
                ..app()
            },
            Facts {
                style: WS_EX_TOOLWINDOW,
                ..app()
            },
            Facts {
                class: "Progman".into(),
                ..app()
            },
        ];
        assert!(!others.iter().any(belongs_on_taskbar));
    }

    #[test]
    fn a_window_can_force_itself_onto_the_taskbar() {
        let style = WS_EX_APPWINDOW | WS_EX_TOOLWINDOW;
        assert!(belongs_on_taskbar(&Facts {
            owned: true,
            style,
            ..app()
        }));
    }
}
