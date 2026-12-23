//! The dock's windows. Their procedures answer what must be answered at once and queue everything else, so the dock
//! is never called while it is already at work.

use crate::drop::Held;
use crate::rename::Inks;
use crate::tray::IconCopy;
use crate::{log, taskbar};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{FillRect, HDC};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Posted by the icon thread.
pub const ICONS_READY: u32 = WM_APP;
/// Posted by the launching thread.
pub const LAUNCHED: u32 = WM_APP + 1;
/// Posted by the threads that look into folders: one for the dock's icons, one for the open flyout.
pub const PEEKED: u32 = WM_APP + 2;
pub const STACK_READ: u32 = WM_APP + 3;
/// Posted by the flyouts' icon thread.
pub const IMAGES_READY: u32 = WM_APP + 4;
/// Posted by the thread that waits for the watchdog.
pub const WATCHDOG_ENDED: u32 = WM_APP + 5;
/// Posted by the keyboard hook: a shortcut and its modifiers.
pub const HOTKEY_DIRECT: u32 = WM_APP + 6;
/// Posted by the threads that read for the widgets, and by the one that loads their icons.
pub const WIDGET_READ: u32 = WM_APP + 7;
pub const WIDGET_IMAGES: u32 = WM_APP + 8;
/// Posted when the volume changes, or another sound output becomes the default one.
pub const VOLUME_CHANGED: u32 = WM_APP + 9;
pub const SPEAKER_CHANGED: u32 = WM_APP + 10;
/// Posted by the thread that follows what plays.
pub const MEDIA_CHANGED: u32 = WM_APP + 11;
/// Posted by the threads that look for updates and install them.
pub const UPDATE_NEWS: u32 = WM_APP + 12;
/// Posted by the settings window.
pub const SETTINGS_ASKED: u32 = WM_APP + 13;
const CLASS: PCWSTR = w!("GlassDock.Rust");
/// Where a window keeps its margin.
const MARGIN: WINDOW_LONG_PTR_INDEX = WINDOW_LONG_PTR_INDEX(0);

/// What a window is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(isize)]
pub enum Role {
    /// Never shown; hears what Windows tells everybody and runs the timers.
    Host = 1,
    /// The dock's picture. Clicks go through it.
    View,
    /// Invisible, over the pill: takes the clicks.
    Input,
    /// Labels and other pictures that take no clicks.
    Picture,
    Flyout,
    /// Holds the box a name is typed in.
    Edit,
    /// The strip at the screen's edge that brings a hidden dock back.
    Sensor,
}

impl Role {
    fn of(hwnd: HWND) -> Option<Self> {
        let all = [
            Self::Host,
            Self::View,
            Self::Input,
            Self::Picture,
            Self::Flyout,
            Self::Edit,
            Self::Sensor,
        ];
        let stored = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
        all.into_iter().find(|role| *role as isize == stored)
    }
}

/// What programs call to everybody, by names they agree on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
    /// A taskbar has come; programs add their tray icons to it.
    TaskbarCreated,
    /// For the running dock, from another start of it.
    Quit,
    OpenSettings,
}

impl Word {
    const ALL: [Self; 3] = [Self::TaskbarCreated, Self::Quit, Self::OpenSettings];

    /// The message's number, which is the same for every program until the next logon.
    pub fn id(self) -> u32 {
        let name = match self {
            Self::TaskbarCreated => w!("TaskbarCreated"),
            Self::Quit => w!("GlassDock.Quit"),
            Self::OpenSettings => w!("GlassDock.OpenSettings"),
        };
        unsafe { RegisterWindowMessageW(name) }
    }

    pub fn call(self) {
        let told = unsafe { PostMessageW(HWND_BROADCAST, self.id(), WPARAM(0), LPARAM(0)) };
        if let Err(e) = told {
            log::warn(format!("nobody heard {self:?}: {e}"));
        }
    }
}

