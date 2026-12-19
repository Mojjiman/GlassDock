//! The settings window: a list of pages on the left, cards on the right, drawn like the flyouts. It has a thread of
//! its own, so the dock goes on while the window is moved or one of its menus is open; the two send each other
//! messages. Port of `SettingsWindow`.

use crate::crash::guard;
use crate::json::Value;
use crate::lens::Rect;
use crate::look::{self, WHITE, fade, rgb};
use crate::menu::{self, Anchor, Entry};
use crate::metrics::Edge;
use crate::pages::{self, Block, Card, Control, Does, PAGES, UpdateCard, WRONG_COLOUR};
use crate::paint::{Area, Page, Painter, Wrap, bold, icons, plain};
use crate::rename::{Inks, delete, font};
use crate::settings::Settings;
use crate::{log, report, window};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use windows::UI::Color;
use windows::UI::ViewManagement::UIColorType;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{SetWindowTheme, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const TITLE: PCWSTR = w!("GlassDock 설정");
const CLASS: PCWSTR = w!("GlassDock.Settings");
/// Posted when there is news from the dock.
const NEWS: u32 = WM_APP;
/// The icon's number in the program; see build.rs.
const ICON: PCWSTR = PCWSTR(1 as _);

// Lengths are DIP.
pub const SIZE: (f32, f32) = (820.0, 600.0);
const LEAST: (f32, f32) = (640.0, 420.0);
const NAV_WIDTH: f32 = 200.0;
const NAV_PADDING: (f32, f32) = (8.0, 12.0);
const NAV_ITEM: f32 = 40.0;
const NAV_GLYPH: f32 = 16.0;
const NAV_INDENT: f32 = 14.0;
const NAV_TEXT: f32 = 28.0;
const NAV_MARK: (f32, f32) = (3.0, 16.0);

const PAGE_PADDING: f32 = 24.0;
const PAGE_TOP: f32 = 16.0;
const TITLE_SIZE: f32 = 26.0;
const TITLE_GAP: f32 = 16.0;
const CARD_PADDING: (f32, f32) = (16.0, 12.0);
const CARD_GAP: f32 = 4.0;
const CARD_RADIUS: f32 = 6.0;
const CARD_TEXT_GAP: f32 = 2.0;
/// Between a card's text and its control.
const CONTROL_GAP: f32 = 16.0;
const SECTION: (f32, f32, f32) = (4.0, 16.0, 8.0);
const NOTE: (f32, f32) = (4.0, 12.0);
const TEXT: f32 = 14.0;
const SMALL: f32 = 12.0;
const SMALL_ALPHA: u8 = 0xB3;
const NOTE_ALPHA: u8 = 0xA6;
/// A card whose setting has no effect right now.
const OFF_OPACITY: f32 = 0.45;

const FIELD_HEIGHT: f32 = 32.0;
const FIELD_WIDTH: f32 = 180.0;
const FIELD_PADDING: f32 = 11.0;
const FIELD_RADIUS: f32 = 4.0;
const CHEVRON: &str = "\u{E70D}";
const CHEVRON_SIZE: f32 = 10.0;
const CHEVRON_ROOM: f32 = 30.0;
const CHECK: &str = "\u{E73E}";
const CHECK_SIDE: f32 = 20.0;
const BUTTON_WIDTH: f32 = 90.0;
const TRACK: (f32, f32) = (180.0, 4.0);
const THUMB: f32 = 20.0;
const THUMB_INNER: f32 = 12.0;
const VALUE_GAP: f32 = 8.0;
const FOCUS_GAP: f32 = 3.0;

const SCROLL_LANE: f32 = 14.0;
const SCROLL_THUMB: (f32, f32) = (4.0, 6.0);
const SCROLL_LEAST: f32 = 28.0;
const WHEEL_STEP: f32 = 60.0;

const ACCENT_PATH: &str = "appearance.accentColor";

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

// ---- what it looks like ---------------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Colours {
    dark: bool,
    back: Color,
    card: Color,
    card_line: Color,
    field: Color,
    field_hot: Color,
    field_line: Color,
    ink: Color,
    accent: Color,
    on_accent: Color,
    wrong: Color,
}

impl Colours {
    /// Windows' own choice for apps, which may differ from the taskbar's.
    fn now() -> Self {
        Self::of(look::personalize("AppsUseLightTheme") == Some(0))
    }

    fn of(dark: bool) -> Self {
        if dark {
            Self {
                dark,
                back: rgb(0x20, 0x20, 0x20),
                card: rgb(0x2B, 0x2B, 0x2B),
                card_line: rgb(0x1D, 0x1D, 0x1D),
                field: rgb(0x37, 0x37, 0x37),
                field_hot: rgb(0x3D, 0x3D, 0x3D),
                field_line: rgb(0x48, 0x48, 0x48),
                ink: WHITE,
                accent: look::windows_colour(UIColorType::AccentLight2),
                on_accent: rgb(0, 0, 0),
                wrong: rgb(0xFF, 0x99, 0xA4),
            }
        } else {
            Self {
                dark,
                back: rgb(0xF3, 0xF3, 0xF3),
                card: rgb(0xFB, 0xFB, 0xFB),
                card_line: rgb(0xE5, 0xE5, 0xE5),
                field: rgb(0xFE, 0xFE, 0xFE),
                field_hot: rgb(0xF6, 0xF6, 0xF6),
                field_line: rgb(0xD0, 0xD0, 0xD0),
                ink: look::INK,
                accent: look::windows_colour(UIColorType::AccentDark1),
                on_accent: WHITE,
                wrong: rgb(0xC4, 0x2B, 0x1C),
            }
        }
    }
}

/// A part that can be used. Cards go by their place on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Nav(usize),
    Card(usize),
    Scroll,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Focus {
    Nav,
    Card(usize),
}

struct Spot {
    part: Part,
    area: Area,
}

