//! Takes the place of the taskbar's notification area. Programs send their icons to whichever window of the class
//! `Shell_TrayWnd` lies on top; this one collects them and passes everything on to Explorer, whose own state stays
//! whole that way. It also takes the ITaskbarList calls, which bring the badges. The messages and their layouts are
//! not documented; they are those that ManagedShell (Apache-2.0) uses.

use crate::lens::Rect;
use crate::window::{self, Event, Word};
use crate::{fullscreen, log, taskbar};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const NOTIFY_CLASS: PCWSTR = w!("TrayNotifyWnd");
const BAND_CLASS: PCWSTR = w!("GlassDock.Band");
const HEIGHT_DIP: f32 = 23.0;
/// How often the window makes sure that it still lies above Explorer's.
const ON_TOP_MS: u32 = 100;

// What the WM_COPYDATA messages to a tray window carry.
const APPBAR_DATA: usize = 0;
const ICON_DATA: usize = 1;
const ICON_PLACE: usize = 3;

// ITaskbarList's messages.
const SET_OVERLAY: u32 = WM_USER + 79;
const MARK_FULLSCREEN: u32 = WM_USER + 60;

/// Icons that stand for Windows' own panels: volume, network, power.
const PANEL_ICONS: [GUID; 3] = [
    GUID::from_u128(0x7820ae73_23e3_4229_82c1_e41cb67d5b9c),
    GUID::from_u128(0x7820ae74_23e3_4229_82c1_e41cb67d5b9c),
    GUID::from_u128(0x7820ae75_23e3_4229_82c1_e41cb67d5b9c),
];

// ---- the messages' layouts ------------------------------------------------------------------------------