#[derive(Clone, Debug)]
pub enum Event {
    /// A message as it came.
    Message {
        role: Role,
        hwnd: HWND,
        id: u32,
        w: usize,
        l: isize,
    },
    /// A button on the dock went down or up, and where.
    Click(u32, POINT),
    Timer(usize),
    /// The shell's word about a window: an HSHELL code and the window.
    Shell(u32, isize),
    /// A WinEvent about a window.
    Window(u32, isize),
    /// A change to Windows' settings and the area it is in.
    Setting(String),
    /// The shell's word to the window that keeps a strip of the screen.
    AppBar(u32),
    /// Files of another program over the dock.
    Held(Held),
    /// Enter (true) or Esc in the name box.
    Named(bool),
    Word(Word),
    /// The tray icons changed.
    Tray,
    /// A program put a small picture on its window's button, or took it away.
    Badge(isize, Option<Rc<IconCopy>>),
    /// The session was locked or unlocked.
    Locked(bool),
    /// The computer is back from sleep.
    Resumed,
    /// Windows is about to end the session.
    Ending,
    /// The session is over and the taskbar is back.
    Ended,
}

thread_local! {
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static SHELL_HOOK: Cell<u32> = const { Cell::new(0) };
    static APPBAR: Cell<u32> = const { Cell::new(0) };
    static TRACKED: Cell<isize> = const { Cell::new(0) };
    /// The dock has the keyboard, so a click may activate it.
    static KEYBOARD: Cell<bool> = const { Cell::new(false) };
    /// The name box and its colours.
    static EDIT: Cell<Option<(HWND, Inks)>> = const { Cell::new(None) };
    /// What the pointer looks like over a flyout, when it is not the arrow.
    static POINTER: Cell<PCWSTR> = const { Cell::new(PCWSTR::null()) };
    static WORDS: [u32; 3] = Word::ALL.map(Word::id);
    /// The taskbar comes back when the session ends.
    static RESTORES: Cell<bool> = const { Cell::new(false) };
}

pub fn next_event() -> Option<Event> {
    EVENTS.with_borrow_mut(VecDeque::pop_front)
}

/// Messages that are sent, not posted, are answered inside GetMessage, which goes on waiting then.
fn wake() {
    // Fails only when the queue is full, and then nobody sleeps.
    let _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0)) };
}

pub fn push(event: Event) {
    EVENTS.with_borrow_mut(|events| {
        if events.is_empty() {
            wake();
        }
        // One look at the icons is enough for all changes.
        if matches!(event, Event::Tray) && events.iter().any(|e| matches!(e, Event::Tray)) {
            return;
        }
        // Only the latest place of the pointer matters.
        if let Event::Timer(id) = event
            && events
                .iter()
                .any(|e| matches!(e, Event::Timer(i) if *i == id))
        {
            return;
        }
        let outdated = match (&event, events.back()) {
            (
                Event::Message {
                    id: WM_MOUSEMOVE,
                    hwnd,
                    ..
                },
                Some(Event::Message {
                    id: WM_MOUSEMOVE,
                    hwnd: before,
                    ..
                }),
            ) => hwnd == before,
            (Event::Held(Held::Over(_)), Some(Event::Held(Held::Over(_)))) => true,
            _ => false,
        };
        if outdated {
            events.pop_back();
        }
        events.push_back(event);
    });
}

pub fn set_keyboard(on: bool) {
    KEYBOARD.set(on);
}

pub fn set_restores(on: bool) {
    RESTORES.set(on);
}

pub fn set_edit(edit: Option<(HWND, Inks)>) {
    EDIT.set(edit);
}

/// The pointer over a flyout or the dock from now on; null for the arrow.
pub fn set_pointer(cursor: PCWSTR) {
    POINTER.set(cursor);
}

