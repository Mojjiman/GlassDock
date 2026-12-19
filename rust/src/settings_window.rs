//! The settings window: what the mouse and the keyboard do in it, and the window around what `board` draws. It has
//! a thread of its own, so the dock goes on while the window is moved; the two send each other messages.

use crate::board::{Board, CAPTION, Focus, LEAST, Part, Place, Press, SIZE, THUMB};
use crate::crash::guard;
use crate::images::Images;
use crate::json::Value;
use crate::lens::Rect;
use crate::look::{self, hex};
use crate::pages::{
    self, ACCENT_PATH, ACCENTS, Control, Does, PAGES, STYLE_PATH, STYLES, UpdateCard,
};
use crate::paint::Image;
use crate::settings::Settings;
use crate::{log, preview, report, shell, window};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const TITLE: PCWSTR = w!("GlassDock 설정");
const CLASS: PCWSTR = w!("GlassDock.Settings");
/// Posted when there is news from the dock, and when pictures have been loaded.
const NEWS: u32 = WM_APP;
/// The icon's number in the program; see build.rs.
const ICON: PCWSTR = PCWSTR(1 as _);
const WHEEL_STEP: f32 = 60.0;
/// An arrow key moves a colour's strip this far.
const STRIP_STEP: f32 = 0.02;
const COLOUR_DIGITS: usize = 6;