/// Handles are 32 bits wide in all of them.
#[repr(C)]
#[derive(Clone, Copy)]
struct NotifyData {
    size: i32,
    window: u32,
    id: u32,
    flags: u32,
    callback: u32,
    icon: u32,
    tip: [u16; 128],
    state: i32,
    state_mask: i32,
    info: [u16; 256],
    version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: GUID,
    balloon_icon: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TrayData {
    unknown: i32,
    message: u32,
    icon: NotifyData,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct IconId {
    magic: i32,
    message: i32,
    size: i32,
    padding: i32,
    window: u32,
    id: u32,
    guid: GUID,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BarData {
    size: i32,
    window: u32,
    callback: u32,
    edge: u32,
    area: RECT,
    param: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BarMessage {
    bar: BarData,
    message: i32,
    padding: i32,
    shared: i64,
    process: u32,
    padding2: i32,
}

/// The message's bytes as this layout; what a shorter message leaves out is zero.
///
/// Only for layouts made of plain numbers.
unsafe fn read<T: Copy>(data: &COPYDATASTRUCT) -> T {
    unsafe {
        let mut value: T = std::mem::zeroed();
        let length = size_of::<T>().min(data.cbData as usize);
        std::ptr::copy_nonoverlapping(
            data.lpData.cast::<u8>(),
            (&raw mut value).cast::<u8>(),
            length,
        );
        value
    }
}

fn text(written: &[u16]) -> String {
    let end = written.iter().position(|c| *c == 0);
    String::from_utf16_lossy(&written[..end.unwrap_or(written.len())])
}

// ---- the icons ------------------------------------------------------------------------------------------

/// A copy of another program's icon, which may go away at any time.
#[derive(Debug)]
pub struct IconCopy(pub HICON);

impl IconCopy {
    fn of(icon: isize) -> Option<Rc<Self>> {
        if icon == 0 {
            return None;
        }
        unsafe { CopyIcon(HICON(icon as _)) }
            .inspect_err(|e| log::debug(format!("an icon could not be copied: {e}")))
            .ok()
            .map(|icon| Rc::new(Self(icon)))
    }
}

impl Drop for IconCopy {
    fn drop(&mut self) {
        if let Err(e) = unsafe { DestroyIcon(self.0) } {
            log::debug(format!("letting go of an icon failed: {e}"));
        }
    }
}

#[derive(Clone, Debug)]
pub struct TrayIcon {
    /// Stays the same while the icon lives.
    pub number: u32,
    window: u32,
    id: u32,
    guid: GUID,
    callback: u32,
    version: u32,
    hidden: bool,
    pub title: String,
    pub image: Option<Rc<IconCopy>>,
    /// Where its program thinks it is, for the windows that open next to it.
    place: Rect,
}

impl TrayIcon {
    fn owner(&self) -> HWND {
        HWND(self.window as i32 as isize as _)
    }

    fn is(&self, data: &NotifyData) -> bool {
        (data.window != 0 && self.window == data.window && self.id == data.id)
            || (data.guid != GUID::zeroed() && self.guid == data.guid)
    }
}

/// What Windows does with an icon message. True when it was right.
fn take(
    icons: &mut Vec<TrayIcon>,
    message: u32,
    data: &NotifyData,
    place: Rect,
    copy: impl Fn(u32) -> Option<Rc<IconCopy>>,
) -> bool {
    let message = NOTIFY_ICON_MESSAGE(message);
    let named = data.guid != GUID::zeroed();
    if data.window == 0 && (!named || message == NIM_ADD) {
        return false;
    }
    let known = icons.iter().position(|i| i.is(data));
    match message {
        NIM_ADD | NIM_MODIFY => {
            let at = known.unwrap_or_else(|| {
                let number = icons.iter().map(|i| i.number).max().unwrap_or(0) + 1;
                icons.push(TrayIcon {
                    number,
                    window: data.window,
                    id: data.id,
                    guid: GUID::zeroed(),
                    callback: 0,
                    version: 0,
                    hidden: false,
                    title: String::new(),
                    image: None,
                    place,
                });
                icons.len() - 1
            });
            let icon = &mut icons[at];
            let has = |flag: NOTIFY_ICON_DATA_FLAGS| data.flags & flag.0 != 0;
            if has(NIF_STATE) {
                icon.hidden = data.state as u32 == NIS_HIDDEN.0;
            }
            let tip = text(&data.tip);
            if has(NIF_TIP) && !tip.is_empty() {
                icon.title = tip;
            }
            if has(NIF_ICON) {
                let image = copy(data.icon);
                // One that cannot be read leaves the old one.
                if image.is_some() || data.icon == 0 {
                    icon.image = image;
                }
            }
            if data.window != 0 {
                (icon.window, icon.id) = (data.window, data.id);
            }
            if has(NIF_GUID) {
                icon.guid = data.guid;
            }
            if (1..=NOTIFYICON_VERSION_4).contains(&data.version) {
                icon.version = data.version;
            }
            if has(NIF_MESSAGE) {
                icon.callback = data.callback;
            }
            if known.is_none() && icon.window == 0 {
                icons.remove(at);
                return false;
            }
            known.is_some() || message == NIM_ADD
        }
        NIM_DELETE => known.map(|at| icons.remove(at)).is_some(),
        NIM_SETVERSION => {
            if let Some(at) = known
                && data.version <= NOTIFYICON_VERSION_4
            {
                icons[at].version = data.version;
            }
            data.version <= NOTIFYICON_VERSION_4
        }
        _ => true,
    }
}

// ---- the windows ----------------------------------------------------------------------------------------

thread_local! {
    static ICONS: RefCell<Vec<TrayIcon>> = const { RefCell::new(Vec::new()) };
    static EXPLORER: Cell<Option<HWND>> = const { Cell::new(None) };
    static EXPLORER_BAND: Cell<Option<HWND>> = const { Cell::new(None) };
    static SHELL_HOOK: Cell<u32> = const { Cell::new(0) };
    /// What programs are told about the taskbar's place: the dock's pill and edge.
    static PLACE: Cell<(Rect, u32)> = const { Cell::new((Rect { left: 0, top: 0, right: 0, bottom: 0 }, ABE_BOTTOM)) };
}

/// Explorer's tray window, looked for again when it has gone.
fn explorer() -> Option<HWND> {
    let alive = |w: &HWND| unsafe { IsWindow(*w) }.as_bool();
    let found = EXPLORER.get().filter(alive).or_else(taskbar::primary);
    EXPLORER.set(found);
    found
}

pub struct Tray {
    window: HWND,
    band: HWND,
}

impl Tray {
    pub fn new(scale: f32) -> Result<Self> {
        unsafe {
            SHELL_HOOK.set(RegisterWindowMessageW(w!("SHELLHOOK")));
            let instance = GetModuleHandleW(None)?;
            let register = |name: PCWSTR, procedure: WNDPROC| {
                let class = WNDCLASSW {
                    style: CS_DBLCLKS,
                    lpfnWndProc: procedure,
                    hInstance: instance.into(),
                    lpszClassName: name,
                    ..Default::default()
                };
                match RegisterClassW(&class) {
                    0 => Err(Error::from_win32()),
                    _ => Ok(()),
                }
            };
            register(taskbar::PRIMARY, Some(tray_proc))?;
            register(NOTIFY_CLASS, Some(plain_proc))?;
            register(BAND_CLASS, Some(band_proc))?;
            let (width, height) = (GetSystemMetrics(SM_CXSCREEN), (HEIGHT_DIP * scale) as i32);
            let clipped = WS_CLIPCHILDREN | WS_CLIPSIBLINGS;
            let window = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                taskbar::PRIMARY,
                w!(""),
                WS_POPUP | clipped,
                0,
                0,
                width,
                height,
                None,
                None,
                instance,
                None,
            )?;
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                NOTIFY_CLASS,
                None,
                WS_CHILD | clipped,
                0,
                0,
                width,
                height,
                window,
                None,
                instance,
                None,
            )?;
            // Message-only: it hears nothing but what is sent to it.
            let band = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                BAND_CLASS,
                w!("GlassDock ITaskbarList"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                instance,
                None,
            )?;
            let tray = Self { window, band };
            tray.rise();
            tray.attach();
            SetTimer(window, 1, ON_TOP_MS, None);
            announce();
            Ok(tray)
        }
    }

    /// Takes the ITaskbarList calls. Explorer's tray gets the property back whenever it starts, so this is done
    /// again after each announcement of a taskbar.
    pub fn attach(&self) {
        unsafe {
            if GetPropW(self.window, taskbar::BAND_PROPERTY).0 != self.band.0
                && let Err(e) = SetPropW(self.window, taskbar::BAND_PROPERTY, HANDLE(self.band.0))
            {
                log::warn(format!("taking ITaskbarList calls failed: {e}"));
            }
            if let Some(explorer) = explorer()
                && !GetPropW(explorer, taskbar::BAND_PROPERTY).is_invalid()
                && let Err(e) = RemovePropW(explorer, taskbar::BAND_PROPERTY)
            {
                log::warn(format!("Explorer keeps ITaskbarList calls: {e}"));
            }
        }
    }

    fn rise(&self) {
        rise(self.window);
    }

    /// Where programs look for the taskbar.
    pub fn set_place(&self, pill: Rect, edge: u32) {
        PLACE.set((pill, edge));
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            if let Err(e) = RemovePropW(self.window, taskbar::BAND_PROPERTY) {
                log::debug(format!("the tray lost its property before: {e}"));
            }
            for window in [self.window, self.band] {
                if let Err(e) = DestroyWindow(window) {
                    log::warn(format!("closing the tray failed: {e}"));
                }
            }
            if let Ok(instance) = GetModuleHandleW(None) {
                for class in [NOTIFY_CLASS, taskbar::PRIMARY, BAND_CLASS] {
                    if let Err(e) = UnregisterClassW(class, instance) {
                        log::debug(format!("a window class stays: {e}"));
                    }
                }
            }
        }
        ICONS.with_borrow_mut(Vec::clear);
        taskbar::give_back_band();
        announce();
    }
}

/// Programs add their icons again when a new taskbar comes.
fn announce() {
    let told = unsafe {
        let message = Word::TaskbarCreated.id();
        SendNotifyMessageW(HWND_BROADCAST, message, WPARAM(0), LPARAM(0))
    };
    if let Err(e) = told {
        log::warn(format!("announcing the taskbar failed: {e}"));
    }
}

/// Programs wait for this word before they set their badges.
pub fn greet(windows: impl Iterator<Item = isize>) {
    unsafe {
        let message = RegisterWindowMessageW(w!("TaskbarButtonCreated"));
        for window in windows {
            if let Err(e) = SendNotifyMessageW(HWND(window as _), message, WPARAM(0), LPARAM(0)) {
                log::debug(format!("window {window:#x} was not greeted: {e}"));
            }
        }
    }
}

fn rise(window: HWND) {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    unsafe {
        // One that shows beside the dock stays over the windows.
        if let Some(explorer) = explorer()
            && !IsWindowVisible(explorer).as_bool()
            && let Err(e) = SetWindowPos(explorer, HWND_BOTTOM, 0, 0, 0, 0, flags)
        {
            log::debug(format!("Explorer's taskbar was not put below: {e}"));
        }
        if let Err(e) = SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, flags) {
            log::warn(format!("the tray was not put on top: {e}"));
        }
    }
}