/// Enter and Esc end the typing of a name instead of reaching the box. True when the message was one of them.
pub fn ends_name(message: &MSG) -> bool {
    let typed = EDIT.get().is_some_and(|(edit, _)| edit == message.hwnd);
    if !typed || message.message != WM_KEYDOWN {
        return false;
    }
    let done = message.wParam.0 == VK_RETURN.0 as usize;
    if done || message.wParam.0 == VK_ESCAPE.0 as usize {
        push(Event::Named(done));
        return true;
    }
    false
}

/// Something another thread calls to make the host look at its news.
pub fn caller(host: HWND, message: u32) -> impl Fn() + Clone + Send + 'static {
    let host = host.0 as isize;
    move || {
        let window = HWND(host as _);
        if let Err(e) = unsafe { PostMessageW(window, message, WPARAM(0), LPARAM(0)) } {
            log::warn(format!(
                "telling the dock about message {message:#x} failed: {e}"
            ));
        }
    }
}

pub fn register() -> Result<()> {
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: GetModuleHandleW(None)?.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            // For `set_margin`.
            cbWndExtra: size_of::<isize>() as i32,
            ..Default::default()
        };
        match RegisterClassW(&class) {
            0 => Err(Error::from_win32()),
            _ => Ok(()),
        }
    }
}

/// The window starts hidden. One with an owner always stays above it.
pub fn create(role: Role, name: &str, style: WINDOW_EX_STYLE, owner: Option<HWND>) -> Result<HWND> {
    unsafe {
        let hwnd = CreateWindowExW(
            style,
            CLASS,
            &HSTRING::from(name),
            WS_POPUP,
            0,
            0,
            0,
            0,
            owner.unwrap_or_default(),
            None,
            GetModuleHandleW(None)?,
            None,
        )?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, role as isize);
        if style.contains(WS_EX_TOPMOST) {
            // A look at the desktop leaves the taskbar there too.
            turn_on(hwnd, DWMWA_EXCLUDED_FROM_PEEK);
        }
        Ok(hwnd)
    }
}

/// So many pixels at the window's ends show no more than a shadow: clicks there go to the dock below.
pub fn set_margin(hwnd: HWND, margin: i32) {
    unsafe { SetWindowLongPtrW(hwnd, MARGIN, margin as isize) };
}

fn in_margin(hwnd: HWND, at: isize) -> bool {
    let margin = unsafe { GetWindowLongPtrW(hwnd, MARGIN) } as i32;
    let mut whole = RECT::default();
    if margin == 0 || unsafe { GetWindowRect(hwnd, &mut whole) }.is_err() {
        return false;
    }
    let (x, y) = (at as i16 as i32, (at >> 16) as i16 as i32);
    let inside = |from: i32, to: i32, at: i32| (from + margin..to - margin).contains(&at);
    !(inside(whole.left, whole.right, x) && inside(whole.top, whole.bottom, y))
}

/// Drawn by the compositor only, above everything and never in front.
pub const PICTURE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(
    WS_EX_NOREDIRECTIONBITMAP.0 | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0,
);

/// Lets the compositor use the picture behind this window.
pub fn use_backdrop(hwnd: HWND) {
    turn_on(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH);
}

fn turn_on(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE) {
    let on = BOOL::from(true);
    let set = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            (&raw const on).cast(),
            size_of::<BOOL>() as u32,
        )
    };
    if let Err(e) = set {
        log::warn(format!("setting {attribute:?} of a window failed: {e}"));
    }
}

/// Clicks go to what lies below, also in other programs.
pub const CLICK_THROUGH: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0);

/// The host hears about windows opening, closing, flashing and coming to the front.
pub fn watch_windows(host: HWND) -> Result<()> {
    unsafe {
        SHELL_HOOK.set(RegisterWindowMessageW(w!("SHELLHOOK")));
        RegisterShellHookWindow(host).ok()?;
    }
    // The shell's messages leave out windows that go to another virtual desktop or whose app is suspended.
    watch_events(EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED);
    watch_events(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND);
    Ok(())
}