/// What the window wants from the dock.
#[derive(Clone, Debug)]
pub enum Ask {
    Set(&'static str, Value),
    /// A widget's kind, and whether it should be on the dock.
    Widget(&'static str, bool),
    Update,
    Open(String),
    Locate(String),
    Quit,
    Closed,
}

/// What the dock tells the window.
pub enum News {
    Settings(Box<Settings>),
    Update(UpdateCard),
    /// The problem report is done, or not.
    Reported(Option<PathBuf>),
    /// The desktop's picture has been read.
    Wallpapers(Vec<Image>),
}

/// The dock's end of it.
pub struct SettingsWindow {
    hwnd: isize,
    news: Sender<News>,
}

impl SettingsWindow {
    /// `call` tells the dock that it was asked something. None when the window could not be made.
    pub fn open(
        settings: Settings,
        update: UpdateCard,
        asks: Sender<Ask>,
        call: impl Fn() + Clone + Send + 'static,
    ) -> Option<Self> {
        let (news, heard) = channel();
        let (ready, made) = channel();
        let tell = news.clone();
        std::thread::spawn(move || {
            let board = Board::new(settings, update);
            let ask = Box::new(move |ask| {
                // The dock ends at the same moment.
                if asks.send(ask).is_ok() {
                    call();
                }
            });
            let shown = guard(|| show(board?, ask.clone(), tell, heard, ready));
            if let Err(e) = shown {
                log::error(format!("the settings window failed: {e}"));
            }
            ask(Ask::Closed);
        });
        let hwnd = made.recv().ok()?;
        Some(Self { hwnd, news })
    }

    pub fn hwnd(&self) -> isize {
        self.hwnd
    }

    pub fn tell(&self, news: News) {
        // Closed a moment ago; the dock hears of it next.
        if self.news.send(news).is_ok() {
            window::caller(HWND(self.hwnd as _), NEWS)();
        }
    }
}

// ---- using it -------------------------------------------------------------------------------------------

/// What is left to do once nothing holds the window's state: these run messages of their own.
enum Then {
    /// Windows' own answer.
    Default,
    Done,
    Place(RECT),
    /// The report could not be made.
    NoReport,
}

struct State {
    board: Board,
    hwnd: HWND,
    scale: f32,
    ask: Box<dyn Fn(Ask)>,
    tell: Sender<News>,
    news: Receiver<News>,
    tracked: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

impl State {
    fn redraw(&self) {
        let _ = unsafe { InvalidateRect(self.hwnd, None, false) };
    }

    fn set(&self, path: &'static str, value: impl Into<Value>) {
        (self.ask)(Ask::Set(path, value.into()));
    }

    fn on(&mut self, id: u32, w: usize, l: isize) -> Then {
        let low = |v: isize| v as u16 as i16 as f32 / self.scale;
        let at = (low(l), low(l >> 16));
        match id {
            NEWS => return self.hear(),
            WM_PAINT => self.paint(),
            WM_SIZE => self.redraw(),
            WM_DPICHANGED => {
                self.scale = w as u16 as f32 / 96.0;
                return Then::Place(unsafe { *(l as *const RECT) });
            }
            WM_SETTINGCHANGE => {
                if w as u32 == SPI_SETDESKWALLPAPER.0 {
                    self.read_wallpapers();
                }
                self.recolour();
                return Then::Default;
            }
            WM_SETFOCUS => self.redraw(),
            WM_KILLFOCUS => {
                self.board.typed = None;
                self.redraw();
            }
            WM_MOUSEMOVE => self.moved(at),
            WM_MOUSELEAVE => {
                self.tracked = false;
                self.board.pointer = None;
                self.redraw();
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => self.pressed(at),
            WM_LBUTTONUP => self.let_go(at),
            WM_CAPTURECHANGED => {
                self.board.press = None;
                self.redraw();
            }
            WM_MOUSEWHEEL => {
                let notches = (w >> 16) as u16 as i16 as f32 / WHEEL_DELTA as f32;
                self.scroll_to(self.board.scroll - notches * WHEEL_STEP);
            }
            WM_KEYDOWN => return self.key(VIRTUAL_KEY(w as u16)),
            WM_CHAR => self.type_in(char::from_u32(w as u32)),
            _ => return Then::Default,
        }
        Then::Done
    }

    fn hear(&mut self) -> Then {
        let mut then = Then::Done;
        while let Ok(news) = self.news.try_recv() {
            match news {
                News::Settings(settings) => {
                    self.board.settings = *settings;
                    self.recolour();
                }
                News::Update(update) => self.board.facts.update = update,
                News::Wallpapers(all) => self.board.set_wallpapers(all),
                News::Reported(file) => {
                    self.board.facts.reporting = false;
                    match file {
                        Some(file) => (self.ask)(Ask::Locate(file.to_string_lossy().into())),
                        None => then = Then::NoReport,
                    }
                }
            }
        }
        self.board.take_images();
        self.redraw();
        then
    }

    fn recolour(&mut self) {
        let dark = self.board.dark();
        self.board.recolour();
        if dark != self.board.dark() {
            dress(self.hwnd, self.board.dark());
        }
        self.board
            .set_glass(look::transparency() && has_acrylic(self.hwnd));
        self.redraw();
    }

    /// On a thread of its own, as reading a large picture takes a moment.
    fn read_wallpapers(&self) {
        let monitor = unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) };
        let info = match monitor_info(monitor) {
            Ok(info) => info,
            Err(e) => return log::warn(format!("no wallpaper for the settings: {e}")),
        };
        let monitor = Rect::from(info.rcMonitor);
        let (tell, call) = (self.tell.clone(), window::caller(self.hwnd, NEWS));
        std::thread::spawn(move || {
            let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if started.is_err() {
                return log::warn(format!("no wallpaper for the settings: {started:?}"));
            }
            if tell
                .send(News::Wallpapers(preview::wallpapers(monitor)))
                .is_ok()
            {
                call();
            }
        });
    }

    fn paint(&mut self) {
        let mut paint = PAINTSTRUCT::default();
        let mut client = RECT::default();
        unsafe {
            let dc = BeginPaint(self.hwnd, &mut paint);
            let sized = GetClientRect(self.hwnd, &mut client);
            let (width, height) = (client.right, client.bottom);
            if sized.is_ok() && width > 0 && height > 0 {
                match self.board.render(width, height, self.scale) {
                    Ok(pixels) => blit(dc, width, height, &pixels),
                    Err(e) => log::error(format!("drawing the settings failed: {e}")),
                }
            }
            let _ = EndPaint(self.hwnd, &paint);
        }
    }

    // ---- the mouse ----------------------------------------------------------------------------------

    fn moved(&mut self, at: (f32, f32)) {
        if !self.tracked {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                ..Default::default()
            };
            self.tracked = unsafe { TrackMouseEvent(&mut track) }.is_ok();
        }
        let before = self.board.pointer.replace(at);
        let part = |at| self.board.part_at(at).map(|(part, _)| part);
        let changed = before.and_then(part) != part(at);
        match &self.board.press {
            Some(Press {
                part: Part::Scroll,
                grip,
                ..
            }) => self.drag_page(at.1 - grip),
            Some(Press {
                part: Part::Knob(place, _),
                value: Some(_),
                ..
            }) => self.drag_knob(*place, at.0),
            _ if changed => self.redraw(),
            _ => {}
        }
    }

    fn pressed(&mut self, at: (f32, f32)) {
        self.board.focus_shown = false;
        self.board.typed = None;
        self.redraw();
        let Some((part, area)) = self.board.part_at(at) else {
            return;
        };
        unsafe { SetCapture(self.hwnd) };
        let mut press = Press {
            part,
            value: None,
            colour: None,
            grip: 0.0,
        };
        match part {
            Part::Nav(page) => self.turn_to(page),
            Part::Scroll => {
                let thumb = self.board.thumb(self.board.content()).unwrap_or(area);
                // Beside the thumb it jumps there, held by its middle.
                press.grip = if (thumb.y..thumb.bottom()).contains(&at.1) {
                    at.1 - thumb.y
                } else {
                    thumb.h / 2.0
                };
                let top = at.1 - press.grip;
                self.board.press = Some(press);
                return self.drag_page(top);
            }
            Part::Knob(place, _) => {
                self.board.focus = Focus::Knob(place);
                match self.board.usable(place) {
                    Some(Control::Number { value, .. }) => press.value = Some(value),
                    Some(Control::Strip(strip, colour)) => {
                        press.value = Some(strip.share(colour).into());
                        press.colour = Some(colour);
                    }
                    _ => {}
                }
                let slides = press.value.is_some();
                self.board.press = Some(press);
                if slides {
                    self.drag_knob(place, at.0);
                }
                return;
            }
        }
        self.board.press = Some(press);
    }

    fn let_go(&mut self, at: (f32, f32)) {
        let Some(press) = self.board.press.take() else {
            return;
        };
        if let Err(e) = unsafe { ReleaseCapture() } {
            log::debug(format!("letting go of the pointer: {e}"));
        }
        self.redraw();
        let part = self.board.part_at(at).map(|(part, _)| part);
        if let Part::Knob(place, piece) = press.part
            && part == Some(press.part)
            && press.value.is_none()
        {
            self.use_knob(place, piece);
        }
    }

    fn drag_page(&mut self, top: f32) {
        if let Some(thumb) = self.board.thumb(self.board.content()) {
            let view = self.board.view();
            let way = (view.h - thumb.h).max(1.0);
            self.scroll_to((top - view.y) / way * self.board.most_scroll());
        }
    }

    fn drag_knob(&mut self, place: Place, x: f32) {
        let Some(area) = self.board.area_of(Part::Knob(place, 0)) else {
            return;
        };
        let share = ((x - area.x - THUMB / 2.0) / (area.w - THUMB)).clamp(0.0, 1.0);
        match self.board.usable(place) {
            Some(Control::Number { range, .. }) => {
                let value = range.0 + f64::from(share) * (range.1 - range.0);
                self.set_number(place, value);
            }
            Some(Control::Strip(..)) => self.set_strip(place, share),
            _ => {}
        }
    }

    fn set_strip(&mut self, place: Place, share: f32) {
        let Some(Control::Strip(strip, now)) = self.board.usable(place) else {
            return;
        };
        let share = share.clamp(0.0, 1.0);
        let mut from = now;
        if let Some(press) = &mut self.board.press {
            press.value = Some(share.into());
            from = press.colour.unwrap_or(now);
        }
        let colour = strip.at(from, share);
        if colour != now {
            self.set_accent(Some(hex(colour)));
        }
        self.redraw();
    }

    fn set_accent(&self, colour: Option<String>) {
        if colour != self.board.settings.accent {
            self.set(ACCENT_PATH, colour);
        }
    }

    /// To the nearest step.
    fn set_number(&mut self, place: Place, value: f64) {
        let Some(Control::Number {
            path,
            value: now,
            range,
            step,
            ..
        }) = self.board.usable(place)
        else {
            return;
        };
        let steps = (value.clamp(range.0, range.1) / step).round();
        // Tenths are divided: 14 * 0.1 is not quite 1.4.
        let value = if step < 1.0 {
            steps / (1.0 / step).round()
        } else {
            steps * step
        };
        let held = self.board.press.as_mut().and_then(|p| p.value.as_mut());
        let before = match held {
            Some(held) => std::mem::replace(held, value),
            None => now,
        };
        if before != value {
            self.set(path, value);
            self.redraw();
        }
    }

    fn scroll_to(&mut self, wanted: f32) {
        let wanted = wanted.clamp(0.0, self.board.most_scroll());
        if wanted != self.board.scroll {
            self.board.scroll = wanted;
            self.redraw();
        }
    }

    fn turn_to(&mut self, page: usize) {
        self.board.focus = Focus::Nav;
        self.board.typed = None;
        if self.board.page != page {
            self.board.page = page;
            self.board.scroll = 0.0;
        }
        self.redraw();
    }

    // ---- what controls do ---------------------------------------------------------------------------

    fn use_knob(&mut self, place: Place, piece: usize) {
        match self.board.usable(place) {
            Some(Control::Choice(path, now, all)) => {
                if let Some((value, _)) = all.get(piece).filter(|(value, _)| *value != now) {
                    self.set(path, *value);
                }
            }
            Some(Control::Styles(now)) => {
                if let Some((style, _)) = STYLES.get(piece).filter(|(style, _)| *style != now) {
                    self.set(STYLE_PATH, *style);
                }
            }
            Some(Control::Accents(_)) => {
                self.board.facts.own_accent = piece > ACCENTS.len();
                match piece.checked_sub(1) {
                    None => self.set_accent(None),
                    // The last one only shows what a colour is made with.
                    Some(i) => {
                        if let Some(colour) = ACCENTS.get(i) {
                            self.set_accent(Some((*colour).into()));
                        }
                    }
                }
                self.redraw();
            }
            Some(Control::Switch(path, on)) => self.set(path, !on),
            Some(Control::Widget(widget, on)) => (self.ask)(Ask::Widget(widget.kind(), !on)),
            Some(Control::Button(_, does)) => self.act(does),
            Some(Control::Number { .. } | Control::Strip(..) | Control::Hex(_)) | None => {}
        }
    }

    fn act(&mut self, does: Does) {
        match does {
            Does::Update => (self.ask)(Ask::Update),
            Does::Folder(path) => (self.ask)(Ask::Open(path.to_string_lossy().into())),
            Does::Quit => (self.ask)(Ask::Quit),
            Does::Report => {
                self.board.facts.reporting = true;
                let tell = self.tell.clone();
                let call = window::caller(self.hwnd, NEWS);
                std::thread::spawn(move || {
                    if tell.send(News::Reported(report::create())).is_ok() {
                        call();
                    }
                });
                self.redraw();
            }
        }
    }

    // ---- the keyboard -------------------------------------------------------------------------------

    fn key(&mut self, key: VIRTUAL_KEY) -> Then {
        let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0.into()) } < 0;
        self.board.focus_shown = true;
        let page = self.board.view().h;
        match (key, self.board.focus) {
            (VK_TAB, _) => self.next_focus(!down(VK_SHIFT)),
            (VK_PRIOR, _) => self.scroll_to(self.board.scroll - page),
            (VK_NEXT, _) => self.scroll_to(self.board.scroll + page),
            (VK_HOME, Focus::Knob(_)) => self.scroll_to(0.0),
            (VK_END, Focus::Knob(_)) => self.scroll_to(self.board.most_scroll()),
            (VK_HOME, Focus::Nav) => self.turn_to(0),
            (VK_END, Focus::Nav) => self.turn_to(PAGES.len() - 1),
            (VK_UP, Focus::Nav) => self.turn_to(self.board.page.saturating_sub(1)),
            (VK_DOWN, Focus::Nav) => self.turn_to((self.board.page + 1).min(PAGES.len() - 1)),
            (VK_SPACE | VK_RETURN, Focus::Knob(place)) => match self.board.usable(place) {
                Some(Control::Choice(..) | Control::Styles(_) | Control::Accents(_)) => {}
                Some(Control::Hex(_)) => self.board.typed = None,
                _ => self.use_knob(place, 0),
            },
            (VK_LEFT | VK_UP, Focus::Knob(place)) => self.nudge(place, key == VK_UP, -1),
            (VK_RIGHT | VK_DOWN, Focus::Knob(place)) => self.nudge(place, key == VK_DOWN, 1),
            (VK_V, Focus::Knob(place)) if down(VK_CONTROL) => self.paste(place),
            _ => return Then::Default,
        }
        self.redraw();
        Then::Done
    }

    /// The arrows go through what there is to choose from, and move a slider: up is more there, and right is too.
    fn nudge(&mut self, place: Place, upright: bool, way: isize) {
        let next = |at: usize, count: usize| at.saturating_add_signed(way).min(count - 1);
        let more = if upright { -way } else { way };
        match self.board.usable(place) {
            Some(Control::Number { value, step, .. }) => {
                self.set_number(place, value + step * more as f64);
            }
            Some(Control::Strip(strip, colour)) => {
                self.set_strip(place, strip.share(colour) + STRIP_STEP * more as f32);
            }
            Some(Control::Choice(_, now, all)) => {
                let at = all.iter().position(|(v, _)| *v == now).unwrap_or(0);
                self.use_knob(place, next(at, all.len()));
            }
            Some(Control::Styles(now)) => {
                let at = STYLES.iter().position(|(v, _)| *v == now).unwrap_or(0);
                self.use_knob(place, next(at, STYLES.len()));
            }
            Some(Control::Accents(at)) => self.use_knob(place, next(at, ACCENTS.len() + 2)),
            _ => {}
        }
    }

    /// A character for the box with the colour.
    fn type_in(&mut self, typed: Option<char>) {
        const BACK: char = '\u{8}';
        let (Focus::Knob(place), Some(typed)) = (self.board.focus, typed) else {
            return;
        };
        let Some(Control::Hex(now)) = self.board.usable(place) else {
            return;
        };
        let before = self.board.typed.take();
        let mut digits = match (before, typed) {
            (Some(digits), _) => digits,
            (None, BACK) => hex(now).split_off(1),
            (None, _) => String::new(),
        };
        if typed == BACK {
            digits.pop();
        } else if typed.is_ascii_hexdigit() && digits.len() < COLOUR_DIGITS {
            digits.push(typed.to_ascii_uppercase());
        }
        self.take_digits(digits);
    }

    fn paste(&mut self, place: Place) {
        if !matches!(self.board.usable(place), Some(Control::Hex(_))) {
            return;
        }
        let text = shell::pasted_text(self.hwnd).unwrap_or_default();
        if let Some(colour) = pages::colour(&text) {
            self.take_digits(colour.to_ascii_uppercase().split_off(1));
        }
    }

    /// Saved as soon as it is a colour.
    fn take_digits(&mut self, digits: String) {
        if let Some(colour) = pages::colour(&digits) {
            self.board.facts.own_accent = true;
            self.set_accent(Some(colour));
        }
        self.board.typed = Some(digits);
        self.redraw();
    }

    /// The next thing that can be used, round and round: the list of pages, then the page's controls.
    fn next_focus(&mut self, forward: bool) {
        self.board.typed = None;
        let places = self.board.places().into_iter().map(Focus::Knob);
        let all: Vec<_> = std::iter::once(Focus::Nav).chain(places).collect();
        let count = all.len();
        let at = all.iter().position(|f| *f == self.board.focus).unwrap_or(0);
        let to = all[(at + if forward { 1 } else { count - 1 }) % count];
        self.board.focus = to;
        if let Focus::Knob(place) = to {
            self.bring_up(place);
        }
    }

    /// Scrolls until the control can be seen, with some of what is around it.
    fn bring_up(&mut self, place: Place) {
        const ROOM: f32 = 40.0;
        let Some(area) = self.board.area_of(Part::Knob(place, 0)) else {
            return;
        };
        let view = self.board.view();
        let (above, below) = (area.y - ROOM - view.y, area.bottom() + ROOM - view.bottom());
        if above < 0.0 {
            self.scroll_to(self.board.scroll + above);
        } else if below > 0.0 {
            self.scroll_to(self.board.scroll + below);
        }
    }
}

