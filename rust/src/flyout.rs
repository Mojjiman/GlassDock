//! Windows next to the dock: acrylic with one picture on it, drawn anew when something changes. What it shows is a
//! `Sheet`, which also says what each part of the picture does.

use crate::app::Action;
use crate::canvas::Canvas;
use crate::lens::Rect;
use crate::log;
use crate::look::{Look, argb, fade};
use crate::metrics::Edge;
use crate::paint::{Area, Fill, Font, Page, Painter, Wrap, bold, icons, plain};
use crate::popup::Popup;
use crate::tray::{Button, Mouse};
use crate::window::{self, Role};
use std::cell::{Cell, RefCell};
use windows::UI::Color;
use windows::UI::Composition::Compositor;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, ReleaseCapture, SetCapture, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Between a flyout and the pill, and the screen's ends.
const GAP: f32 = 10.0;
const ICON_BUTTON: f32 = 30.0;
const ICON_BUTTON_GLYPH: f32 = 13.0;
pub const MUTED: u8 = 0xA8;
pub const FAINT: u8 = 0x70;
const LINK_PADDING: (f32, f32) = (8.0, 3.0);
/// Between two links.
pub const LINK_GAP: f32 = 6.0;
/// The scroll bar is a slim pill to the right of what scrolls.
pub const SCROLL_GUTTER: f32 = 12.0;
const SCROLL_THUMB: f32 = 4.0;
const SCROLL_THUMB_HOT: f32 = 6.0;
const SCROLL_THUMB_LEAST: f32 = 28.0;
/// One notch of the wheel.
const WHEEL_STEP: f32 = 60.0;

/// The deep tint over the acrylic: the system's alone turns a flat grey over light windows.
fn tint(dark: bool) -> [Color; 2] {
    if dark {
        [argb(0xD0, 0x26, 0x27, 0x30), argb(0xE0, 0x12, 0x12, 0x18)]
    } else {
        [argb(0xC8, 0xFF, 0xFF, 0xFF), argb(0xD8, 0xEE, 0xEF, 0xF4)]
    }
}

pub trait Sheet {
    /// Width and height in DIP.
    fn size(&self, painter: &Painter) -> Result<(f32, f32)>;
    fn paint(&self, ui: &Ui) -> Result<()>;
    fn tinted(&self) -> bool {
        true
    }
    /// It glides and needs the next frame too.
    fn moving(&self) -> bool {
        false
    }
}

/// A slider in a flyout.
#[derive(Clone, Debug, PartialEq)]
pub enum Slider {
    Scroll,
    Volume,
    /// A program's in the mixer, where the wheel scrolls the list instead.
    AppVolume(String),
    /// The playing app's.
    Player,
    Position,
}

/// What a part of the picture does.
#[derive(Clone, Debug, Default)]
pub struct Touch {
    pub click: Option<Action>,
    pub menu: Option<Action>,
    /// Pressed and held still.
    pub hold: Option<Action>,
    /// Pressed and moved away.
    pub drag: Option<Action>,
    pub slide: Option<Slider>,
    pub tip: Option<String>,
    /// A tray icon's number: its program hears everything the mouse does here.
    pub raw: Option<u32>,
}

impl Touch {
    pub fn click(action: Action) -> Self {
        Self {
            click: Some(action),
            ..Default::default()
        }
    }

    pub fn slide(slider: Slider) -> Self {
        Self {
            slide: Some(slider),
            ..Default::default()
        }
    }

    pub fn tip(mut self, text: impl Into<String>) -> Self {
        self.tip = Some(text.into());
        self
    }

    /// What can only be pressed shows a hand; things with more to them, like icons, keep the arrow.
    fn pointer(&self) -> PCWSTR {
        match &self.click {
            Some(Action::Rename(_)) => IDC_IBEAM,
            Some(_) if self.menu.is_none() => IDC_HAND,
            _ if self.slide.is_some() => IDC_HAND,
            _ => PCWSTR::null(),
        }
    }
}

#[derive(Clone)]
struct Spot {
    area: Area,
    touch: Touch,
}

/// What scrolls, and where the thumb runs.
#[derive(Clone, Copy, Default)]
struct Scrolled {
    view: Area,
    content: f32,
    thumb: Area,
}

#[derive(Default)]
struct Seen {
    spots: Vec<Spot>,
    scrolled: Option<Scrolled>,
}