/// The host hears when the session is locked and unlocked.
pub fn watch_session(host: HWND) {
    if let Err(e) = unsafe { WTSRegisterSessionNotification(host, NOTIFY_FOR_THIS_SESSION) } {
        log::warn(format!("the lock screen will go unnoticed: {e}"));
    }
}

/// The message the shell uses for the strip that the dock keeps.
pub fn appbar_message() -> u32 {
    if APPBAR.get() == 0 {
        APPBAR.set(unsafe { RegisterWindowMessageW(w!("GlassDock.AppBarCallback")) });
    }
    APPBAR.get()
}

pub fn watch_events(first: u32, last: u32) -> Option<HWINEVENTHOOK> {
    watch_process(first, last, 0)
}

/// Only what one process does; 0 for all.
pub fn watch_process(first: u32, last: u32, process: u32) -> Option<HWINEVENTHOOK> {
    let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
    let hook = unsafe { SetWinEventHook(first, last, None, Some(window_event), process, 0, flags) };
    if hook.is_invalid() {
        log::warn(format!(
            "watching window events {first:#x}-{last:#x} failed"
        ));
        return None;
    }
    Some(hook)
}

pub fn unwatch(hook: HWINEVENTHOOK) {
    if !unsafe { UnhookWinEvent(hook) }.as_bool() {
        log::warn("a window event hook would not go");
    }
}

unsafe extern "system" fn window_event(
    _: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW.0 || child != 0 || hwnd.is_invalid() {
        return;
    }
    let event = Event::Window(event, hwnd.0 as isize);
    EVENTS.with_borrow_mut(|events| {
        // A window that moves says so many times a second, and nobody needs each word of it.
        let same =
            |e: &Event| matches!((e, &event), (Event::Window(a, _), Event::Window(b, _)) if a == b);
        if event_is_move(&event) && events.iter().any(same) {
            return;
        }
        if events.is_empty() {
            wake();
        }
        events.push_back(event);
    });
}

fn event_is_move(event: &Event) -> bool {
    matches!(event, Event::Window(EVENT_OBJECT_LOCATIONCHANGE, _))
}

pub fn set_timer(host: HWND, id: usize, ms: u32) {
    if unsafe { SetTimer(host, id, ms, None) } == 0 {
        log::warn(format!("timer {id} failed: {}", Error::from_win32()));
    }
}

/// Stopping one that does not run is fine.
pub fn stop_timer(host: HWND, id: usize) {
    let _ = unsafe { KillTimer(host, id) };
}

/// Asks for WM_MOUSELEAVE.
fn track(hwnd: HWND) {
    if TRACKED.replace(hwnd.0 as isize) == hwnd.0 as isize {
        return;
    }
    let mut track = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        ..Default::default()
    };
    if let Err(e) = unsafe { TrackMouseEvent(&mut track) } {
        log::warn(format!("watching for the pointer to leave failed: {e}"));
    }
}