unsafe extern "system" fn plain_proc(hwnd: HWND, id: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, id, w, l) }
}

unsafe extern "system" fn tray_proc(hwnd: HWND, id: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match id {
        WM_TIMER => {
            // Explorer comes on top when it makes its taskbar anew, and icons would go there.
            let top = unsafe { FindWindowW(taskbar::PRIMARY, w!("")) };
            if top != Ok(hwnd) {
                rise(hwnd);
            }
            return LRESULT(0);
        }
        WM_COPYDATA if l.0 != 0 => {
            // SAFETY: Windows passes this struct with the message and keeps it until the answer.
            let data = unsafe { &*(l.0 as *const COPYDATASTRUCT) };
            if let Some(answer) = unsafe { copied(data, w, l) } {
                return LRESULT(answer);
            }
        }
        WM_WINDOWPOSCHANGED => {
            // SAFETY: as above.
            let moved = unsafe { &*(l.0 as *const WINDOWPOS) };
            if moved.flags.contains(SWP_SHOWWINDOW) {
                unsafe {
                    let style = GetWindowLongPtrW(hwnd, GWL_STYLE) & !(WS_VISIBLE.0 as isize);
                    SetWindowLongPtrW(hwnd, GWL_STYLE, style);
                }
            }
        }
        _ => {}
    }
    if matches!(id, WM_COPYDATA | WM_ACTIVATEAPP | WM_COMMAND) || id >= WM_USER {
        return forward(hwnd, id, w, l);
    }
    unsafe { DefWindowProcW(hwnd, id, w, l) }
}