struct Press {
    part: Part,
    /// The slider's value while it is dragged: the dock's answers come later.
    value: Option<f64>,
    /// How far into the scroll bar's thumb it was pressed.
    grip: f32,
}

/// Everything the window shows, and what is pressed, pointed at and has the keyboard.
pub struct Board {
    painter: Painter,
    colours: Colours,
    settings: Settings,
    update: UpdateCard,
    reporting: bool,
    page: usize,
    scroll: f32,
    size: (f32, f32),
    pointer: Option<(f32, f32)>,
    press: Option<Press>,
    focus: Focus,
    /// The last thing used was the keyboard, so it is worth showing where it is.
    focus_shown: bool,
    /// The typed colour is none.
    wrong_colour: bool,
    spots: Vec<Spot>,
    /// How long the whole page is.
    content: f32,
    /// Where the box for the colour belongs.
    colour_at: Option<Area>,
}

impl Board {
    pub fn new(settings: Settings, update: UpdateCard) -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        Ok(Self {
            painter: Painter::new()?,
            colours: Colours::now(),
            settings,
            update,
            reporting: false,
            page: 0,
            scroll: 0.0,
            size: SIZE,
            pointer: None,
            press: None,
            focus: Focus::Nav,
            focus_shown: false,
            wrong_colour: false,
            spots: Vec::new(),
            content: 0.0,
            colour_at: None,
        })
    }

    /// For checks.
    pub fn turn_to(&mut self, page: usize, scroll: f32, dark: bool) {
        self.page = page;
        self.scroll = scroll;
        self.colours = Colours::of(dark);
    }

    fn blocks(&self) -> Vec<Block> {
        pages::page(self.page, &self.settings, &self.update, self.reporting)
    }

    fn card(&self, place: usize) -> Option<Card> {
        match self.blocks().into_iter().nth(place)? {
            Block::Card(card) => Some(card),
            _ => None,
        }
    }

    /// How long the page is that was drawn last.
    pub fn content(&self) -> f32 {
        self.content
    }

    fn most_scroll(&self) -> f32 {
        (self.content - self.size.1).max(0.0)
    }

    /// The window's pixels.
    pub fn render(&mut self, width: i32, height: i32, scale: f32) -> Result<Vec<u32>> {
        self.size = (width as f32 / scale, height as f32 / scale);
        // Once more if the page turned out shorter than it is scrolled.
        loop {
            let drawing = Drawing::default();
            let painter = self.painter.clone();
            let pixels = painter.paint(width, height, scale, |page| self.paint(page, &drawing))?;
            self.spots = drawing.spots.into_inner();
            self.content = drawing.content.get();
            self.colour_at = drawing.colour_at.get();
            let wanted = self.scroll.clamp(0.0, self.most_scroll());
            if wanted == self.scroll {
                return Ok(pixels);
            }
            self.scroll = wanted;
        }
    }

    fn hot(&self, area: Area) -> bool {
        self.pointer.is_some_and(|(x, y)| area.contains(x, y))
    }

    fn ink(&self, alpha: u8) -> Color {
        fade(self.colours.ink, alpha)
    }

    fn paint(&self, page: &Page, drawing: &Drawing) -> Result<()> {
        let (width, height) = self.size;
        let whole = Area::new(0.0, 0.0, width + 1.0, height + 1.0);
        page.fill(whole, 0.0, self.colours.back)?;
        self.paint_nav(page, drawing)?;

        let x = NAV_WIDTH + PAGE_PADDING;
        let w = width - x - PAGE_PADDING;
        let mut y = PAGE_TOP - self.scroll;
        let title = page.painter.line(PAGES[self.page].0, bold(TITLE_SIZE))?;
        page.text(&title, x, y, self.colours.ink)?;
        y += title.height + TITLE_GAP;
        for (place, block) in self.blocks().iter().enumerate() {
            y += match block {
                Block::Section(name) => {
                    let (left, above, below) = SECTION;
                    let text = page.painter.line(name, bold(15.0))?;
                    page.text(&text, x + left, y + above, self.colours.ink)?;
                    above + text.height + below
                }
                Block::Note(note) => {
                    let (side, above) = NOTE;
                    let most = w - 2.0 * side;
                    let text = page.painter.text(note, plain(SMALL), most, Wrap::Lines)?;
                    page.text(&text, x + side, y + above, self.ink(NOTE_ALPHA))?;
                    above + text.height
                }
                Block::Card(card) => {
                    let (at, high) = (Area::new(x, y, w, 0.0), Cell::new(0.0));
                    let draw = || {
                        high.set(self.paint_card(page, drawing, place, card, at)?);
                        Ok(())
                    };
                    if card.on {
                        draw()?;
                    } else {
                        page.faded(Area { h: height, ..at }, OFF_OPACITY, draw)?;
                    }
                    high.get() + CARD_GAP
                }
            };
        }
        drawing.content.set(y + self.scroll + PAGE_PADDING);
        self.paint_scroll(page, drawing)
    }

    fn paint_nav(&self, page: &Page, drawing: &Drawing) -> Result<()> {
        let (side, top) = NAV_PADDING;
        for (i, (name, glyph)) in PAGES.iter().enumerate() {
            let y = top + i as f32 * NAV_ITEM;
            let area = Area::new(side, y, NAV_WIDTH - 2.0 * side, NAV_ITEM).inset(1.0);
            drawing.spot(Part::Nav(i), area);
            let chosen = i == self.page;
            let plate = match (chosen, self.hot(area)) {
                (true, _) => 0x17,
                (false, true) => 0x0F,
                (false, false) => 0,
            };
            if plate > 0 {
                page.fill(area, FIELD_RADIUS, self.ink(plate))?;
            }
            if chosen {
                let (w, h) = NAV_MARK;
                let mark = Area::new(area.x, area.y + (area.h - h) / 2.0, w, h);
                page.fill(mark, w / 2.0, self.colours.accent)?;
            }
            let x = area.x + NAV_INDENT;
            let glyph = page.painter.line(glyph, icons(NAV_GLYPH))?;
            let middle = |height: f32| area.y + (area.h - height) / 2.0;
            page.text(&glyph, x, middle(glyph.height), self.colours.ink)?;
            let name = page.painter.line(name, plain(TEXT))?;
            page.text(&name, x + NAV_TEXT, middle(name.height), self.colours.ink)?;
            if chosen && self.focus == Focus::Nav {
                self.paint_focus(page, area.inset(FOCUS_GAP))?;
            }
        }
        Ok(())
    }

    /// Around what has the keyboard.
    fn paint_focus(&self, page: &Page, area: Area) -> Result<()> {
        if !self.focus_shown {
            return Ok(());
        }
        let ring = area.inset(-FOCUS_GAP);
        page.outline(ring, FIELD_RADIUS + FOCUS_GAP, 2.0, self.colours.ink)
    }

    fn paint_scroll(&self, page: &Page, drawing: &Drawing) -> Result<()> {
        let Some(thumb) = self.thumb(drawing.content.get()) else {
            return Ok(());
        };
        let lane = Area::new(thumb.x, 0.0, SCROLL_LANE, self.size.1);
        drawing.spot(Part::Scroll, lane);
        let pressed = self.press.as_ref().is_some_and(|p| p.part == Part::Scroll);
        let hot = pressed || self.hot(lane);
        let wide = if hot { SCROLL_THUMB.1 } else { SCROLL_THUMB.0 };
        let alpha = if hot { 0x90 } else { 0x50 };
        page.fill(thumb.middle(wide, thumb.h), wide / 2.0, self.ink(alpha))
    }

    /// The scroll bar's thumb; none when everything fits.
    fn thumb(&self, content: f32) -> Option<Area> {
        let (width, height) = self.size;
        if content <= height {
            return None;
        }
        let long = (height * height / content).max(SCROLL_LEAST);
        let y = self.scroll / (content - height) * (height - long);
        Some(Area::new(width - SCROLL_LANE, y, SCROLL_LANE, long))
    }

    /// How tall the card is. `at` has its corner and width.
    fn paint_card(
        &self,
        page: &Page,
        drawing: &Drawing,
        place: usize,
        card: &Card,
        at: Area,
    ) -> Result<f32> {
        let (side, above) = CARD_PADDING;
        let (w, h) = self.control_size(page.painter, &card.control)?;
        let room = at.w - 2.0 * side - CONTROL_GAP - w;
        let title = page
            .painter
            .text(card.title, plain(TEXT), room, Wrap::Lines)?;
        let wrong = card.control == Control::Colour && self.wrong_colour;
        let (text, ink) = if wrong {
            (WRONG_COLOUR, self.colours.wrong)
        } else {
            (card.text.as_str(), self.ink(SMALL_ALPHA))
        };
        let text = match text {
            "" => None,
            text => Some(page.painter.text(text, plain(SMALL), room, Wrap::Lines)?),
        };
        let words = title.height + text.as_ref().map_or(0.0, |t| CARD_TEXT_GAP + t.height);
        let inner = words.max(h);
        let area = Area {
            h: inner + 2.0 * above,
            ..at
        };
        // What cannot be seen needs no drawing.
        if area.bottom() < 0.0 || area.y > self.size.1 {
            return Ok(area.h);
        }
        page.fill(area, CARD_RADIUS, self.colours.card)?;
        page.outline(area, CARD_RADIUS, 1.0, self.colours.card_line)?;
        let x = area.x + side;
        let mut y = area.y + above + (inner - words) / 2.0;
        page.text(&title, x, y, self.colours.ink)?;
        y += title.height + CARD_TEXT_GAP;
        if let Some(text) = &text {
            page.text(text, x, y, ink)?;
        }
        let top = area.y + (area.h - h) / 2.0;
        let control = Area::new(area.right() - side - w, top, w, h);
        self.paint_control(page, drawing, place, card, control)?;
        Ok(area.h)
    }

    fn control_size(&self, painter: &Painter, control: &Control) -> Result<(f32, f32)> {
        Ok(match control {
            Control::Choice(_, _, all) => {
                let mut widest = FIELD_WIDTH;
                for (_, name) in *all {
                    let text = painter.line(name, plain(TEXT))?.width;
                    widest = widest.max(text + FIELD_PADDING + CHEVRON_ROOM);
                }
                (widest.ceil(), FIELD_HEIGHT)
            }
            Control::Switch(..) | Control::Widget(..) => (CHECK_SIDE, CHECK_SIDE),
            Control::Number { step, .. } => {
                let value = if *step < 1.0 { 48.0 } else { 32.0 };
                (value + VALUE_GAP + TRACK.0, FIELD_HEIGHT)
            }
            Control::Colour => (FIELD_WIDTH, FIELD_HEIGHT),
            Control::Button(name, _) => {
                let text = painter.line(name, plain(TEXT))?.width;
                let wide = (text + 2.0 * FIELD_PADDING).max(BUTTON_WIDTH);
                (wide.ceil(), FIELD_HEIGHT)
            }
        })
    }

    /// A button that waits for its work to end.
    fn waits(&self, control: &Control) -> bool {
        match control {
            Control::Button(_, Does::Update) => self.update.busy,
            Control::Button(_, Does::Report) => self.reporting,
            _ => false,
        }
    }

    fn paint_control(
        &self,
        page: &Page,
        drawing: &Drawing,
        place: usize,
        card: &Card,
        area: Area,
    ) -> Result<()> {
        let c = &self.colours;
        let waits = self.waits(&card.control);
        // A slider is the track with room for the thumb, not its number.
        let touched = match card.control {
            Control::Number { .. } => Area {
                x: area.right() - TRACK.0,
                w: TRACK.0,
                ..area
            },
            _ => area,
        };
        let usable = card.on && !waits;
        if usable {
            drawing.spot(Part::Card(place), touched);
        }
        let hot = usable && self.hot(touched);
        let field = |line: Color| {
            let fill = if hot { c.field_hot } else { c.field };
            page.fill(area, FIELD_RADIUS, fill)?;
            page.outline(area, FIELD_RADIUS, 1.0, line)
        };
        let middle = |height: f32| area.y + (area.h - height) / 2.0;
        match &card.control {
            Control::Choice(_, now, all) => {
                field(c.field_line)?;
                let name = all.iter().find(|(value, _)| value == now).or(all.first());
                let name = name.map_or("", |(_, name)| name);
                let text = page.painter.line(name, plain(TEXT))?;
                page.text(&text, area.x + FIELD_PADDING, middle(text.height), c.ink)?;
                let end = Area::new(area.right() - CHEVRON_ROOM, area.y, CHEVRON_ROOM, area.h);
                page.centred(CHEVRON, icons(CHEVRON_SIZE), end, self.ink(SMALL_ALPHA))?;
            }
            Control::Switch(_, on) | Control::Widget(_, on) => {
                if *on {
                    let fill = if hot { fade(c.accent, 0xE6) } else { c.accent };
                    page.fill(area, FIELD_RADIUS, fill)?;
                    page.centred(CHECK, icons(SMALL), area, c.on_accent)?;
                } else {
                    field(self.ink(0x8B))?;
                }
            }
            Control::Number {
                value, range, step, ..
            } => {
                let held = self.press.as_ref().filter(|p| p.part == Part::Card(place));
                let value = held.and_then(|p| p.value).unwrap_or(*value);
                let text = page
                    .painter
                    .line(&Control::written(value, *step), plain(TEXT))?;
                let end = touched.x - VALUE_GAP;
                page.text(&text, end - text.width, middle(text.height), c.ink)?;
                let track = touched.middle(TRACK.0, TRACK.1);
                page.fill(track, TRACK.1 / 2.0, self.ink(0x72))?;
                let share = (value - range.0) / (range.1 - range.0);
                let way = share.clamp(0.0, 1.0) as f32 * (track.w - THUMB);
                let part = Area {
                    w: way + THUMB / 2.0,
                    ..track
                };
                page.fill(part, TRACK.1 / 2.0, c.accent)?;
                let thumb = Area::new(track.x + way, middle(THUMB), THUMB, THUMB);
                page.fill(thumb, THUMB / 2.0, c.field)?;
                page.outline(thumb, THUMB / 2.0, 1.0, c.field_line)?;
                let inner = THUMB_INNER + if hot || held.is_some() { 2.0 } else { 0.0 };
                page.fill(thumb.middle(inner, inner), inner / 2.0, c.accent)?;
            }
            Control::Colour => {
                // The text is in a real edit control on top.
                let line = if self.wrong_colour {
                    c.wrong
                } else {
                    c.field_line
                };
                page.fill(area, FIELD_RADIUS, c.field)?;
                page.outline(area, FIELD_RADIUS, 1.0, line)?;
                if self.focus == Focus::Card(place) && !self.wrong_colour {
                    let under = Area::new(area.x + 1.0, area.bottom() - 2.0, area.w - 2.0, 2.0);
                    page.fill(under, 1.0, c.accent)?;
                }
                drawing.colour_at.set(Some(area));
                return Ok(());
            }
            Control::Button(name, _) => {
                field(c.field_line)?;
                let ink = self.ink(if waits { 0x5C } else { 0xFF });
                page.centred(name, plain(TEXT), area, ink)?;
            }
        }
        if self.focus == Focus::Card(place) {
            self.paint_focus(page, touched)?;
        }
        Ok(())
    }
}