fn blit(dc: HDC, width: i32, height: i32, pixels: &[u32]) {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let (w, h) = (width as u32, height as u32);
    let from = pixels.as_ptr().cast();
    unsafe { SetDIBitsToDevice(dc, 0, 0, w, h, 0, 0, 0, h, from, &info, DIB_RGB_COLORS) };
}

/// Whether Windows puts its acrylic behind the window, which it does from 11 22H2 on.
fn has_acrylic(hwnd: HWND) -> bool {
    let mut kind = DWM_SYSTEMBACKDROP_TYPE::default();
    let size = size_of_val(&kind) as u32;
    let to = (&raw mut kind).cast();
    let read = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, to, size) };
    read.is_ok() && kind == DWMSBT_TRANSIENTWINDOW
}

/// Glass all over, with Windows' buttons in the theme's colour.
fn dress(hwnd: HWND, dark: bool) {
    let set = |what: DWMWINDOWATTRIBUTE, value: i32| {
        let value = (&raw const value).cast();
        if let Err(e) = unsafe { DwmSetWindowAttribute(hwnd, what, value, 4) } {
            log::debug(format!("the settings window goes without {what:?}: {e}"));
        }
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark.into());
    set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW.0);
    let all = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    if let Err(e) = unsafe { DwmExtendFrameIntoClientArea(hwnd, &all) } {
        log::warn(format!("the settings window has no glass: {e}"));
    }
}