/// Explorer answers what this window does not.
fn forward(hwnd: HWND, id: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    /// Sent, it would wait for an answer that Explorer never gives.
    const POSTED: u32 = WM_USER + 372;
    unsafe {
        match explorer() {
            Some(explorer) if id == POSTED => {
                if let Err(e) = PostMessageW(explorer, id, w, l) {
                    log::debug(format!("message {id:#x} did not reach Explorer: {e}"));
                }
            }
            Some(explorer) => return SendMessageW(explorer, id, w, l),
            None => {}
        }
        DefWindowProcW(hwnd, id, w, l)
    }
}

/// None for what goes to Explorer as it is.
unsafe fn copied(data: &COPYDATASTRUCT, w: WPARAM, l: LPARAM) -> Option<isize> {
    if data.lpData.is_null() {
        return None;
    }
    match data.dwData {
        APPBAR_DATA if data.cbData as usize == size_of::<BarMessage>() => {
            let message: BarMessage = unsafe { read(data) };
            bar(message)
        }
        ICON_DATA => {
            let sent: TrayData = unsafe { read(data) };
            let copy = |icon: u32| IconCopy::of(icon as i32 as isize);
            let place = PLACE.get().0;
            let taken =
                ICONS.with_borrow_mut(|icons| take(icons, sent.message, &sent.icon, place, copy));
            // Explorer shows the balloons as notifications, and has all icons when the dock goes.
            if let Some(explorer) = explorer() {
                unsafe { SendMessageW(explorer, WM_COPYDATA, w, l) };
            }
            window::push(Event::Tray);
            // Explorer may know an icon that is new here; the error makes its program add it again.
            Some(taken as isize)
        }
        ICON_PLACE => {
            let asked: IconId = unsafe { read(data) };
            Some(ICONS.with_borrow(|icons| where_is(icons, &asked)))
        }
        _ => None,
    }
}

fn where_is(icons: &[TrayIcon], asked: &IconId) -> isize {
    let icon = icons.iter().find(|i| {
        (asked.guid != GUID::zeroed() && i.guid == asked.guid)
            || (i.window == asked.window && i.id == asked.id)
    });
    let place = match icon {
        Some(icon) => icon.place,
        None if PANEL_ICONS.contains(&asked.guid) => PLACE.get().0,
        None => return 0,
    };
    match asked.message {
        1 => point(place.left, place.top),
        2 => point(place.right, place.bottom),
        _ => 0,
    }
}