/// What drawing found out.
#[derive(Default)]
struct Drawing {
    spots: RefCell<Vec<Spot>>,
    content: Cell<f32>,
    colour_at: Cell<Option<Area>>,
}

impl Drawing {
    fn spot(&self, part: Part, area: Area) {
        self.spots.borrow_mut().push(Spot { part, area });
    }
}

// ---- using it -------------------------------------------------------------------------------------------

/// What is left to do once nothing holds the window's state: these run messages of their own.
enum Then {
    /// Windows' own answer.
    Default,
    Done,
    /// The choices of a card, below this part of the window.
    Choose(usize, Area),
    Place(RECT),
    /// The report could not be made.
    NoReport,
    /// The keyboard goes to the box for the colour (true), or back to the window.
    Type(bool),
}

struct State {
    board: Board,
    hwnd: HWND,
    edit: HWND,
    font: HFONT,
    scale: f32,
    ask: Box<dyn Fn(Ask)>,
    tell: Sender<News>,
    news: Receiver<News>,
    tracked: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static INKS: Cell<Option<Inks>> = const { Cell::new(None) };
}

impl State {
    fn redraw(&self) {
        let _ = unsafe { InvalidateRect(self.hwnd, None, false) };
    }

    fn set(&self, path: &'static str, value: impl Into<Value>) {
        (self.ask)(Ask::Set(path, value.into()));
    }