// ---- the window -----------------------------------------------------------------------------------------

unsafe extern "system" fn procedure(hwnd: HWND, id: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(hwnd, id, w, l) };
    // Windows' own buttons lie in the glass at the top.
    let mut answer = LRESULT(0);
    if unsafe { DwmDefWindowProc(hwnd, id, w, l, &mut answer) }.as_bool() {
        return answer;
    }
    match id {
        // Everything is painted over anyway.
        WM_ERASEBKGND => return LRESULT(1),
        // The page reaches up to the window's top; the other sides keep the frame that it is resized with.
        WM_NCCALCSIZE if w.0 != 0 => {
            let size = unsafe { &mut *(l.0 as *mut NCCALCSIZE_PARAMS) };
            let top = size.rgrc[0].top;
            let answer = default();
            size.rgrc[0].top = top;
            if unsafe { IsZoomed(hwnd) }.as_bool() {
                // That much lies outside the screen.
                size.rgrc[0].top += frame(hwnd);
            }
            return answer;
        }
        WM_NCHITTEST => {
            let answer = default();
            return if answer.0 as u32 == HTCLIENT {
                LRESULT(in_frame(hwnd, l.0) as isize)
            } else {
                answer
            };
        }
        // The glass stays glass while another window is in front.
        WM_NCACTIVATE => return unsafe { DefWindowProcW(hwnd, id, WPARAM(1), l) },
        WM_GETMINMAXINFO => {
            let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
            let info = unsafe { &mut *(l.0 as *mut MINMAXINFO) };
            info.ptMinTrackSize.x = (LEAST.0 * scale) as i32;
            info.ptMinTrackSize.y = (LEAST.1 * scale) as i32;
            return LRESULT(0);
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }
    // Messages that come in while one is answered are sent by what the answer does, and need nothing more.
    let then = STATE.with(|state| match state.try_borrow_mut() {
        Ok(mut state) => state.as_mut().map(|s| s.on(id, w.0, l.0)),
        Err(_) => None,
    });
    match then {
        None | Some(Then::Default) => return default(),
        Some(then) => finish(hwnd, then),
    }
    LRESULT(0)
}