/// Two places packed the way messages carry them.
fn point(x: i32, y: i32) -> isize {
    ((y as u16 as u32) << 16 | x as u16 as u32) as i32 as isize
}

// ---- strips of the screen -------------------------------------------------------------------------------

/// Programs ask for strips through this window too. None for what Explorer answers.
fn bar(message: BarMessage) -> Option<isize> {
    match message.message as u32 {
        ABM_GETTASKBARPOS => {
            let (pill, edge) = PLACE.get();
            let place = |data: &mut BarData| {
                data.area = RECT {
                    left: pill.left,
                    top: pill.top,
                    right: pill.right,
                    bottom: pill.bottom,
                };
                data.edge = edge;
            };
            shared(message.shared, message.process, place).then_some(1)
        }
        ABM_QUERYPOS | ABM_SETPOS => ask_explorer(message),
        ABM_GETSTATE => {
            // The dock asks about Explorer's own bar; everybody else about the one they see.
            let named = explorer().map(|e| e.0 as usize as u32);
            (named != Some(message.bar.window)).then_some(0)
        }
        ABM_GETAUTOHIDEBAR | ABM_GETAUTOHIDEBAREX => Some(0),
        ABM_ACTIVATE | ABM_WINDOWPOSCHANGED => Some(1),
        _ => None,
    }
}

/// Changes the data that the asking program shares with this window.
fn shared(memory: i64, process: u32, change: impl FnOnce(&mut BarData)) -> bool {
    unsafe {
        let data = SHLockShared(HANDLE(memory as _), process).cast::<BarData>();
        if data.is_null() {
            log::warn("a program's question about the taskbar is unreadable");
            return false;
        }
        change(&mut *data);
        if let Err(e) = SHUnlockShared(data.cast()) {
            log::debug(format!("shared memory stays open: {e}"));
        }
    }
    true
}

/// The shared memory of these questions only opens for the window they were sent to, so Explorer gets its own.
fn ask_explorer(mut message: BarMessage) -> Option<isize> {
    let explorer = explorer()?;
    let process = taskbar::process_of(explorer);
    let (asker, memory) = (message.process, message.shared);
    let mut asked = None;
    shared(memory, asker, |data| asked = Some(*data));
    let mut data = asked?;
    unsafe {
        let copy = SHAllocShared(
            Some((&raw const data).cast()),
            size_of::<BarData>() as u32,
            process,
        );
        if copy.is_invalid() {
            return None;
        }
        (message.shared, message.process) = (copy.0 as i64, process);
        let sent = COPYDATASTRUCT {
            dwData: APPBAR_DATA,
            cbData: size_of::<BarMessage>() as u32,
            lpData: (&raw mut message).cast(),
        };
        let (from, sent) = (message.bar.window as usize, &raw const sent as isize);
        let answer = SendMessageW(explorer, WM_COPYDATA, WPARAM(from), LPARAM(sent));
        shared(copy.0 as i64, process, |answered| data = *answered);
        if let Err(e) = SHFreeShared(copy, process) {
            log::debug(format!("shared memory was not freed: {e}"));
        }
        shared(memory, asker, |to| *to = data);
        Some(answer.0)
    }
}

// ---- what programs say about their buttons --------------------------------------------------------------

unsafe extern "system" fn band_proc(hwnd: HWND, id: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if id >= WM_USER {
        match id {
            SET_OVERLAY => window::push(Event::Badge(w.0 as isize, IconCopy::of(l.0))),
            MARK_FULLSCREEN => {
                let code = if w.0 != 0 {
                    fullscreen::HSHELL_ENTERS
                } else {
                    fullscreen::HSHELL_LEAVES
                };
                window::push(Event::Shell(code, l.0));
            }
            id if id == SHELL_HOOK.get() => {
                window::push(Event::Shell(w.0 as u32, l.0));
                button_changed(id, w, l);
            }
            _ => {}
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, id, w, l) }
}