/// A sheet draws through this; areas are DIP in the flyout.
pub struct Ui<'a> {
    pub page: &'a Page<'a>,
    pub painter: &'a Painter,
    pub look: &'a Look,
    pointer: Option<(f32, f32)>,
    scroll: f32,
    /// What scrolls is being drawn: its visible part.
    inside: Cell<Option<Area>>,
    seen: RefCell<Seen>,
}

impl Ui<'_> {
    pub fn ink(&self, alpha: u8) -> Color {
        fade(self.look.text, alpha)
    }

    /// The plate below what the pointer is on.
    pub fn hover(&self) -> Color {
        if self.look.dark {
            argb(0x30, 0xFF, 0xFF, 0xFF)
        } else {
            argb(0x22, 0, 0, 0)
        }
    }

    /// Where the area is on the page, cut to what can be seen of it.
    fn visible(&self, area: Area) -> Option<Area> {
        let Some(view) = self.inside.get() else {
            return Some(area);
        };
        let top = (area.y - self.scroll).max(view.y);
        let bottom = (area.bottom() - self.scroll).min(view.bottom());
        (bottom > top).then(|| Area::new(area.x, top, area.w, bottom - top))
    }

    pub fn hot(&self, area: Area) -> bool {
        let on = |(x, y)| self.visible(area).is_some_and(|a| a.contains(x, y));
        self.pointer.is_some_and(on)
    }

    /// Makes an area do something; true while the pointer is on it. What is added later lies on top.
    pub fn touch(&self, area: Area, touch: Touch) -> bool {
        if let Some(area) = self.visible(area) {
            self.seen.borrow_mut().spots.push(Spot { area, touch });
        }
        self.hot(area)
    }

    /// Draws `content` DIP of something in this view; areas inside stay those of the unscrolled whole.
    pub fn scrolled(
        &self,
        view: Area,
        content: f32,
        draw: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.inside.set(Some(view));
        let drawn = self.page.inside(view, (0.0, -self.scroll), draw);
        self.inside.set(None);
        drawn?;
        let mut thumb = Area::default();
        if content > view.h {
            let long = (view.h * view.h / content).max(SCROLL_THUMB_LEAST);
            let way = self.scroll / (content - view.h) * (view.h - long);
            let gutter = Area::new(view.right(), view.y, SCROLL_GUTTER, view.h);
            let hot = self.touch(gutter, Touch::slide(Slider::Scroll));
            let (wide, alpha) = if hot {
                (SCROLL_THUMB_HOT, 0x90)
            } else {
                (SCROLL_THUMB, 0x40)
            };
            thumb = Area::new(gutter.x, gutter.y + way, gutter.w, long);
            let pill = thumb.middle(wide, long);
            self.page.fill(pill, wide / 2.0, self.ink(alpha))?;
        }
        self.seen.borrow_mut().scrolled = Some(Scrolled {
            view,
            content,
            thumb,
        });
        Ok(())
    }

    /// Text cut at the width, in the middle of the area's height.
    pub fn label(&self, text: &str, font: Font, area: Area, colour: Color) -> Result<f32> {
        let text = self.painter.text(text, font, area.w.max(0.0), Wrap::Cut)?;
        let y = area.y + (area.h - text.height) / 2.0;
        self.page.text(&text, area.x, y, colour)?;
        Ok(text.width)
    }

    /// A round glyph button of the usual size; returns nothing, as its place is given.
    pub fn icon_button(&self, area: Area, glyph: &str, touch: Touch) -> Result<()> {
        self.round_button(area, glyph, ICON_BUTTON_GLYPH, false, touch)
    }

    pub fn round_button(
        &self,
        area: Area,
        glyph: &str,
        size: f32,
        filled: bool,
        touch: Touch,
    ) -> Result<()> {
        let hot = self.touch(area, touch);
        let disc = match (filled, hot) {
            (true, true) => 0x33,
            (true, false) => 0x1F,
            (false, true) => 0x1A,
            (false, false) => 0,
        };
        if disc > 0 {
            self.page.fill(area, area.h / 2.0, self.ink(disc))?;
        }
        let ink = self.ink(if filled { 0xFF } else { MUTED });
        self.page.centred(glyph, icons(size), area, ink)
    }

    /// A flat text button that ends at `right`, `middle` high; returns where it starts.
    pub fn link(
        &self,
        right: f32,
        middle: f32,
        text: &str,
        strong: bool,
        touch: Option<Touch>,
    ) -> Result<f32> {
        let font = if strong { bold(12.0) } else { plain(12.0) };
        let line = self.painter.line(text, font)?;
        let (px, py) = LINK_PADDING;
        let (w, h) = (line.width + 2.0 * px, line.height + 2.0 * py);
        let area = Area::new(right - w, middle - h / 2.0, w, h);
        let ink = if touch.is_some() { 0xFF } else { 0x60 };
        if touch.is_some_and(|t| self.touch(area, t)) {
            self.page.fill(area, 4.0, self.ink(0x1A))?;
        }
        self.page
            .text(&line, area.x + px, area.y + py, self.ink(ink))?;
        Ok(area.x)
    }

    /// A rounded bar filled up to `value` (0 to 1): it can be pressed and dragged anywhere in `area`.
    pub fn slider(
        &self,
        area: Area,
        thick: f32,
        value: f32,
        fill: Color,
        slider: Slider,
    ) -> Result<()> {
        self.touch(area, Touch::slide(slider));
        self.bar(area, thick, value, fill)
    }

    /// A slider's picture alone.
    pub fn bar(&self, area: Area, thick: f32, value: f32, fill: Color) -> Result<()> {
        let track = area.middle(area.w, thick);
        self.page.fill(track, thick / 2.0, self.ink(0x26))?;
        let part = Area {
            w: track.w * value.clamp(0.0, 1.0),
            ..track
        };
        // The fill starts round and ends straight at the value.
        self.page.inside(part, (0.0, 0.0), || {
            self.page.fill(track, thick / 2.0, fill)
        })
    }

    /// An icon over a name of at most two lines, centred.
    pub fn name(&self, text: &str, size: f32, area: Area) -> Result<()> {
        let text = self.painter.text(text, plain(size), area.w, Wrap::Two)?;
        self.page.text(&text, area.x, area.y, self.look.text)
    }
}