/// How thick the frame is with which a window is resized.
fn frame(hwnd: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

/// What the window's top is for, where Windows would have had its title bar.
fn in_frame(hwnd: HWND, at: isize) -> u32 {
    let mut window = RECT::default();
    if let Err(e) = unsafe { GetWindowRect(hwnd, &mut window) } {
        log::debug(format!("the settings window has no place: {e}"));
        return HTCLIENT;
    }
    let below = i32::from((at >> 16) as i16) - window.top;
    let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
    if below < frame(hwnd) && !unsafe { IsZoomed(hwnd) }.as_bool() {
        HTTOP
    } else if below < (CAPTION * scale) as i32 {
        HTCAPTION
    } else {
        HTCLIENT
    }
}

/// Does what shows windows or sends messages, with nothing borrowed.
fn finish(hwnd: HWND, then: Then) {
    match then {
        Then::Default | Then::Done => {}
        Then::Place(r) => {
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            if let Err(e) = unsafe { SetWindowPos(hwnd, None, r.left, r.top, w, h, flags) } {
                log::warn(format!("the settings keep their size on this screen: {e}"));
            }
        }
        Then::NoReport => {
            let text =
                w!("문제 보고 파일을 만들지 못했어요. 로그 폴더를 열어 파일을 직접 보내 주세요.");
            unsafe { MessageBoxW(hwnd, text, w!("GlassDock"), MB_ICONWARNING) };
        }
    }
}

fn monitor_info(monitor: HMONITOR) -> Result<MONITORINFO> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info) }.ok()?;
    Ok(info)
}