/// A program added or removed its button. Explorer must know too: Discord hides to the tray by taking its button
/// away, and when it came back Explorer left it out of Alt+Tab until Discord was started anew.
fn button_changed(id: u32, w: WPARAM, l: LPARAM) {
    let alive = |w: &HWND| unsafe { IsWindow(*w) }.as_bool();
    let band = EXPLORER_BAND.get().filter(alive);
    let band = band.or_else(|| taskbar::task_band(explorer()?));
    EXPLORER_BAND.set(band);
    let Some(band) = band else { return };
    match unsafe { PostMessageW(band, id, w, l) } {
        Ok(()) => log::debug(format!(
            "button message {} for {:#x} went to Explorer",
            w.0, l.0
        )),
        Err(e) => log::warn(format!("Explorer missed a button message: {e}")),
    }
}

// ---- the mouse over an icon -----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mouse {
    Enter,
    Leave,
    Move,
    Down(Button),
    Up(Button),
}

/// The messages for what the mouse does. `again`: the button was pressed here a moment ago.
fn messages(version: u32, mouse: Mouse, again: bool) -> Vec<u32> {
    let modern = version >= NOTIFYICON_VERSION_4;
    // Documented for version 4, but Explorer does it for 3 as well.
    let newer = version >= 3;
    let with = |first: u32, second: u32, on: bool| {
        if on { vec![first, second] } else { vec![first] }
    };
    match mouse {
        Mouse::Enter => with(WM_MOUSEHOVER, NIN_POPUPOPEN, modern),
        Mouse::Leave => with(WM_MOUSELEAVE, NIN_POPUPCLOSE, modern),
        Mouse::Move => vec![WM_MOUSEMOVE],
        Mouse::Down(button) => vec![match (button, again) {
            (Button::Left, false) => WM_LBUTTONDOWN,
            (Button::Left, true) => WM_LBUTTONDBLCLK,
            (Button::Right, false) => WM_RBUTTONDOWN,
            (Button::Right, true) => WM_RBUTTONDBLCLK,
            (Button::Middle, false) => WM_MBUTTONDOWN,
            (Button::Middle, true) => WM_MBUTTONDBLCLK,
        }],
        Mouse::Up(Button::Left) => with(WM_LBUTTONUP, NIN_SELECT, newer),
        Mouse::Up(Button::Right) => with(WM_RBUTTONUP, WM_CONTEXTMENU, newer),
        Mouse::Up(Button::Middle) => vec![WM_MBUTTONUP],
    }
}

const WM_MOUSEHOVER: u32 = 0x02A1;

thread_local! {
    /// The last press or release: icon, button and time.
    static PRESSED: Cell<Option<(u32, Button, i32)>> = const { Cell::new(None) };
}

/// The icons to show. A program that was killed leaves its icon behind, and a click on it would do nothing.
pub fn icons() -> Vec<TrayIcon> {
    let shown = |i: &&TrayIcon| !i.hidden && unsafe { IsWindow(i.owner()) }.as_bool();
    ICONS.with_borrow(|icons| icons.iter().filter(shown).cloned().collect())
}

/// Programs ask where their icon is to put their own windows next to it.
pub fn set_icon_place(number: u32, place: Rect) {
    ICONS.with_borrow_mut(|icons| {
        if let Some(icon) = icons.iter_mut().find(|i| i.number == number) {
            icon.place = place;
        }
    });
}