pub const fn icon_button_area(right: f32, middle: f32) -> Area {
    let half = ICON_BUTTON / 2.0;
    Area::new(right - ICON_BUTTON, middle - half, ICON_BUTTON, ICON_BUTTON)
}

/// What the user did in a flyout.
#[derive(Clone, Debug)]
pub enum Said {
    Nothing,
    /// The pointer is on another part.
    Redraw,
    Act(Action),
    /// 0 to 1, and whether the user let go.
    Slide(Slider, f32, bool),
    /// Turns of the wheel over a slider.
    Wheel(Slider, f32),
    /// The held part follows the pointer (DIP, with what scrolled).
    Carry(f32, f32),
    PutDown,
}

/// What the mouse did over a tray icon.
#[derive(Clone, Copy, Debug)]
pub struct Raw {
    pub number: u32,
    pub area: Area,
    pub mouse: Mouse,
}

/// Where the flyout belongs.
#[derive(Clone, Copy)]
pub struct Place {
    /// What it opens from and the whole pill, on the screen.
    pub anchor: Rect,
    pub pill: Rect,
    pub screen: Rect,
    pub scale: f32,
    pub edge: Edge,
}

struct Press {
    spot: Spot,
    at: (f32, f32),
    /// It was held long enough to be picked up.
    carried: bool,
}

pub struct Flyout {
    popup: Popup,
    painter: Painter,
    look: Look,
    place: Place,
    seen: Seen,
    pointer: Option<(f32, f32)>,
    scroll: f32,
    press: Option<Press>,
    /// For the programs of tray icons, in order.
    raw: Vec<Raw>,
}