fn create(dark: bool) -> Result<(HWND, f32)> {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(instance, ICON).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        // It is there already when the window opens for the second time.
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(Error::from_win32());
        }
        // In the middle of the screen the user is at.
        let mut at = POINT::default();
        GetCursorPos(&mut at)?;
        let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTOPRIMARY);
        let info = monitor_info(monitor)?;
        let (mut dpi, mut other) = (0, 0);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut other)?;
        let scale = dpi as f32 / 96.0;
        let room = info.rcWork;
        let (wide, high) = (room.right - room.left, room.bottom - room.top);
        let w = ((SIZE.0 * scale) as i32).min(wide);
        let h = ((SIZE.1 * scale) as i32).min(high);
        let (x, y) = (room.left + (wide - w) / 2, room.top + (high - h) / 2);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            TITLE,
            WS_OVERLAPPEDWINDOW,
            x,
            y,
            w,
            h,
            None,
            None,
            instance,
            None,
        )?;
        dress(hwnd, dark);
        // Only now does the page reach into the title bar.
        let flags = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        SetWindowPos(hwnd, None, 0, 0, 0, 0, flags)?;
        Ok((hwnd, scale))
    }
}

/// Runs the window until it is closed.
fn show(
    board: Board,
    ask: Box<dyn Fn(Ask)>,
    tell: Sender<News>,
    news: Receiver<News>,
    ready: Sender<isize>,
) -> Result<()> {
    let (hwnd, scale) = create(board.dark())?;
    let mut state = State {
        board,
        hwnd,
        scale,
        ask,
        tell,
        news,
        tracked: false,
    };
    let images = Images::new(window::caller(hwnd, NEWS));
    state.board.set_images(images);
    state.recolour();
    state.read_wallpapers();
    STATE.set(Some(state));
    // The dock waits for this, and then brings the window to the front.
    if ready.send(hwnd.0 as isize).is_err() {
        log::debug("nobody waits for the settings window");
    }
    let mut message = MSG::default();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    STATE.set(None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::Block;
    use crate::paint::Area;
    use crate::settings::parse;

    /// The window exists but is never shown.
    fn hidden(json: &str, page: usize) -> (State, Receiver<Ask>) {
        let mut board = Board::new(parse(json), UpdateCard::default()).unwrap();
        board.turn_to(page, 0.0, true);
        let (hwnd, _) = create(true).unwrap();
        board.render(980, 770, 1.0).unwrap();
        let (ask, asks) = channel();
        let (tell, news) = channel();
        let state = State {
            board,
            hwnd,
            scale: 1.0,
            ask: Box::new(move |a| ask.send(a).unwrap()),
            tell,
            news,
            tracked: true,
        };
        (state, asks)
    }

    fn place(state: &State, title: &str, knob: usize) -> Place {
        let blocks = state.board.blocks();
        let card = |b: &Block| matches!(b, Block::Card(c) if c.title == title);
        let row = blocks.iter().position(card).unwrap();
        Place { row, knob }
    }

    fn middle(state: &State, part: Part) -> (f32, f32) {
        let a = state.board.area_of(part).unwrap();
        (a.x + a.w / 2.0, a.y + a.h / 2.0)
    }

    fn click(state: &mut State, (x, y): (f32, f32)) {
        let at = (y as isize) << 16 | x as isize;
        state.on(WM_LBUTTONDOWN, 0, at);
        state.on(WM_LBUTTONUP, 0, at);
    }

    fn asked(asks: &Receiver<Ask>) -> Vec<String> {
        let text = |ask| match ask {
            Ask::Set(path, value) => format!("{path}={}", value.pretty().trim()),
            other => format!("{other:?}"),
        };
        asks.try_iter().map(text).collect()
    }

    const GROWS: &str = r#"{ "appearance": { "magnification": { "enabled": true } } }"#;

    #[test]
    fn clicks_and_keys_ask_the_dock_for_changes() {
        let (mut state, asks) = hidden(GROWS, 0);
        let moves = Part::Knob(place(&state, "움직임 효과", 0), 0);
        let at = middle(&state, moves);
        click(&mut state, at);
        assert_eq!(asked(&asks), ["appearance.animations=false"]);
        // Pressed, but let go somewhere else.
        state.on(WM_LBUTTONDOWN, 0, (at.1 as isize) << 16 | at.0 as isize);
        state.on(WM_LBUTTONUP, 0, 0);
        assert!(asked(&asks).is_empty());

        let slider = Part::Knob(place(&state, "아이콘 확대", 0), 0);
        let slider: Area = state.board.area_of(slider).unwrap();
        click(&mut state, (slider.right() - 1.0, slider.y + 5.0));
        assert_eq!(asked(&asks), ["appearance.magnification.maxScale=2"]);
        state.key(VK_LEFT);
        assert_eq!(asked(&asks), ["appearance.magnification.maxScale=1.4"]);

        let slider = Part::Knob(place(&state, "도크 투명도", 0), 0);
        let slider: Area = state.board.area_of(slider).unwrap();
        click(&mut state, (slider.right() - 1.0, slider.y + 5.0));
        assert_eq!(asked(&asks), ["appearance.glass.transparency=100"]);
        state.key(VK_LEFT);
        assert_eq!(asked(&asks), ["appearance.glass.transparency=49"]);

        let styles = place(&state, "유리 스타일", 0);
        let midnight = middle(&state, Part::Knob(styles, 3));
        click(&mut state, midnight);
        assert_eq!(asked(&asks), ["appearance.style=\"midnight\""]);
        state.key(VK_RIGHT);
        assert_eq!(asked(&asks), ["appearance.style=\"frosted\""]);
        // The one that is chosen already changes nothing.
        let liquid = middle(&state, Part::Knob(styles, 0));
        click(&mut state, liquid);
        assert!(asked(&asks).is_empty());

        // Round and round, through both controls of a row.
        state.turn_to(0);
        for _ in 0..9 {
            state.key(VK_TAB);
        }
        assert_eq!(state.board.focus, Focus::Nav);
    }

    #[test]
    fn an_accent_colour_is_picked_made_or_typed() {
        let (mut state, asks) = hidden("{}", 0);
        let dots = place(&state, "포인트 색", 0);
        let dot = |state: &State, i| middle(state, Part::Knob(dots, i));
        let at = dot(&state, 1);
        click(&mut state, at);
        let first = format!("{ACCENT_PATH}=\"{}\"", ACCENTS[0]);
        assert_eq!(asked(&asks), [first.as_str()]);

        // The last dot opens what a colour is made with, and changes nothing yet.
        let at = dot(&state, ACCENTS.len() + 1);
        click(&mut state, at);
        assert!(asked(&asks).is_empty());
        state.board.render(980, 770, 1.0).unwrap();
        let hue = Part::Knob(place(&state, "직접 고르기", 0), 0);
        let at = middle(&state, hue);
        click(&mut state, at);
        let made = asked(&asks);
        assert!(
            made.len() == 1 && made[0].starts_with(ACCENT_PATH),
            "{made:?}"
        );

        state.board.focus = Focus::Knob(place(&state, "직접 고르기", 2));
        for c in "#3b8x2f".chars() {
            state.on(WM_CHAR, c as usize, 0);
        }
        assert!(asked(&asks).is_empty());
        state.on(WM_CHAR, '6' as usize, 0);
        assert_eq!(state.board.typed.as_deref(), Some("3B82F6"));
        assert_eq!(asked(&asks), [format!("{ACCENT_PATH}=\"#3B82F6\"")]);
        state.on(WM_CHAR, 8, 0);
        assert_eq!(state.board.typed.as_deref(), Some("3B82F"));
    }

    #[test]
    fn the_keyboard_brings_far_rows_into_view() {
        let (mut state, asks) = hidden("{}", 1);
        let last = place(&state, "날짜도 보기", 0);
        while state.board.focus != Focus::Knob(last) {
            state.key(VK_TAB);
        }
        state.board.render(980, 770, 1.0).unwrap();
        let area = state.board.area_of(Part::Knob(last, 0)).unwrap();
        let view = state.board.view();
        assert!(area.y > view.y && area.bottom() < view.bottom());
        state.key(VK_SPACE);
        assert_eq!(asked(&asks), ["clock.showDate=false"]);
    }

    #[test]
    fn the_page_reaches_into_the_title_bar() {
        let (state, _asks) = hidden("{}", 0);
        let (mut window, mut corner) = (RECT::default(), POINT::default());
        unsafe {
            GetWindowRect(state.hwnd, &mut window).unwrap();
            assert!(ClientToScreen(state.hwnd, &mut corner).as_bool());
        }
        assert_eq!(corner.y, window.top);
        let at = |x: i32, y: i32| {
            ((window.top + y) as isize) << 16 | (window.left + x) as isize & 0xFFFF
        };
        assert_eq!(in_frame(state.hwnd, at(300, 1)), HTTOP);
        assert_eq!(in_frame(state.hwnd, at(300, 30)), HTCAPTION);
        assert_eq!(in_frame(state.hwnd, at(300, 400)), HTCLIENT);
    }
}