/// Where the pointer was when the message in hand came about.
fn message_place() -> POINT {
    let at = unsafe { GetMessagePos() };
    POINT {
        x: at as i16 as i32,
        y: (at >> 16) as i16 as i32,
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, id: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(hwnd, id, w, l) };
    let Some(role) = Role::of(hwnd) else {
        return default();
    };
    if id != 0 && id == SHELL_HOOK.get() {
        push(Event::Shell(w.0 as u32, l.0));
        return LRESULT(0);
    }
    if id != 0 && id == APPBAR.get() {
        push(Event::AppBar(w.0 as u32));
        return LRESULT(0);
    }
    if role == Role::Host
        && let Some(at) = WORDS.with(|all| all.iter().position(|word| *word == id))
    {
        push(Event::Word(Word::ALL[at]));
        return LRESULT(0);
    }
    let message = Event::Message {
        role,
        hwnd,
        id,
        w: w.0,
        l: l.0,
    };
    match id {
        WM_TIMER => push(Event::Timer(w.0)),
        // A click on the dock must not take the focus: "click the app in front to minimize it" relies on it.
        WM_MOUSEACTIVATE if !matches!(role, Role::Flyout | Role::Edit) && !KEYBOARD.get() => {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        WM_NCHITTEST if role == Role::Flyout && in_margin(hwnd, l.0) => {
            return LRESULT(HTTRANSPARENT as isize);
        }
        WM_MOUSEMOVE => {
            track(hwnd);
            push(message);
        }
        WM_MOUSELEAVE => {
            TRACKED.set(0);
            push(message);
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP if role == Role::Input => {
            // A busy dock comes to the message late: by then the pointer is elsewhere, and letting go there would
            // go unheard.
            if id == WM_LBUTTONDOWN {
                unsafe { SetCapture(hwnd) };
            }
            push(Event::Click(id, message_place()));
            if id == WM_LBUTTONUP
                && let Err(e) = unsafe { ReleaseCapture() }
            {
                log::warn(format!("letting go of the pointer failed: {e}"));
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN
        | WM_MBUTTONUP | WM_MOUSEWHEEL | WM_CAPTURECHANGED | WM_KEYDOWN | WM_CHAR | WM_HOTKEY
        | WM_DISPLAYCHANGE | WM_DPICHANGED => push(message),
        // Every window hears it; one answer is enough.
        WM_SETTINGCHANGE if role == Role::Host => {
            let area = PCWSTR(l.0 as _);
            let name = unsafe { (!area.is_null()).then(|| area.to_string()) };
            push(Event::Setting(
                name.and_then(|n| n.ok()).unwrap_or_default(),
            ));
        }
        WM_WTSSESSION_CHANGE => match w.0 as u32 {
            WTS_SESSION_LOCK => push(Event::Locked(true)),
            WTS_SESSION_UNLOCK => push(Event::Locked(false)),
            _ => {}
        },
        WM_POWERBROADCAST if role == Role::Host => {
            if w.0 as u32 == PBT_APMRESUMEAUTOMATIC {
                push(Event::Resumed);
            }
            return LRESULT(1);
        }
        WM_QUERYENDSESSION => {
            if role == Role::Host {
                push(Event::Ending);
            }
            return LRESULT(1);
        }
        WM_ENDSESSION if role == Role::Host && w.0 != 0 => {
            // Windows may end the program as soon as this returns.
            if RESTORES.get() {
                taskbar::restore_now("the session ends");
                // Should the program still live for a moment, nothing hides the taskbar again.
                push(Event::Ended);
            }
            log::flush();
        }
        // F10 and the menu key; Alt+F4 and the like stay with Windows.
        WM_SYSKEYDOWN if w.0 == VK_F10.0 as usize => push(message),
        WM_SETCURSOR
            if matches!(role, Role::Flyout | Role::Input) && l.0 as u16 == HTCLIENT as u16 =>
        {
            let cursor = POINTER.get();
            if cursor.is_null() {
                return default();
            }
            return unsafe {
                match LoadCursorW(None, cursor) {
                    Ok(cursor) => SetCursor(cursor),
                    Err(_) => return default(),
                };
                LRESULT(1)
            };
        }
        WM_CTLCOLOREDIT if let Some((_, inks)) = EDIT.get() => return inks.apply(HDC(w.0 as _)),
        // Below the box, only its underline shows.
        WM_ERASEBKGND
            if let Some((_, inks)) = EDIT.get()
                && role == Role::Edit =>
        {
            let mut whole = RECT::default();
            unsafe {
                if GetClientRect(hwnd, &mut whole).is_ok() {
                    FillRect(HDC(w.0 as _), &whole, inks.line_brush);
                }
            }
            return LRESULT(1);
        }
        WM_ACTIVATE => {
            push(message);
            return default();
        }
        WM_DESTROY => {
            if role == Role::Host {
                unsafe { PostQuitMessage(0) }
            }
            return default();
        }
        ICONS_READY..0xC000 => push(message),
        _ => return default(),
    }
    LRESULT(0)
}