impl Flyout {
    pub fn new(
        compositor: &Compositor,
        canvas: &Canvas,
        painter: &Painter,
        look: &Look,
        place: Place,
    ) -> Result<Self> {
        let style = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        let popup = Popup::new(compositor, canvas, Role::Flyout, "GlassDock", style, None)?;
        dress(popup.hwnd, look.dark);
        Ok(Self {
            popup,
            painter: painter.clone(),
            look: *look,
            place,
            seen: Seen::default(),
            pointer: None,
            scroll: 0.0,
            press: None,
            raw: Vec::new(),
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.popup.hwnd
    }

    /// Draws the sheet, and moves the window if its size changed.
    pub fn draw(&mut self, sheet: &dyn Sheet) -> Result<()> {
        let (w, h, pixels) = self.render(sheet)?;
        self.popup.draw(w, h, &pixels)?;
        self.popup.show(self.corner(w, h))
    }

    /// The sheet's size and pixels.
    pub fn render(&mut self, sheet: &dyn Sheet) -> Result<(i32, i32, Vec<u32>)> {
        let scale = self.place.scale;
        let (w, h) = sheet.size(&self.painter)?;
        let (w, h) = ((w * scale).ceil() as i32, (h * scale).ceil() as i32);
        let whole = Area::new(0.0, 0.0, w as f32 / scale, h as f32 / scale);
        // Once more if what scrolls turned out shorter than before.
        loop {
            let mut seen = Seen::default();
            let pixels = self.painter.paint(w, h, scale, |page| {
                if sheet.tinted() {
                    let [top, bottom] = tint(self.look.dark);
                    page.fill(whole, 0.0, Fill::down(whole, top, bottom))?;
                }
                let ui = Ui {
                    page,
                    painter: &self.painter,
                    look: &self.look,
                    pointer: self.pointer,
                    scroll: self.scroll,
                    inside: Cell::new(None),
                    seen: RefCell::default(),
                };
                sheet.paint(&ui)?;
                seen = ui.seen.into_inner();
                Ok(())
            })?;
            self.seen = seen;
            let wanted = self.scroll.clamp(0.0, self.most_scroll());
            if wanted == self.scroll {
                return Ok((w, h, pixels));
            }
            self.scroll = wanted;
        }
    }

    fn most_scroll(&self) -> f32 {
        self.seen
            .scrolled
            .map_or(0.0, |s| (s.content - s.view.h).max(0.0))
    }

    /// Centred on its anchor, away from the dock's edge.
    fn corner(&self, w: i32, h: i32) -> (i32, i32) {
        let Place {
            anchor,
            pill,
            screen,
            scale,
            edge,
        } = self.place;
        let gap = (GAP * scale) as i32;
        let centred = |middle: i32, size: i32, from: i32, to: i32| {
            let least = from + gap;
            (middle - size / 2).clamp(least, (to - size - gap).max(least))
        };
        let x = centred(
            (anchor.left + anchor.right) / 2,
            w,
            screen.left,
            screen.right,
        );
        let y = centred(
            (anchor.top + anchor.bottom) / 2,
            h,
            screen.top,
            screen.bottom,
        );
        match edge {
            Edge::Bottom => (x, pill.top - h - gap),
            Edge::Top => (x, pill.bottom + gap),
            Edge::Left => (pill.right + gap, y),
            Edge::Right => (pill.left - w - gap, y),
        }
    }

    /// An area of the sheet on the screen.
    pub fn on_screen(&self, area: Area) -> Rect {
        let (x, y) = self.popup.at();
        let px = |dip: f32| (dip * self.place.scale).round() as i32;
        Rect {
            left: x + px(area.x),
            top: y + px(area.y),
            right: x + px(area.right()),
            bottom: y + px(area.bottom()),
        }
    }

    fn spot_at(&self, (x, y): (f32, f32)) -> Option<usize> {
        self.seen.spots.iter().rposition(|s| s.area.contains(x, y))
    }

    /// The part under the pointer on the screen, for what opens next to it.
    pub fn spot(&self) -> Option<Rect> {
        let spot = self.spot_at(self.pointer?)?;
        Some(self.on_screen(self.seen.spots[spot].area))
    }

    /// The text to show for what the pointer rests on, and its place on the screen.
    pub fn tip(&self) -> Option<(String, Rect)> {
        let spot = &self.seen.spots[self.spot_at(self.pointer?)?];
        Some((spot.touch.tip.clone()?, self.on_screen(spot.area)))
    }

    /// The pressed part was held still: it is picked up if it can be.
    pub fn held(&mut self) -> Option<Action> {
        let press = self.press.as_mut().filter(|p| !p.carried)?;
        let action = press.spot.touch.hold.clone()?;
        press.carried = true;
        Some(action)
    }

    pub fn can_hold(&self) -> bool {
        self.press
            .as_ref()
            .is_some_and(|p| p.spot.touch.hold.is_some() && !p.carried)
    }

    pub fn take_raw(&mut self) -> Vec<Raw> {
        std::mem::take(&mut self.raw)
    }

    /// The tray icon of a part, if it is one.
    fn icon_of(&self, spot: Option<usize>) -> Option<(u32, Area)> {
        let spot = &self.seen.spots[spot?];
        Some((spot.touch.raw?, spot.area))
    }

    fn tell(&mut self, icon: Option<(u32, Area)>, mouse: Mouse) {
        self.raw.extend(icon.map(|(number, area)| Raw {
            number,
            area,
            mouse,
        }));
    }

    /// Buttons over a tray icon go to its program. False when there is none.
    fn raw_button(&mut self, id: u32, at: (f32, f32)) -> bool {
        let mouse = match id {
            WM_LBUTTONDOWN => Mouse::Down(Button::Left),
            WM_LBUTTONUP => Mouse::Up(Button::Left),
            WM_RBUTTONDOWN => Mouse::Down(Button::Right),
            WM_RBUTTONUP => Mouse::Up(Button::Right),
            WM_MBUTTONDOWN => Mouse::Down(Button::Middle),
            WM_MBUTTONUP => Mouse::Up(Button::Middle),
            _ => return false,
        };
        let icon = self.icon_of(self.spot_at(at));
        self.tell(icon, mouse);
        icon.is_some()
    }

    /// Answers a message of the flyout's window.
    pub fn on(&mut self, id: u32, w: usize, l: isize) -> Said {
        let low = |v: isize| v as u16 as i16 as f32 / self.place.scale;
        let at = (low(l), low(l >> 16));
        if self.raw_button(id, at) {
            return Said::Nothing;
        }
        match id {
            WM_MOUSEMOVE => return self.moved(at),
            WM_MOUSELEAVE => {
                if let Some(before) = self.pointer.take() {
                    self.tell(self.icon_of(self.spot_at(before)), Mouse::Leave);
                    return Said::Redraw;
                }
            }
            WM_LBUTTONDOWN => {
                self.pointer = Some(at);
                let Some(spot) = self.spot_at(at) else {
                    return Said::Nothing;
                };
                let spot = self.seen.spots[spot].clone();
                unsafe { SetCapture(self.popup.hwnd) };
                let slides = spot.touch.slide.clone();
                self.press = Some(Press {
                    spot,
                    at,
                    carried: false,
                });
                if let Some(slider) = slides {
                    return self.slide(slider, at, false);
                }
            }
            WM_LBUTTONUP => {
                let Some(press) = self.press.take() else {
                    return Said::Nothing;
                };
                self.release();
                if press.carried {
                    return Said::PutDown;
                }
                if let Some(slider) = press.spot.touch.slide {
                    return self.slide(slider, at, true);
                }
                if press.spot.area.contains(at.0, at.1)
                    && let Some(action) = press.spot.touch.click
                {
                    return Said::Act(action);
                }
            }
            WM_CAPTURECHANGED => {
                if self.press.take().is_some_and(|p| p.carried) {
                    return Said::PutDown;
                }
            }
            WM_RBUTTONUP => {
                let spot = self.spot_at(at).map(|s| &self.seen.spots[s]);
                if let Some(action) = spot.and_then(|s| s.touch.menu.clone()) {
                    return Said::Act(action);
                }
            }
            WM_MOUSEWHEEL => {
                let notches = (w >> 16) as u16 as i16 as f32 / WHEEL_DELTA as f32;
                let over = self.pointer.and_then(|p| self.spot_at(p));
                let slider = over.and_then(|s| self.seen.spots[s].touch.slide.clone());
                match slider {
                    Some(slider) if !matches!(slider, Slider::Scroll | Slider::AppVolume(_)) => {
                        return Said::Wheel(slider, notches);
                    }
                    _ => {
                        let wanted = self.scroll - notches * WHEEL_STEP;
                        return self.scroll_to(wanted);
                    }
                }
            }
            WM_KEYDOWN if w == VK_ESCAPE.0 as usize => return Said::Act(Action::CloseFlyout),
            _ => {}
        }
        Said::Nothing
    }

    fn release(&self) {
        unsafe {
            if GetCapture() == self.popup.hwnd
                && let Err(e) = ReleaseCapture()
            {
                log::warn(format!("letting go of the pointer failed: {e}"));
            }
        }
    }

    fn scroll_to(&mut self, wanted: f32) -> Said {
        let wanted = wanted.clamp(0.0, self.most_scroll());
        if wanted == self.scroll {
            return Said::Nothing;
        }
        self.scroll = wanted;
        Said::Redraw
    }

    fn slide(&mut self, slider: Slider, (x, y): (f32, f32), done: bool) -> Said {
        if slider == Slider::Scroll {
            let Some(s) = self.seen.scrolled else {
                return Said::Nothing;
            };
            let way = (y - s.view.y - s.thumb.h / 2.0) / (s.view.h - s.thumb.h).max(1.0);
            return self.scroll_to(way * self.most_scroll());
        }
        let Some(area) = self.press.as_ref().map(|p| p.spot.area).or_else(|| {
            let spots = self.seen.spots.iter();
            let same = |s: &&Spot| s.touch.slide.as_ref() == Some(&slider);
            spots.filter(same).map(|s| s.area).next()
        }) else {
            return Said::Nothing;
        };
        Said::Slide(slider, ((x - area.x) / area.w).clamp(0.0, 1.0), done)
    }

    fn moved(&mut self, at: (f32, f32)) -> Said {
        let before = self.pointer.replace(at).and_then(|p| self.spot_at(p));
        if let Some(press) = &self.press {
            if press.carried {
                return Said::Carry(at.0, at.1 + self.scroll);
            }
            if let Some(slider) = press.spot.touch.slide.clone() {
                return self.slide(slider, at, false);
            }
            let (dx, dy) = (at.0 - press.at.0, at.1 - press.at.1);
            if dx.hypot(dy) > drag_distance() {
                let drag = press.spot.touch.drag.clone();
                // A press that wanders off before it was held is neither a click nor a pick-up.
                if drag.is_some() || press.spot.touch.hold.is_some() {
                    self.press = None;
                    self.release();
                }
                if let Some(action) = drag {
                    return Said::Act(action);
                }
            }
        }
        let now = self.spot_at(at);
        let (was, is) = (self.icon_of(before), self.icon_of(now));
        if was.map(|i| i.0) == is.map(|i| i.0) {
            self.tell(is, Mouse::Move);
        } else {
            self.tell(was, Mouse::Leave);
            self.tell(is, Mouse::Enter);
        }
        if before != now {
            let spot = now.map(|s| &self.seen.spots[s].touch);
            window::set_pointer(spot.map_or(PCWSTR::null(), Touch::pointer));
            return Said::Redraw;
        }
        Said::Nothing
    }
}

/// How far a pressed pointer moves before it drags, in DIP: twice what Windows uses for text, as the dock is
/// clicked in passing.
pub fn drag_distance() -> f32 {
    use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    2.0 * unsafe { GetSystemMetricsForDpi(SM_CXDRAG, 96) } as f32
}

/// Acrylic below the picture, round corners and the shadow of Windows' own flyouts.
fn dress(hwnd: HWND, dark: bool) {
    let set = |attribute: DWMWINDOWATTRIBUTE, value: i32| {
        let pointer = (&raw const value).cast();
        let done = unsafe { DwmSetWindowAttribute(hwnd, attribute, pointer, 4) };
        if let Err(e) = done {
            log::warn(format!("flyout attribute {} failed: {e}", attribute.0));
        }
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark as i32);
    set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW.0);
    set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
    let whole = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    if let Err(e) = unsafe { DwmExtendFrameIntoClientArea(hwnd, &whole) } {
        log::warn(format!("a flyout without its frame: {e}"));
    }
}

/// A live picture of another window, drawn by DWM.
pub struct Thumb(isize);

impl Thumb {
    pub fn new(on: HWND, of: isize) -> Option<Self> {
        unsafe { DwmRegisterThumbnail(on, HWND(of as _)) }
            .inspect_err(|e| log::warn(format!("no live picture of window {of:#x}: {e}")))
            .ok()
            .map(Self)
    }

    /// The window's size in pixels.
    pub fn size(&self) -> Option<(f32, f32)> {
        let size = unsafe { DwmQueryThumbnailSourceSize(self.0) }.ok()?;
        (size.cx > 0 && size.cy > 0).then_some((size.cx as f32, size.cy as f32))
    }

    pub fn place(&self, area: Area, scale: f32) {
        let px = |dip: f32| (dip * scale) as i32;
        let properties = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT {
                left: px(area.x),
                top: px(area.y),
                right: px(area.right()),
                bottom: px(area.bottom()),
            },
            opacity: 255,
            fVisible: true.into(),
            fSourceClientAreaOnly: false.into(),
            ..Default::default()
        };
        if let Err(e) = unsafe { DwmUpdateThumbnailProperties(self.0, &properties) } {
            log::debug(format!("placing a live picture failed: {e}"));
        }
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        if let Err(e) = unsafe { DwmUnregisterThumbnail(self.0) } {
            log::debug(format!("a live picture was already gone: {e}"));
        }
    }
}