    fn part_at(&self, (x, y): (f32, f32)) -> Option<(Part, Area)> {
        let mut spots = self.board.spots.iter().rev();
        let spot = spots.find(|s| s.area.contains(x, y))?;
        Some((spot.part, spot.area))
    }

    fn area_of(&self, part: Part) -> Option<Area> {
        let spot = self.board.spots.iter().find(|s| s.part == part)?;
        Some(spot.area)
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
                self.set_font();
                return Then::Place(unsafe { *(l as *const RECT) });
            }
            WM_SETTINGCHANGE => {
                self.board.colours = Colours::now();
                dress(self.hwnd, &self.board.colours);
                self.redraw();
                return Then::Default;
            }
            WM_SETFOCUS => {
                self.redraw();
                let typing =
                    matches!(self.board.focus, Focus::Card(place) if self.is_colour(place));
                if typing {
                    return Then::Type(true);
                }
            }
            WM_COMMAND if l == self.edit.0 as isize => match (w >> 16) as u32 {
                EN_CHANGE => self.typed(),
                EN_SETFOCUS => self.in_colour(),
                _ => {}
            },
            WM_MOUSEMOVE => self.moved(at),
            WM_MOUSELEAVE => {
                self.tracked = false;
                self.board.pointer = None;
                self.redraw();
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => return self.pressed(at),
            WM_LBUTTONUP => return self.let_go(at),
            WM_CAPTURECHANGED => {
                self.board.press = None;
                self.redraw();
            }
            WM_MOUSEWHEEL => {
                let notches = (w >> 16) as u16 as i16 as f32 / WHEEL_DELTA as f32;
                self.scroll_to(self.board.scroll - notches * WHEEL_STEP);
            }
            WM_KEYDOWN => return self.key(VIRTUAL_KEY(w as u16)),
            _ => return Then::Default,
        }
        Then::Done
    }

    fn hear(&mut self) -> Then {
        let mut then = Then::Done;
        while let Ok(news) = self.news.try_recv() {
            match news {
                News::Settings(settings) => self.board.settings = *settings,
                News::Update(update) => self.board.update = update,
                News::Reported(file) => {
                    self.board.reporting = false;
                    match file {
                        Some(file) => (self.ask)(Ask::Locate(file.to_string_lossy().into())),
                        None => then = Then::NoReport,
                    }
                }
            }
        }
        self.redraw();
        then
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
        self.place_edit();
    }

    // ---- the colour's box ---------------------------------------------------------------------------

    fn is_colour(&self, place: usize) -> bool {
        let card = self.board.card(place);
        card.is_some_and(|c| c.control == Control::Colour)
    }

    fn set_font(&mut self) {
        let before = std::mem::replace(&mut self.font, font(TEXT * self.scale, FW_NORMAL.0 as i32));
        let font = WPARAM(self.font.0 as usize);
        unsafe { SendMessageW(self.edit, WM_SETFONT, font, LPARAM(1)) };
        delete(HGDIOBJ(before.0));
    }

    /// The box follows the page.
    fn place_edit(&self) {
        let Some(area) = self.board.colour_at else {
            let _ = unsafe { ShowWindow(self.edit, SW_HIDE) };
            return;
        };
        // One line of text in the middle of the frame that is drawn around it.
        let line = self.board.painter.line("#", plain(TEXT));
        let height = line.map_or(TEXT * 1.4, |t| t.height);
        let at = area.middle(area.w - 2.0 * FIELD_PADDING, height);
        let px = |dip: f32| (dip * self.scale).round() as i32;
        let (x, y, w, h) = (px(at.x), px(at.y), px(at.w), px(at.h));
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW;
        if let Err(e) = unsafe { SetWindowPos(self.edit, None, x, y, w, h, flags) } {
            log::debug(format!("the colour's box stays where it was: {e}"));
        }
    }

    fn typed(&mut self) {
        let mut text = [0u16; 64];
        let length = unsafe { GetWindowTextW(self.edit, &mut text) } as usize;
        let colour = pages::colour(&String::from_utf16_lossy(&text[..length]));
        self.board.wrong_colour = colour.is_none();
        // Saved as soon as it is right, so that closing the window loses nothing.
        if let Some(colour) = colour
            && colour.text() != self.board.settings.accent.as_deref()
        {
            self.set(ACCENT_PATH, colour);
        }
        self.redraw();
    }

    /// The user clicked into it.
    fn in_colour(&mut self) {
        let blocks = self.board.blocks();
        let colour = |b: &Block| matches!(b, Block::Card(c) if c.control == Control::Colour);
        if let Some(place) = blocks.iter().position(colour) {
            self.board.focus = Focus::Card(place);
        }
        self.redraw();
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
        let part = |at| self.part_at(at).map(|(part, _)| part);
        let changed = before.and_then(part) != part(at);
        match &self.board.press {
            Some(Press {
                part: Part::Scroll,
                grip,
                ..
            }) => self.drag_page(at.1 - grip),
            Some(Press {
                part: Part::Card(place),
                value: Some(_),
                ..
            }) => self.drag_number(*place, at.0),
            _ if changed => self.redraw(),
            _ => {}
        }
    }

    fn pressed(&mut self, at: (f32, f32)) -> Then {
        self.board.focus_shown = false;
        let Some((part, area)) = self.part_at(at) else {
            self.redraw();
            return Then::Type(false);
        };
        if !matches!(part, Part::Card(place) if self.is_colour(place)) {
            unsafe { SetCapture(self.hwnd) };
        }
        let mut press = Press {
            part,
            value: None,
            grip: 0.0,
        };
        match part {
            Part::Nav(page) => self.turn_to(page),
            Part::Scroll => {
                let thumb = self.board.thumb(self.board.content).unwrap_or(area);
                // Beside the thumb it jumps there, held by its middle.
                press.grip = if (thumb.y..thumb.bottom()).contains(&at.1) {
                    at.1 - thumb.y
                } else {
                    thumb.h / 2.0
                };
                let top = at.1 - press.grip;
                self.board.press = Some(press);
                self.drag_page(top);
                return Then::Done;
            }
            Part::Card(place) => {
                self.board.focus = Focus::Card(place);
                if self.is_colour(place) {
                    // Beside the text, but still the box.
                    self.redraw();
                    return Then::Type(true);
                }
                if let Some(Control::Number { value, .. }) =
                    self.board.card(place).map(|c| c.control)
                {
                    press.value = Some(value);
                    self.board.press = Some(press);
                    self.drag_number(place, at.0);
                    return Then::Type(false);
                }
            }
        }
        self.board.press = Some(press);
        self.redraw();
        Then::Type(false)
    }

    fn let_go(&mut self, at: (f32, f32)) -> Then {
        let Some(press) = self.board.press.take() else {
            return Then::Done;
        };
        if let Err(e) = unsafe { ReleaseCapture() } {
            log::debug(format!("letting go of the pointer: {e}"));
        }
        self.redraw();
        let same = self.part_at(at).is_some_and(|(part, _)| part == press.part);
        match press.part {
            Part::Card(place) if same && press.value.is_none() => self.use_card(place),
            _ => Then::Done,
        }
    }

    fn drag_page(&mut self, top: f32) {
        if let Some(thumb) = self.board.thumb(self.board.content) {
            let way = (self.board.size.1 - thumb.h).max(1.0);
            self.scroll_to(top / way * self.board.most_scroll());
        }
    }

    fn drag_number(&mut self, place: usize, x: f32) {
        let Some(area) = self.area_of(Part::Card(place)) else {
            return;
        };
        let share = (x - area.x - THUMB / 2.0) / (area.w - THUMB);
        if let Some(Control::Number { range, .. }) = self.board.card(place).map(|c| c.control) {
            let value = range.0 + f64::from(share.clamp(0.0, 1.0)) * (range.1 - range.0);
            self.set_number(place, value);
        }
    }

    /// To the nearest step.
    fn set_number(&mut self, place: usize, value: f64) {
        let Some(Control::Number {
            path,
            value: now,
            range,
            step,
        }) = self.board.card(place).map(|c| c.control)
        else {
            return;
        };
        let per = (1.0 / step).round();
        let value = (value.clamp(range.0, range.1) * per).round() / per;
        let held = self.board.press.as_mut().and_then(|p| p.value.as_mut());
        let before = match held {
            Some(held) => std::mem::replace(held, value),
            None => now,
        };
        if before != value {
            self.set(path, value);
        }
        self.redraw();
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
        if self.board.page != page {
            self.board.page = page;
            self.board.scroll = 0.0;
        }
        self.redraw();
    }

    // ---- what controls do ---------------------------------------------------------------------------

    fn use_card(&mut self, place: usize) -> Then {
        let Some(card) = self.board.card(place).filter(|c| c.on) else {
            return Then::Done;
        };
        if self.board.waits(&card.control) {
            return Then::Done;
        }
        match card.control {
            Control::Choice(..) => {
                if let Some(area) = self.area_of(Part::Card(place)) {
                    return Then::Choose(place, area);
                }
            }
            Control::Switch(path, on) => self.set(path, !on),
            Control::Widget(widget, on) => (self.ask)(Ask::Widget(widget.kind(), !on)),
            Control::Button(_, does) => self.act(does),
            Control::Number { .. } | Control::Colour => {}
        }
        Then::Done
    }

    fn act(&mut self, does: Does) {
        match does {
            Does::Update => (self.ask)(Ask::Update),
            Does::Folder(path) => (self.ask)(Ask::Open(path.to_string_lossy().into())),
            Does::Quit => (self.ask)(Ask::Quit),
            Does::Report => {
                self.board.reporting = true;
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
        let shift = unsafe { GetKeyState(VK_SHIFT.0.into()) } < 0;
        self.board.focus_shown = true;
        match (key, self.board.focus) {
            (VK_TAB, _) => return self.next_focus(!shift),
            (VK_PRIOR, _) => self.scroll_to(self.board.scroll - self.board.size.1),
            (VK_NEXT, _) => self.scroll_to(self.board.scroll + self.board.size.1),
            (VK_HOME, Focus::Card(_)) => self.scroll_to(0.0),
            (VK_END, Focus::Card(_)) => self.scroll_to(self.board.most_scroll()),
            (VK_HOME, Focus::Nav) => self.turn_to(0),
            (VK_END, Focus::Nav) => self.turn_to(PAGES.len() - 1),
            (VK_UP, Focus::Nav) => self.turn_to(self.board.page.saturating_sub(1)),
            (VK_DOWN, Focus::Nav) => self.turn_to((self.board.page + 1).min(PAGES.len() - 1)),
            (VK_SPACE | VK_RETURN, Focus::Card(place)) => {
                self.redraw();
                return self.use_card(place);
            }
            (VK_LEFT | VK_DOWN, Focus::Card(place)) => self.nudge(place, key == VK_DOWN, false),
            (VK_RIGHT | VK_UP, Focus::Card(place)) => self.nudge(place, key == VK_UP, true),
            _ => return Then::Default,
        }
        self.redraw();
        Then::Done
    }

    /// The arrows move a slider by a step; up and down go through a choice.
    fn nudge(&mut self, place: usize, upright: bool, more: bool) {
        match self.board.card(place).filter(|c| c.on).map(|c| c.control) {
            Some(Control::Number { value, step, .. }) => {
                self.set_number(place, if more { value + step } else { value - step });
            }
            Some(Control::Choice(path, now, all)) if upright => {
                let at = all.iter().position(|(v, _)| *v == now).unwrap_or(0);
                let to = if more {
                    at.checked_sub(1)
                } else {
                    Some(at + 1)
                };
                if let Some((value, _)) = to.and_then(|to| all.get(to)) {
                    self.set(path, *value);
                }
            }
            _ => {}
        }
    }

    /// The next thing that can be used, round and round: the list of pages, then the cards.
    fn next_focus(&mut self, forward: bool) -> Then {
        let mut all = vec![Focus::Nav];
        for (place, block) in self.board.blocks().iter().enumerate() {
            if let Block::Card(card) = block
                && card.on
                && !self.board.waits(&card.control)
            {
                all.push(Focus::Card(place));
            }
        }
        let count = all.len();
        let at = all.iter().position(|f| *f == self.board.focus).unwrap_or(0);
        let to = all[(at + if forward { 1 } else { count - 1 }) % count];
        self.board.focus = to;
        self.redraw();
        let Focus::Card(place) = to else {
            return Then::Type(false);
        };
        self.bring_up(place);
        Then::Type(self.is_colour(place))
    }

    /// Scrolls until the card can be seen. One far away has no place yet, so the page is drawn at its ends first.
    fn bring_up(&mut self, place: usize) {
        let (width, height) = self.board.size;
        let px = |dip: f32| (dip * self.scale).round() as i32;
        let place_of = |board: &Board| {
            let mut spots = board.spots.iter();
            let spot = spots.find(|s| s.part == Part::Card(place));
            spot.map(|s| s.area)
        };
        let mut at = self.board.scroll;
        loop {
            if let Some(area) = place_of(&self.board) {
                let (top, bottom) = (area.y - PAGE_PADDING, area.bottom() + PAGE_PADDING);
                if top < 0.0 {
                    at += top;
                } else if bottom > height {
                    at += bottom - height;
                }
                return self.scroll_to(at);
            }
            // Down a window at a time, then from the top.
            let next = if at >= self.board.most_scroll() {
                0.0
            } else {
                at + height / 2.0
            };
            if next == 0.0 && at == 0.0 {
                return;
            }
            at = next.min(self.board.most_scroll());
            self.board.scroll = at;
            if let Err(e) = self.board.render(px(width), px(height), self.scale) {
                return log::error(format!("drawing the settings failed: {e}"));
            }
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

/// The title bar's colour, and the box's.
fn dress(hwnd: HWND, colours: &Colours) {
    let dark = BOOL::from(colours.dark);
    let value = (&raw const dark).cast();
    let done = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, value, 4) };
    if let Err(e) = done {
        log::debug(format!("the settings' title bar stays light: {e}"));
    }
    let inks = Inks::new(colours.ink, colours.field, colours.accent);
    if let Some(before) = INKS.replace(Some(inks)) {
        before.free();
    }
}

// ---- the window -----------------------------------------------------------------------------------------

unsafe extern "system" fn procedure(hwnd: HWND, id: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let default = || unsafe { DefWindowProcW(hwnd, id, w, l) };
    match id {
        WM_CTLCOLOREDIT if let Some(inks) = INKS.get() => return inks.apply(HDC(w.0 as _)),
        // Everything is painted over anyway.
        WM_ERASEBKGND => return LRESULT(1),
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

fn with<T>(look: impl FnOnce(&mut State) -> T) -> Option<T> {
    STATE.with_borrow_mut(|state| state.as_mut().map(look))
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
        Then::Type(typing) => {
            let Some(edit) = with(|s| s.edit) else { return };
            let to = if typing { edit } else { hwnd };
            unsafe {
                if GetFocus() != to
                    && let Err(e) = SetFocus(to)
                {
                    log::debug(format!("the keyboard stays where it is: {e}"));
                }
            }
        }
        Then::Choose(place, area) => {
            if let Err(e) = choose(hwnd, place, area) {
                log::error(format!("a menu of the settings failed: {e}"));
            }
        }
    }
}

fn choose(hwnd: HWND, place: usize, area: Area) -> Result<()> {
    let found = with(|s| (s.board.card(place), s.scale, s.board.colours.dark));
    let Some((Some(card), scale, dark)) = found else {
        return Ok(());
    };
    let Control::Choice(path, now, all) = card.control else {
        return Ok(());
    };
    let px = |dip: f32| (dip * scale).round() as i32;
    let mut corner = POINT {
        x: px(area.x),
        y: px(area.y),
    };
    if !unsafe { ClientToScreen(hwnd, &mut corner) }.as_bool() {
        return Err(Error::from_win32());
    }
    let at = Rect {
        left: corner.x,
        top: corner.y,
        right: corner.x + px(area.w),
        bottom: corner.y + px(area.h),
    };
    let entry = |(value, name): &(&'static str, &str)| {
        Entry::new(*name, Value::from(*value)).checked(*value == now)
    };
    let entries = all.iter().map(entry).collect();
    if let Some(value) = menu::show(hwnd, entries, Anchor::Tile(at, Edge::Top), dark)? {
        with(|s| s.set(path, value));
    }
    Ok(())
}

/// Keys that the box for the colour would keep to itself.
fn leaves_edit(message: &MSG) -> bool {
    if message.message != WM_KEYDOWN && message.message != WM_CHAR {
        return false;
    }
    if with(|s| s.edit != message.hwnd).unwrap_or(true) {
        return false;
    }
    match VIRTUAL_KEY(message.wParam.0 as u16) {
        VK_TAB => {
            if message.message == WM_KEYDOWN
                && let Some(then) = with(|s| s.key(VK_TAB))
            {
                let window = with(|s| s.hwnd).unwrap_or_default();
                finish(window, then);
            }
            true
        }
        // It would only beep.
        VK_RETURN | VK_ESCAPE => true,
        _ => false,
    }
}

fn create(board: &Board) -> Result<(HWND, HWND, f32)> {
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
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).ok()?;
        let (mut dpi, mut other) = (0, 0);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut other)?;
        let scale = dpi as f32 / 96.0;
        let room = info.rcWork;
        let (wide, high) = (room.right - room.left, room.bottom - room.top);
        let w = ((SIZE.0 * scale) as i32).min(wide);
        let h = ((SIZE.1 * scale) as i32).min(high);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            TITLE,
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            room.left + (wide - w) / 2,
            room.top + (high - h) / 2,
            w,
            h,
            None,
            None,
            instance,
            None,
        )?;
        dress(hwnd, &board.colours);
        let text = board.settings.accent.clone().unwrap_or_default();
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            &HSTRING::from(text),
            WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            0,
            0,
            hwnd,
            None,
            instance,
            None,
        )?;
        if let Err(e) = SetWindowTheme(edit, w!(""), w!("")) {
            log::debug(format!("the colour's box keeps its theme: {e}"));
        }
        Ok((hwnd, edit, scale))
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
    let (hwnd, edit, scale) = create(&board)?;
    let mut state = State {
        board,
        hwnd,
        edit,
        font: HFONT::default(),
        scale,
        ask,
        tell,
        news,
        tracked: false,
    };
    state.set_font();
    STATE.set(Some(state));
    // The dock waits for this, and then brings the window to the front.
    if ready.send(hwnd.0 as isize).is_err() {
        log::debug("nobody waits for the settings window");
    }
    let mut message = MSG::default();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            if leaves_edit(&message) {
                continue;
            }
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    if let Some(state) = STATE.take() {
        delete(HGDIOBJ(state.font.0));
    }
    if let Some(inks) = INKS.take() {
        inks.free();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::parse;

    fn board(json: &str) -> Board {
        Board::new(parse(json), UpdateCard::default()).unwrap()
    }

    #[test]
    fn every_page_draws_and_what_is_off_cannot_be_used() {
        let mut board = board("{}");
        for page in 0..PAGES.len() {
            board.turn_to(page, 0.0, page % 2 == 0);
            board.render(820, 6000, 1.0).unwrap();
            let blocks = board.blocks();
            assert!(board.content < 6000.0);
            for (place, block) in blocks.iter().enumerate() {
                let Block::Card(card) = block else { continue };
                let there = board.spots.iter().any(|s| s.part == Part::Card(place));
                assert_eq!(there, card.on, "{}", card.title);
            }
        }
    }

    /// The window exists but is never shown.
    fn hidden(json: &str, page: usize) -> (State, Receiver<Ask>) {
        let mut board = board(json);
        board.turn_to(page, 0.0, true);
        let (hwnd, edit, _) = create(&board).unwrap();
        board.render(820, 600, 1.0).unwrap();
        let (ask, asks) = channel();
        let (tell, news) = channel();
        let state = State {
            board,
            hwnd,
            edit,
            font: HFONT::default(),
            scale: 1.0,
            ask: Box::new(move |a| ask.send(a).unwrap()),
            tell,
            news,
            tracked: true,
        };
        (state, asks)
    }

    fn place(state: &State, title: &str) -> usize {
        let blocks = state.board.blocks();
        let card = |b: &Block| matches!(b, Block::Card(c) if c.title == title);
        blocks.iter().position(card).unwrap()
    }

    fn click(state: &mut State, (x, y): (f32, f32)) -> Then {
        let at = (y as isize) << 16 | x as isize;
        state.on(WM_LBUTTONDOWN, 0, at);
        state.on(WM_LBUTTONUP, 0, at)
    }

    fn asked(asks: &Receiver<Ask>) -> Vec<String> {
        let text = |ask| match ask {
            Ask::Set(path, value) => format!("{path}={}", value.pretty().trim()),
            other => format!("{other:?}"),
        };
        asks.try_iter().map(text).collect()
    }

    #[test]
    fn clicks_and_keys_ask_the_dock_for_changes() {
        let grows = r#"{ "appearance": { "magnification": { "enabled": true } } }"#;
        let (mut state, asks) = hidden(grows, 0);
        let area = |state: &State, title| state.area_of(Part::Card(place(state, title))).unwrap();
        let middle = |a: Area| (a.x + a.w / 2.0, a.y + a.h / 2.0);

        let at = middle(area(&state, "움직임 효과"));
        click(&mut state, at);
        assert_eq!(asked(&asks), ["appearance.animations=false"]);
        // Pressed, but let go somewhere else.
        state.on(WM_LBUTTONDOWN, 0, (at.1 as isize) << 16 | at.0 as isize);
        state.on(WM_LBUTTONUP, 0, 0);
        assert!(asked(&asks).is_empty());

        let slider = area(&state, "확대 정도");
        click(&mut state, (slider.right() - 1.0, slider.y + 5.0));
        assert_eq!(asked(&asks), ["appearance.magnification.maxScale=2"]);
        state.key(VK_LEFT);
        assert_eq!(asked(&asks), ["appearance.magnification.maxScale=1.4"]);

        let style = middle(area(&state, "유리 스타일"));
        assert!(matches!(click(&mut state, style), Then::Choose(0, _)));
        state.key(VK_DOWN);
        assert_eq!(asked(&asks), ["appearance.style=\"frosted\""]);

        // Round and round, stopping at the box for the colour.
        state.turn_to(0);
        let stops: Vec<bool> = (0..7)
            .map(|_| matches!(state.key(VK_TAB), Then::Type(true)))
            .collect();
        assert_eq!(stops, [false, false, true, false, false, false, false]);
        assert_eq!(state.board.focus, Focus::Nav);

        unsafe { SetWindowTextW(state.edit, w!("3b82f6")) }.unwrap();
        state.typed();
        assert_eq!(asked(&asks), ["appearance.accentColor=\"#3b82f6\""]);
        unsafe { SetWindowTextW(state.edit, w!("3b82")) }.unwrap();
        state.typed();
        assert!(state.board.wrong_colour && asked(&asks).is_empty());
    }

    #[test]
    fn the_keyboard_brings_far_cards_into_view() {
        let (mut state, asks) = hidden("{}", 1);
        let last = place(&state, "날짜도 보기");
        while state.board.focus != Focus::Card(last) {
            state.key(VK_TAB);
        }
        state.board.render(820, 600, 1.0).unwrap();
        let area = state.area_of(Part::Card(last)).unwrap();
        assert!(area.y > 0.0 && area.bottom() < 600.0);
        state.key(VK_SPACE);
        assert_eq!(asked(&asks), ["clock.showDate=false"]);
    }

    #[test]
    fn a_page_scrolls_no_further_than_its_end() {
        let mut board = board("{}");
        board.turn_to(1, 99_999.0, true);
        board.render(820, 600, 1.0).unwrap();
        assert!(board.scroll > 0.0 && (board.scroll - board.content + 600.0).abs() < 0.1);
        let thumb = board.thumb(board.content).unwrap();
        assert!((thumb.bottom() - 600.0).abs() < 0.01);
        board.turn_to(2, 50.0, true);
        board.render(820, 6000, 1.0).unwrap();
        assert_eq!(board.scroll, 0.0);
    }
}