/// Passes on what the mouse does over an icon. True when the click opens Windows' quick settings instead.
pub fn tell(number: u32, mouse: Mouse) -> bool {
    let icon = ICONS.with_borrow(|icons| icons.iter().find(|i| i.number == number).cloned());
    let Some(icon) = icon else { return false };
    if PANEL_ICONS.contains(&icon.guid) && mouse == Mouse::Up(Button::Left) {
        return true;
    }
    let mut at = POINT::default();
    let now = unsafe {
        if GetCursorPos(&mut at).is_err() {
            return false;
        }
        GetMessageTime()
    };
    let mut again = false;
    if let Mouse::Down(button) | Mouse::Up(button) = mouse {
        let quick = |time: i32| now.wrapping_sub(time) as u32 <= unsafe { GetDoubleClickTime() };
        let before = PRESSED.replace(Some((number, button, now)));
        again = before.is_some_and(|(n, b, time)| n == number && b == button && quick(time));
    }
    if let Mouse::Down(_) = mouse {
        // The program may then take the keyboard, so that its menu closes on a click elsewhere.
        let process = taskbar::process_of(icon.owner());
        if let Err(e) = unsafe { AllowSetForegroundWindow(process) } {
            log::debug(format!("{} may not come forward: {e}", icon.title));
        }
    }
    for message in messages(icon.version, mouse, again) {
        let modern = icon.version >= NOTIFYICON_VERSION_4;
        let (w, l) = if modern {
            (point(at.x, at.y) as u32 as usize, message | icon.id << 16)
        } else {
            (icon.id as usize, message)
        };
        let (w, l) = (WPARAM(w), LPARAM(l as i32 as isize));
        if let Err(e) = unsafe { SendNotifyMessageW(icon.owner(), icon.callback, w, l) } {
            log::warn(format!("{} did not hear {mouse:?}: {e}", icon.title));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(window: u32, id: u32, flags: NOTIFY_ICON_DATA_FLAGS) -> NotifyData {
        let mut data: NotifyData = unsafe { std::mem::zeroed() };
        (data.window, data.id, data.flags) = (window, id, flags.0);
        data
    }

    fn send(icons: &mut Vec<TrayIcon>, message: NOTIFY_ICON_MESSAGE, data: &NotifyData) -> bool {
        take(icons, message.0, data, Rect::sized(1, 1), |_| None)
    }

    #[test]
    fn the_layouts_are_those_of_windows() {
        assert_eq!(size_of::<NotifyData>(), 956);
        assert_eq!(size_of::<BarData>(), 40);
        assert_eq!(size_of::<BarMessage>(), 64);
        assert_eq!(size_of::<IconId>(), 40);
    }

    #[test]
    fn icons_come_change_and_go() {
        let mut icons = Vec::new();
        let mut add = data(7, 1, NIF_TIP | NIF_MESSAGE);
        (add.tip[0], add.callback) = (b'A' as u16, 0x500);
        assert!(send(&mut icons, NIM_ADD, &add));
        assert_eq!((icons[0].title.as_str(), icons[0].callback), ("A", 0x500));
        let mut hide = data(7, 1, NIF_STATE);
        hide.state = 1;
        assert!(send(&mut icons, NIM_MODIFY, &hide));
        assert!(icons[0].hidden && icons[0].title == "A");
        let mut version = data(7, 1, NOTIFY_ICON_DATA_FLAGS(0));
        version.version = 4;
        assert!(send(&mut icons, NIM_SETVERSION, &version));
        assert_eq!(icons[0].version, 4);
        assert!(!send(&mut icons, NIM_DELETE, &data(7, 2, NIF_TIP)));
        assert!(send(&mut icons, NIM_DELETE, &data(7, 1, NIF_TIP)));
        assert!(icons.is_empty());
    }

    #[test]
    fn a_change_to_an_unknown_icon_keeps_it_but_reports_an_error() {
        // The program then adds it properly.
        let mut icons = Vec::new();
        assert!(!send(&mut icons, NIM_MODIFY, &data(7, 1, NIF_TIP)));
        assert_eq!(icons.len(), 1);
        assert!(!send(&mut icons, NIM_ADD, &data(0, 1, NIF_TIP)));
        assert_eq!(icons.len(), 1);
    }

    #[test]
    fn an_icon_with_a_guid_survives_a_new_window() {
        let mut icons = Vec::new();
        let mut add = data(7, 1, NIF_GUID);
        add.guid = GUID::from_u128(5);
        assert!(send(&mut icons, NIM_ADD, &add));
        let mut moved = data(9, 3, NIF_GUID);
        moved.guid = add.guid;
        assert!(send(&mut icons, NIM_MODIFY, &moved));
        assert_eq!((icons.len(), icons[0].window, icons[0].id), (1, 9, 3));
    }

    #[test]
    fn programs_hear_the_mouse_in_their_version() {
        let up = Mouse::Up(Button::Right);
        assert_eq!(messages(0, up, false), [WM_RBUTTONUP]);
        assert_eq!(messages(3, up, false), [WM_RBUTTONUP, WM_CONTEXTMENU]);
        let down = Mouse::Down(Button::Left);
        assert_eq!(messages(4, down, true), [WM_LBUTTONDBLCLK]);
        assert_eq!(messages(4, Mouse::Enter, false).len(), 2);
    }

    #[test]
    fn places_are_packed_with_their_signs() {
        assert_eq!(point(5, -1), 0xFFFF_0005u32 as i32 as isize);
    }
}
