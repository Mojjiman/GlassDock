//! What the settings window looks like: a list of pages on the left, and on the right cards of rows on the same glass
//! as the flyouts. `settings_window` is the window around it and what the mouse and the keyboard do.

use crate::images::Images;
use crate::lens::Rect;
use crate::look::{self, INK, Look, WHITE, argb, fade, from_hsl, hex, lit, rgb};
use crate::pages::{
    self, ACCENTS, Block, Card, Control, Does, Facts, Knob, PAGES, STYLES, Strip, UpdateCard,
};
use crate::paint::{Area, Fill, Image, Page, Painter, Text, Wrap, bold, icons, plain};
use crate::preview::{self, Preview};
use crate::settings::Settings;
use crate::update::Version;
use crate::{apps, log, shell};
use std::cell::{Cell, RefCell};
use std::time::Duration;
use windows::UI::Color;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
use windows::core::Result;

// Lengths are DIP.
pub const SIZE: (f32, f32) = (980.0, 770.0);
pub const LEAST: (f32, f32) = (760.0, 480.0);
/// The strip at the top that moves the window, with Windows' own buttons at its end.
pub const CAPTION: f32 = 60.0;

const NAV_WIDTH: f32 = 212.0;
const NAV_PADDING: f32 = 12.0;
const LOGO: Area = Area::new(20.0, 22.0, 33.0, 33.0);
const LOGO_GAP: f32 = 12.0;
const NAV_TOP: f32 = 76.0;
const NAV_ITEM: f32 = 42.0;
const NAV_GAP: f32 = 2.0;
const NAV_RADIUS: f32 = 11.0;
const NAV_BADGE: f32 = 26.0;
const NAV_BADGE_RADIUS: f32 = 8.0;
const NAV_BADGE_INDENT: f32 = 9.0;
const NAV_TEXT_GAP: f32 = 11.0;
/// Each page's badge, from top to bottom.
const NAV_COLOURS: [(Color, Color); PAGES.len()] = [
    (rgb(0xFF, 0x8A, 0xC2), rgb(0xE0, 0x48, 0x9A)),
    (rgb(0x63, 0xB3, 0xFF), rgb(0x2F, 0x80, 0xF0)),
    (rgb(0xAE, 0x8D, 0xFF), rgb(0x7A, 0x55, 0xEE)),
    (rgb(0x5F, 0xE0, 0xA5), rgb(0x24, 0xAD, 0x72)),
    (rgb(0xFF, 0xC3, 0x5C), rgb(0xF2, 0x93, 0x2A)),
    (rgb(0xA9, 0xB1, 0xC4), rgb(0x73, 0x7C, 0x92)),
    (rgb(0x7D, 0x86, 0x9C), rgb(0x4D, 0x56, 0x6D)),
];

const PAGE_PADDING: f32 = 26.0;
const TITLE_TOP: f32 = 20.0;
const TITLE_SIZE: f32 = 24.0;
/// Pages scroll below this.
const PAGE_TOP: f32 = 66.0;
const PAGE_END: f32 = 26.0;
const SECTION: (f32, f32, f32) = (4.0, 20.0, 8.0);
const SECTION_TEXT: f32 = 13.0;
const SECTION_ALPHA: u8 = 0xB8;
const NOTE: (f32, f32) = (4.0, 12.0);
/// Between two cards without a section between them.
const CARD_GAP: f32 = 10.0;
const CARD_RADIUS: f32 = 14.0;
const ROW_PADDING: (f32, f32) = (16.0, 12.0);
const ROW_LEAST: f32 = 58.0;
const TEXT: f32 = 14.0;
const SMALL: f32 = 12.0;
const TEXT_GAP: f32 = 1.0;
const SMALL_ALPHA: u8 = 0xA4;
/// Between a row's text and its controls, and between two controls.
const CONTROL_GAP: f32 = 16.0;
const KNOB_GAP: f32 = 16.0;
/// With less room than this beside the controls, the text gets the whole width.
const WORDS_LEAST: f32 = 190.0;
const BADGE: f32 = 30.0;
const BADGE_GAP: f32 = 12.0;
/// What has no effect right now.
const OFF_OPACITY: f32 = 0.42;

const HERO: f32 = 136.0;
const HERO_RADIUS: f32 = 16.0;
const HERO_DOCK: f32 = 47.0;
const HERO_ICON: f32 = 30.0;
const HERO_GAP: f32 = 13.0;
const HERO_END: f32 = 18.0;
const HERO_BELOW: f32 = 16.0;
const HERO_ICONS: usize = 8;
/// The one the pointer would be on.
const HERO_HOT: usize = 5;
const HERO_MARK: (f32, f32, f32) = (14.0, 3.0, 3.5);

const STYLE_GAP: f32 = 12.0;
const STYLE_HIGH: f32 = 60.0;
const STYLE_RADIUS: f32 = 12.0;
const STYLE_GLASS: (f32, f32, f32) = (10.0, 22.0, 11.0);
const STYLE_TEXT: f32 = 12.5;
const STYLE_NAME: (f32, f32) = (7.0, 18.0);

const SEGMENT: (f32, f32) = (34.0, 3.0);
const SEGMENT_PADDING: f32 = 14.0;
const SEGMENT_RADIUS: f32 = 10.0;
const SEGMENT_TEXT: f32 = 13.0;
const SWITCH: (f32, f32) = (44.0, 25.0);
const SWITCH_GAP: f32 = 3.0;
const TRACK: (f32, f32) = (190.0, 5.0);
pub const THUMB: f32 = 20.0;
const VALUE: f32 = 42.0;
const DOT: f32 = 23.0;
const DOT_GAP: f32 = 9.0;
const RING: (f32, f32) = (2.0, 2.0);
const RAINBOW: usize = 48;
const STRIP: (f32, f32) = (130.0, 14.0);
const FIELD: (f32, f32) = (92.0, 32.0);
const FIELD_RADIUS: f32 = 9.0;
const BUTTON: (f32, f32) = (32.0, 16.0);
const FOCUS_GAP: f32 = 3.0;

const SCROLL_LANE: f32 = 14.0;
const SCROLL_THUMB: (f32, f32) = (4.0, 6.0);
const SCROLL_LEAST: f32 = 28.0;

// ---- what it looks like ---------------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct Colours {
    pub dark: bool,
    /// From top to bottom. Glass lets Windows' acrylic through.
    back: [Color; 2],
    nav: Color,
    nav_line: Color,
    card: Color,
    card_line: Color,
    line: Color,
    /// Below what is chosen from.
    track: Color,
    chosen: Color,
    ink: Color,
    accent: Color,
}

impl Colours {
    pub fn new(settings: &Settings, glass: bool) -> Self {
        let dark = look::is_dark(settings, "AppsUseLightTheme");
        Self::of(dark, glass, Look::new(settings).accent)
    }

    fn of(dark: bool, glass: bool, accent: Color) -> Self {
        let black = |alpha| argb(alpha, 0, 0, 0);
        let white = |alpha| fade(WHITE, alpha);
        let mut colours = if dark {
            Self {
                dark,
                back: [argb(0x78, 0x2C, 0x36, 0x58), argb(0x88, 0x14, 0x18, 0x28)],
                nav: black(0x2C),
                nav_line: white(0x0D),
                card: white(0x12),
                card_line: white(0x0C),
                line: white(0x12),
                track: black(0x40),
                chosen: white(0x33),
                ink: WHITE,
                accent,
            }
        } else {
            Self {
                dark,
                back: [argb(0x90, 0xFF, 0xFF, 0xFF), argb(0x90, 0xE9, 0xED, 0xF8)],
                nav: white(0x4C),
                nav_line: black(0x0C),
                card: white(0xB4),
                card_line: black(0x0A),
                line: black(0x10),
                track: black(0x10),
                chosen: WHITE,
                ink: INK,
                accent,
            }
        };
        if !glass {
            colours.back = if dark {
                [rgb(0x29, 0x2F, 0x44), rgb(0x1B, 0x1E, 0x2B)]
            } else {
                [rgb(0xF6, 0xF7, 0xFC), rgb(0xE9, 0xEC, 0xF5)]
            };
        }
        colours
    }

    /// What the accent colour fills.
    fn fill(&self, area: Area) -> Fill {
        Fill::down(area, lit(self.accent), self.accent)
    }
}

/// A control, by its row's place on the page and its own in the row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub row: usize,
    pub knob: usize,
}

/// A part that can be used. Controls with several pieces go by the piece as well.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Nav(usize),
    Knob(Place, usize),
    Scroll,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Focus {
    Nav,
    Knob(Place),
}

struct Spot {
    part: Part,
    area: Area,
}

pub struct Press {
    pub part: Part,
    /// The slider's value while it is dragged: the dock's answers come later.
    pub value: Option<f64>,
    /// The colour a strip was at when it was taken: rounded ones would let the other side drift.
    pub colour: Option<Color>,
    /// How far into the scroll bar's thumb it was pressed.
    pub grip: f32,
}

/// Everything the window shows, and what is pressed, pointed at and has the keyboard.
pub struct Board {
    painter: Painter,
    pub settings: Settings,
    pub facts: Facts,
    /// What is being typed as a colour, without its `#`.
    pub typed: Option<String>,
    pub page: usize,
    pub scroll: f32,
    pub pointer: Option<(f32, f32)>,
    pub press: Option<Press>,
    pub focus: Focus,
    /// The last thing used was the keyboard, so it is worth showing where it is.
    pub focus_shown: bool,
    glass: bool,
    colours: Colours,
    /// For checks, instead of the settings' own.
    theme: Option<bool>,
    preview: Preview,
    images: Option<Images>,
    size: (f32, f32),
    spots: Vec<Spot>,
    /// How long the whole page is.
    content: f32,
}

impl Board {
    pub fn new(settings: Settings, update: UpdateCard) -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        let painter = Painter::new()?;
        Ok(Self {
            preview: Preview::new(&painter),
            painter,
            colours: Colours::new(&settings, false),
            settings,
            facts: Facts {
                update,
                ..Facts::default()
            },
            typed: None,
            page: 0,
            scroll: 0.0,
            pointer: None,
            press: None,
            focus: Focus::Nav,
            focus_shown: false,
            glass: false,
            theme: None,
            images: None,
            size: SIZE,
            spots: Vec::new(),
            content: 0.0,
        })
    }

    /// For checks.
    pub fn turn_to(&mut self, page: usize, scroll: f32, dark: bool) {
        self.page = page;
        self.scroll = scroll;
        self.theme = Some(dark);
        self.glass = true;
        self.recolour();
    }

    /// For checks: waits for every picture the page shows.
    pub fn load(&mut self) {
        let screen = |index| unsafe { GetSystemMetrics(index) };
        let monitor = Rect::sized(screen(SM_CXSCREEN), screen(SM_CYSCREEN));
        self.set_wallpapers(preview::wallpapers(monitor));
        self.set_images(Images::new(|| {}));
        if let Err(e) = self.render(SIZE.0 as i32, SIZE.1 as i32, 1.5) {
            log::warn(format!("the settings were not drawn: {e}"));
        }
        while self.images.as_ref().is_some_and(Images::waiting) {
            std::thread::sleep(Duration::from_millis(5));
            self.take_images();
        }
    }

    pub fn set_wallpapers(&mut self, wallpapers: Vec<Image>) {
        self.preview.set(wallpapers);
    }

    pub fn set_images(&mut self, images: Images) {
        self.images = Some(images);
    }

    /// True when icons have come.
    pub fn take_images(&self) -> bool {
        self.images.as_ref().is_some_and(Images::take)
    }

    /// Windows' acrylic is behind the window, or not.
    pub fn set_glass(&mut self, glass: bool) {
        self.glass = glass;
        self.recolour();
    }

    /// After the settings or Windows' colours changed.
    pub fn recolour(&mut self) {
        self.colours = match self.theme {
            Some(dark) => Colours::of(dark, self.glass, Look::new(&self.settings).accent),
            None => Colours::new(&self.settings, self.glass),
        };
    }

    pub fn dark(&self) -> bool {
        self.colours.dark
    }

    pub fn blocks(&self) -> Vec<Block> {
        pages::page(self.page, &self.settings, &self.facts)
    }

    pub fn knob(&self, place: Place) -> Option<Knob> {
        match self.blocks().into_iter().nth(place.row)? {
            Block::Card(card) => card.knobs.into_iter().nth(place.knob),
            _ => None,
        }
    }

    /// The control, if it can be used now.
    pub fn usable(&self, place: Place) -> Option<Control> {
        let knob = self.knob(place).filter(|k| k.on)?;
        (!self.waits(&knob.control)).then_some(knob.control)
    }

    /// Everything on the page that can be used, from top to bottom.
    pub fn places(&self) -> Vec<Place> {
        let mut places = Vec::new();
        for (row, block) in self.blocks().iter().enumerate() {
            let Block::Card(card) = block else { continue };
            for (knob, k) in card.knobs.iter().enumerate() {
                if k.on && !self.waits(&k.control) {
                    places.push(Place { row, knob });
                }
            }
        }
        places
    }

    /// How high the window has to be to show the whole page that was drawn last.
    pub fn length(&self) -> f32 {
        PAGE_TOP + self.content
    }

    pub fn content(&self) -> f32 {
        self.content
    }

    pub fn view(&self) -> Area {
        let (width, height) = self.size;
        Area::new(NAV_WIDTH, PAGE_TOP, width - NAV_WIDTH, height - PAGE_TOP)
    }

    pub fn most_scroll(&self) -> f32 {
        (self.content - self.view().h).max(0.0)
    }

    pub fn part_at(&self, (x, y): (f32, f32)) -> Option<(Part, Area)> {
        let seen = self.view().contains(x, y);
        let at = |s: &&Spot| s.area.contains(x, y) && (seen || matches!(s.part, Part::Nav(_)));
        let spot = self.spots.iter().rev().find(at)?;
        Some((spot.part, spot.area))
    }

    pub fn area_of(&self, part: Part) -> Option<Area> {
        let spot = self.spots.iter().find(|s| s.part == part)?;
        Some(spot.area)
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
        let [top, bottom] = self.colours.back;
        page.fill(whole, 0.0, Fill::down(whole, top, bottom))?;
        self.paint_nav(page, drawing)?;

        let x = NAV_WIDTH + PAGE_PADDING;
        let title = page.painter.line(PAGES[self.page].0, bold(TITLE_SIZE))?;
        page.text(&title, x, TITLE_TOP, self.colours.ink)?;
        let view = self.view();
        let column = Area::new(x, view.y - self.scroll, view.w - 2.0 * PAGE_PADDING, 0.0);
        // Rings around what is chosen reach over the column's edges.
        page.inside(view, (0.0, 0.0), || self.paint_page(page, drawing, column))?;
        self.paint_scroll(page, drawing)
    }

    fn paint_nav(&self, page: &Page, drawing: &Drawing) -> Result<()> {
        let c = &self.colours;
        let height = self.size.1 + 1.0;
        page.fill(Area::new(0.0, 0.0, NAV_WIDTH, height), 0.0, c.nav)?;
        page.fill(Area::new(NAV_WIDTH, 0.0, 1.0, height), 0.0, c.nav_line)?;

        if let Some(images) = &self.images
            && let Some(logo) = images.get(&shell::logo(), LOGO.w * page.scale)
        {
            page.image(&logo, LOGO, 1.0)?;
        }
        let x = LOGO.right() + LOGO_GAP;
        let name = page.painter.line("GlassDock", bold(15.0))?;
        let version = Version::current().to_string();
        let version = page.painter.line(&version, plain(SMALL))?;
        let y = LOGO.y + (LOGO.h - name.height - version.height) / 2.0;
        page.text(&name, x, y, c.ink)?;
        page.text(&version, x, y + name.height, self.ink(SMALL_ALPHA))?;

        for (i, (name, glyph)) in PAGES.iter().enumerate() {
            let y = NAV_TOP + i as f32 * (NAV_ITEM + NAV_GAP);
            let area = Area::new(NAV_PADDING, y, NAV_WIDTH - 2.0 * NAV_PADDING, NAV_ITEM);
            drawing.spot(Part::Nav(i), area);
            let chosen = i == self.page;
            if chosen && !c.dark {
                page.fill(area, NAV_RADIUS, fade(WHITE, 0xC0))?;
            } else if chosen || self.hot(area) {
                let plate = if chosen { 0x24 } else { 0x10 };
                page.fill(area, NAV_RADIUS, self.ink(plate))?;
            }
            let x = area.x + NAV_BADGE_INDENT;
            let badge = Area::new(x, area.y, NAV_BADGE, area.h).middle(NAV_BADGE, NAV_BADGE);
            let (top, bottom) = NAV_COLOURS[i];
            page.fill(badge, NAV_BADGE_RADIUS, Fill::down(badge, top, bottom))?;
            page.centred(glyph, icons(14.0), badge, WHITE)?;
            let font = if chosen { bold(TEXT) } else { plain(TEXT) };
            let name = page.painter.line(name, font)?;
            let y = area.y + (area.h - name.height) / 2.0;
            page.text(&name, badge.right() + NAV_TEXT_GAP, y, c.ink)?;
            if chosen && self.focus == Focus::Nav {
                self.paint_focus(page, area.inset(FOCUS_GAP), NAV_RADIUS - FOCUS_GAP)?;
            }
        }
        Ok(())
    }

    /// Around what has the keyboard.
    fn paint_focus(&self, page: &Page, area: Area, radius: f32) -> Result<()> {
        if !self.focus_shown {
            return Ok(());
        }
        let ring = area.inset(-FOCUS_GAP);
        page.outline(ring, radius + FOCUS_GAP, 2.0, self.colours.ink)
    }

    fn paint_scroll(&self, page: &Page, drawing: &Drawing) -> Result<()> {
        let Some(thumb) = self.thumb(drawing.content.get()) else {
            return Ok(());
        };
        let view = self.view();
        let lane = Area::new(thumb.x, view.y, SCROLL_LANE, view.h);
        drawing.spot(Part::Scroll, lane);
        let pressed = self.press.as_ref().is_some_and(|p| p.part == Part::Scroll);
        let hot = pressed || self.hot(lane);
        let wide = if hot { SCROLL_THUMB.1 } else { SCROLL_THUMB.0 };
        let alpha = if hot { 0x90 } else { 0x50 };
        page.fill(thumb.middle(wide, thumb.h), wide / 2.0, self.ink(alpha))
    }

    /// The scroll bar's thumb for a page this long; none when everything fits.
    pub fn thumb(&self, content: f32) -> Option<Area> {
        let view = self.view();
        if content <= view.h {
            return None;
        }
        let long = (view.h * view.h / content).max(SCROLL_LEAST);
        let way = self.scroll / (content - view.h) * (view.h - long);
        let x = view.right() - SCROLL_LANE;
        Some(Area::new(x, view.y + way, SCROLL_LANE, long))
    }

    // ---- a page -------------------------------------------------------------------------------------

    /// `column` has the page's corner and width.
    fn paint_page(&self, page: &Page, drawing: &Drawing, column: Area) -> Result<()> {
        let blocks = self.blocks();
        let mut y = column.y;
        let mut rows: Vec<Row> = Vec::new();
        for (place, block) in blocks.iter().enumerate() {
            let at = Area { y, ..column };
            match block {
                Block::Card(card) if matches!(card.knobs[0].control, Control::Styles(_)) => {
                    y += self.paint_styles(page, drawing, place, card, at)?;
                }
                Block::Card(card) => {
                    if rows.is_empty()
                        && place > 0
                        && !matches!(blocks[place - 1], Block::Section(_))
                    {
                        y += CARD_GAP;
                    }
                    let row = self.lay_row(page.painter, place, card, Area { y, ..column })?;
                    y = row.area.bottom();
                    rows.push(row);
                }
                _ => {}
            }
            if !matches!(blocks.get(place + 1), Some(Block::Card(_))) {
                self.paint_rows(page, drawing, &std::mem::take(&mut rows))?;
            }
            let at = Area { y, ..column };
            match block {
                Block::Section(name) => {
                    let (left, above, below) = SECTION;
                    let above = if place == 0 { 0.0 } else { above };
                    let text = page.painter.line(name, bold(SECTION_TEXT))?;
                    page.text(&text, at.x + left, y + above, self.ink(SECTION_ALPHA))?;
                    y += above + text.height + below;
                }
                Block::Note(note) => {
                    let (side, above) = NOTE;
                    let most = at.w - 2.0 * side;
                    let text = page.painter.text(note, plain(SMALL), most, Wrap::Lines)?;
                    page.text(&text, at.x + side, y + above, self.ink(SMALL_ALPHA))?;
                    y += above + text.height;
                }
                Block::Preview => {
                    self.paint_hero(page, Area { h: HERO, ..at })?;
                    y += HERO;
                }
                Block::Card(_) => {}
            }
        }
        drawing.content.set(y - column.y + PAGE_END);
        Ok(())
    }

    /// Where everything of a row is.
    fn lay_row<'a>(
        &self,
        painter: &Painter,
        place: usize,
        card: &'a Card,
        at: Area,
    ) -> Result<Row<'a>> {
        let (side, above) = ROW_PADDING;
        let badge = card.glyph.map_or(0.0, |_| BADGE + BADGE_GAP);
        let sizes: Result<Vec<_>> = card
            .knobs
            .iter()
            .map(|k| knob_size(painter, &k.control))
            .collect();
        let sizes = sizes?;
        let gaps = (sizes.len() - 1) as f32 * KNOB_GAP;
        let wide = sizes.iter().map(|s| s.0).sum::<f32>() + gaps;
        let high = sizes.iter().map(|s| s.1).fold(0.0, f32::max);
        let room = at.w - 2.0 * side - badge;
        let beside = room - CONTROL_GAP - wide;
        let stacked = beside < WORDS_LEAST;
        let most = if stacked { room } else { beside };

        let title = painter.text(card.title, plain(TEXT), most, Wrap::Lines)?;
        let text = match card.text.as_str() {
            "" => None,
            text => Some(painter.text(text, plain(SMALL), most, Wrap::Lines)?),
        };
        let words = title.height + text.as_ref().map_or(0.0, |t| TEXT_GAP + t.height);
        let inner = if stacked {
            words + above + high
        } else {
            words.max(high)
        };
        let area = Area {
            h: (inner + 2.0 * above).max(ROW_LEAST),
            ..at
        };
        let top = area.y + (area.h - inner) / 2.0;
        let words_y = if stacked {
            top
        } else {
            area.y + (area.h - words) / 2.0
        };
        let line = if stacked {
            Area::new(area.x, top + inner - high, area.w, high)
        } else {
            area
        };
        let mut x = area.right() - side - wide;
        let mut knobs = Vec::new();
        for (w, h) in sizes {
            knobs.push(Area::new(x, line.y, w, line.h).middle(w, h));
            x += w + KNOB_GAP;
        }
        Ok(Row {
            place,
            card,
            title,
            text,
            words: (area.x + side + badge, words_y),
            knobs,
            area,
        })
    }

    /// A card with these rows.
    fn paint_rows(&self, page: &Page, drawing: &Drawing, rows: &[Row]) -> Result<()> {
        let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
            return Ok(());
        };
        let c = &self.colours;
        let plate = Area {
            h: last.area.bottom() - first.area.y,
            ..first.area
        };
        page.fill(plate, CARD_RADIUS, c.card)?;
        page.outline(plate, CARD_RADIUS, 1.0, c.card_line)?;
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                let x = row.words.0;
                let line = Area::new(x, row.area.y, row.area.right() - x, 1.0);
                page.fill(line, 0.0, c.line)?;
            }
            self.paint_row(page, drawing, row)?;
        }
        Ok(())
    }

    fn paint_row(&self, page: &Page, drawing: &Drawing, row: &Row) -> Result<()> {
        let card = row.card;
        let knob = |knob: usize| Place {
            row: row.place,
            knob,
        };
        // What cannot be seen needs no drawing, but the keyboard can still get there.
        let view = self.view();
        if row.area.bottom() < view.y || row.area.y > view.bottom() {
            for (i, k) in card.knobs.iter().enumerate() {
                if k.on && !self.waits(&k.control) {
                    drawing.spot(Part::Knob(knob(i), 0), row.knobs[i]);
                }
            }
            return Ok(());
        }
        let words = || {
            let (x, mut y) = row.words;
            if let Some(glyph) = card.glyph {
                let side = row.area.x + ROW_PADDING.0;
                let badge = Area::new(side, row.area.y, BADGE, row.area.h).middle(BADGE, BADGE);
                page.fill(badge, NAV_BADGE_RADIUS, self.ink(0x1A))?;
                page.centred(glyph, icons(15.0), badge, self.colours.ink)?;
            }
            page.text(&row.title, x, y, self.colours.ink)?;
            y += row.title.height + TEXT_GAP;
            match &row.text {
                Some(text) => page.text(text, x, y, self.ink(SMALL_ALPHA)),
                None => Ok(()),
            }
        };
        if card.on() {
            words()?;
        } else {
            page.faded(row.area, OFF_OPACITY, words)?;
        }
        for (i, k) in card.knobs.iter().enumerate() {
            let area = row.knobs[i];
            let draw = || self.paint_knob(page, drawing, knob(i), k, area);
            if k.on {
                draw()?;
            } else {
                page.faded(area, OFF_OPACITY, draw)?;
            }
        }
        Ok(())
    }

    /// A button that waits for its work to end.
    fn waits(&self, control: &Control) -> bool {
        match control {
            Control::Button(_, Does::Update) => self.facts.update.busy,
            Control::Button(_, Does::Report) => self.facts.reporting,
            _ => false,
        }
    }

    // ---- the dock in small --------------------------------------------------------------------------

    fn paint_hero(&self, page: &Page, area: Area) -> Result<()> {
        if area.bottom() < self.view().y {
            return Ok(());
        }
        let look = Look::new(&self.settings);
        let grown = |i: usize| {
            let most = if self.settings.magnify {
                self.settings.magnified as f32
            } else {
                1.0
            };
            let near = match i.abs_diff(HERO_HOT) {
                0 => 1.0,
                1 => 0.5,
                _ => 0.0,
            };
            HERO_ICON * (1.0 + (most - 1.0) * near)
        };
        let pins = &self.settings.pins;
        let count = pins.len().min(HERO_ICONS);
        let icons_wide: f32 = (0..count).map(grown).sum();
        let gaps = count.saturating_sub(1) as f32 * HERO_GAP;
        let wide = (icons_wide + gaps + 2.0 * HERO_END).max(3.0 * HERO_DOCK);
        let dock = Area::new(
            area.x + (area.w - wide) / 2.0,
            area.bottom() - HERO_BELOW - HERO_DOCK,
            wide,
            HERO_DOCK,
        );
        page.rounded(area, HERO_RADIUS, || {
            self.preview.paint(page, area, dock, &look)?;
            let Some(images) = &self.images else {
                return Ok(());
            };
            let mut x = dock.x + HERO_END;
            let foot = dock.bottom() - (HERO_DOCK - HERO_ICON) / 2.0;
            for (i, pin) in pins.iter().take(count).enumerate() {
                let side = grown(i);
                let icon = Area::new(x, foot - side, side, side);
                if let Some(image) = images.get(&apps::pin_picture(pin), side * page.scale) {
                    page.image(&image, icon, 1.0)?;
                }
                if i == HERO_HOT && self.settings.show_indicator {
                    let (w, h, up) = HERO_MARK;
                    let y = dock.bottom() - up - h;
                    let mark = Area::new(x + (side - w) / 2.0, y, w, h);
                    page.fill(mark, h / 2.0, look.active)?;
                }
                x += side + HERO_GAP;
            }
            Ok(())
        })
    }

    /// How tall the row of pictures is. `at` has its corner and width.
    fn paint_styles(
        &self,
        page: &Page,
        drawing: &Drawing,
        row: usize,
        card: &Card,
        at: Area,
    ) -> Result<f32> {
        let Control::Styles(now) = &card.knobs[0].control else {
            return Ok(0.0);
        };
        let count = STYLES.len() as f32;
        let wide = (at.w - (count - 1.0) * STYLE_GAP) / count;
        let (name_gap, name_high) = STYLE_NAME;
        let place = Place { row, knob: 0 };
        for (i, (style, name)) in STYLES.iter().enumerate() {
            let x = at.x + i as f32 * (wide + STYLE_GAP);
            let whole = Area::new(x, at.y, wide, STYLE_HIGH + name_gap + name_high);
            drawing.spot(Part::Knob(place, i), whole);
            if whole.bottom() < self.view().y {
                continue;
            }
            let thumb = Area {
                h: STYLE_HIGH,
                ..whole
            };
            let settings = Settings {
                style: (*style).into(),
                ..self.settings.clone()
            };
            let look = Look::new(&settings);
            let (side, high, below) = STYLE_GLASS;
            let y = thumb.bottom() - below - high;
            let glass = Area::new(x + side, y, wide - 2.0 * side, high);
            page.rounded(thumb, STYLE_RADIUS, || {
                self.preview.paint(page, thumb, glass, &look)
            })?;
            let chosen = style == now;
            if chosen {
                let ring = thumb.inset(-4.5);
                page.outline(ring, STYLE_RADIUS + 4.5, 2.5, self.colours.accent)?;
            } else if self.hot(whole) {
                page.outline(thumb, STYLE_RADIUS, 2.0, self.ink(0x80))?;
            }
            if chosen && self.focus == Focus::Knob(place) {
                self.paint_focus(page, thumb.inset(-5.0), STYLE_RADIUS + 5.0)?;
            }
            let font = if chosen {
                bold(STYLE_TEXT)
            } else {
                plain(STYLE_TEXT)
            };
            let text = Area::new(x, thumb.bottom() + name_gap, wide, name_high);
            page.centred(name, font, text, self.ink(if chosen { 0xFF } else { 0xD8 }))?;
        }
        Ok(STYLE_HIGH + name_gap + name_high)
    }

    // ---- controls -----------------------------------------------------------------------------------

    fn paint_knob(
        &self,
        page: &Page,
        drawing: &Drawing,
        place: Place,
        knob: &Knob,
        area: Area,
    ) -> Result<()> {
        let c = &self.colours;
        let waits = self.waits(&knob.control);
        let usable = knob.on && !waits;
        // Says whether the pointer is on a piece, which can be used from now on.
        let piece = |piece: usize, area: Area| {
            if usable {
                drawing.spot(Part::Knob(place, piece), area);
            }
            usable && self.hot(area)
        };
        let held = self.press.as_ref();
        let held = held.filter(|p| p.part == Part::Knob(place, 0));
        let mut round = area.h / 2.0;
        match &knob.control {
            Control::Choice(_, now, all) => {
                let (high, gap) = SEGMENT;
                round = SEGMENT_RADIUS;
                page.fill(area, round, c.track)?;
                let mut x = area.x + gap;
                for (i, (value, name)) in all.iter().enumerate() {
                    let wide = segment(page.painter, name)?;
                    let part = Area::new(x, area.y + gap, wide, high - 2.0 * gap);
                    let hot = piece(i, part);
                    let chosen = value == now;
                    if chosen {
                        page.fill(part, round - 2.0, c.chosen)?;
                    } else if hot {
                        page.fill(part, round - 2.0, self.ink(0x12))?;
                    }
                    let font = if chosen {
                        bold(SEGMENT_TEXT)
                    } else {
                        plain(SEGMENT_TEXT)
                    };
                    page.centred(name, font, part, c.ink)?;
                    x += wide;
                }
            }
            Control::Switch(_, on) | Control::Widget(_, on) => {
                let hot = piece(0, area);
                if *on {
                    page.fill(area, round, c.fill(area))?;
                } else {
                    page.fill(area, round, self.ink(if hot { 0x40 } else { 0x2E }))?;
                }
                let side = area.h - 2.0 * SWITCH_GAP;
                let x = if *on {
                    area.right() - SWITCH_GAP - side
                } else {
                    area.x + SWITCH_GAP
                };
                let thumb = Area::new(x, area.y + SWITCH_GAP, side, side);
                page.fill(thumb, side / 2.0, WHITE)?;
            }
            Control::Number {
                value, range, step, ..
            } => {
                let value = held.and_then(|p| p.value).unwrap_or(*value);
                let text = Control::written(value, *step);
                let text = page.painter.line(&text, plain(SMALL).digits())?;
                let track = Area {
                    x: area.right() - TRACK.0,
                    w: TRACK.0,
                    ..area
                };
                let y = area.y + (area.h - text.height) / 2.0;
                page.text(&text, track.x - 12.0 - text.width, y, self.ink(0xC8))?;
                let hot = piece(0, track);
                let line = track.middle(TRACK.0, TRACK.1);
                page.fill(line, TRACK.1 / 2.0, self.ink(0x38))?;
                let share = (value - range.0) / (range.1 - range.0);
                let way = share.clamp(0.0, 1.0) as f32 * (track.w - THUMB);
                let part = Area {
                    w: way + THUMB / 2.0,
                    ..line
                };
                page.fill(part, TRACK.1 / 2.0, c.accent)?;
                let middle = track.x + way + THUMB / 2.0;
                self.paint_thumb(page, middle, track, hot || held.is_some(), WHITE)?;
                if self.focus == Focus::Knob(place) {
                    return self.paint_focus(page, track, round);
                }
                return Ok(());
            }
            Control::Accents(chosen) => {
                for i in 0..ACCENTS.len() + 2 {
                    let x = area.x + i as f32 * (DOT + DOT_GAP);
                    let dot = Area::new(x, area.y, DOT, area.h).middle(DOT, DOT);
                    let hot = piece(i, dot.inset(-DOT_GAP / 2.0));
                    let (gap, thick) = RING;
                    if i == *chosen {
                        let ring = dot.inset(-gap - thick);
                        page.outline(ring, ring.h / 2.0, thick, c.ink)?;
                    } else if hot {
                        let ring = dot.inset(-gap - 1.0);
                        page.outline(ring, ring.h / 2.0, 1.0, self.ink(0x90))?;
                    }
                    let preset = i.checked_sub(1).and_then(|i| ACCENTS.get(i));
                    match preset.and_then(|hex| look::parse_colour(hex)) {
                        Some(colour) => page.fill(dot, DOT / 2.0, colour)?,
                        None if i == 0 => page.fill(dot, DOT / 2.0, look::windows_accent())?,
                        None => rainbow(page, dot)?,
                    }
                }
                round = DOT / 2.0;
            }
            Control::Strip(strip, colour) => {
                let colour = held.and_then(|p| p.colour).unwrap_or(*colour);
                let share = held.and_then(|p| p.value).map(|v| v as f32);
                let share = share.unwrap_or(strip.share(colour));
                let hot = piece(0, area);
                let line = area.middle(STRIP.0, STRIP.1);
                paint_strip(page, line, *strip, colour)?;
                let middle = area.x + THUMB / 2.0 + share * (area.w - THUMB);
                let shown = strip.at(colour, share);
                self.paint_thumb(page, middle, area, hot || held.is_some(), shown)?;
            }
            Control::Hex(colour) => {
                piece(0, area);
                round = FIELD_RADIUS;
                let here = self.focus == Focus::Knob(place);
                page.fill(area, round, c.track)?;
                let line = if here { c.accent } else { self.ink(0x28) };
                page.outline(area, round, if here { 1.5 } else { 1.0 }, line)?;
                let shown = match &self.typed {
                    Some(typed) => format!("#{typed}"),
                    None => hex(*colour),
                };
                let text = page.painter.line(&shown, plain(SEGMENT_TEXT).digits())?;
                let at = area.middle(text.width, text.height);
                page.text(&text, at.x, at.y, c.ink)?;
                if self.typed.is_some() {
                    let caret = Area::new(at.right() + 1.0, at.y + 1.0, 1.5, at.h - 2.0);
                    page.fill(caret, 0.0, c.accent)?;
                }
                return Ok(());
            }
            Control::Button(name, _) => {
                let hot = piece(0, area);
                page.fill(area, round, self.ink(if hot { 0x34 } else { 0x20 }))?;
                let ink = self.ink(if waits { 0x5C } else { 0xFF });
                page.centred(name, bold(SEGMENT_TEXT), area, ink)?;
            }
            // Drawn as a row of pictures of its own.
            Control::Styles(_) => {}
        }
        if self.focus == Focus::Knob(place) {
            self.paint_focus(page, area, round)?;
        }
        Ok(())
    }

    /// The white knob of a slider; one that is hot grows a little.
    fn paint_thumb(
        &self,
        page: &Page,
        middle: f32,
        track: Area,
        hot: bool,
        fill: Color,
    ) -> Result<()> {
        let side = if hot { THUMB } else { THUMB - 2.0 };
        let room = Area::new(middle - THUMB / 2.0, track.y, THUMB, track.h);
        let thumb = room.middle(side, side);
        let shade = thumb.inset(-1.0);
        page.fill(shade, shade.h / 2.0, argb(0x38, 0, 0, 0))?;
        page.fill(thumb, side / 2.0, WHITE)?;
        if fill != WHITE {
            let inner = thumb.inset(3.0);
            page.fill(inner, inner.h / 2.0, fill)?;
        }
        Ok(())
    }
}

/// A row of a card, with its place on the page.
struct Row<'a> {
    place: usize,
    card: &'a Card,
    title: Text,
    text: Option<Text>,
    /// Where the title starts.
    words: (f32, f32),
    knobs: Vec<Area>,
    area: Area,
}

/// What drawing found out.
#[derive(Default)]
struct Drawing {
    spots: RefCell<Vec<Spot>>,
    content: Cell<f32>,
}

impl Drawing {
    fn spot(&self, part: Part, area: Area) {
        self.spots.borrow_mut().push(Spot { part, area });
    }
}

/// How wide one of several names to choose from is. Bold ones are wider, and choosing must not move the others.
fn segment(painter: &Painter, name: &str) -> Result<f32> {
    let text = painter.line(name, bold(SEGMENT_TEXT))?.width;
    Ok((text + 2.0 * SEGMENT_PADDING).ceil())
}

fn knob_size(painter: &Painter, control: &Control) -> Result<(f32, f32)> {
    Ok(match control {
        Control::Choice(_, _, all) => {
            let (high, gap) = SEGMENT;
            let names: Result<Vec<_>> = all.iter().map(|(_, n)| segment(painter, n)).collect();
            (names?.iter().sum::<f32>() + 2.0 * gap, high)
        }
        Control::Switch(..) | Control::Widget(..) => SWITCH,
        Control::Number { .. } => (VALUE + TRACK.0, 28.0),
        Control::Accents(_) => {
            let count = (ACCENTS.len() + 2) as f32;
            (count * (DOT + DOT_GAP) - DOT_GAP, 32.0)
        }
        Control::Strip(..) => (STRIP.0, 28.0),
        Control::Hex(_) => FIELD,
        Control::Button(name, _) => {
            let (high, side) = BUTTON;
            let text = painter.line(name, bold(SEGMENT_TEXT))?.width;
            ((text + 2.0 * side).ceil(), high)
        }
        Control::Styles(_) => (0.0, 0.0),
    })
}

/// All hues in a round.
fn rainbow(page: &Page, dot: Area) -> Result<()> {
    let (cx, cy) = (dot.x + dot.w / 2.0, dot.y + dot.h / 2.0);
    let corner = |i: f32| {
        let angle = i / RAINBOW as f32 * std::f32::consts::TAU;
        (cx + dot.w * angle.sin(), cy - dot.h * angle.cos())
    };
    page.rounded(dot, dot.w / 2.0, || {
        for i in 0..RAINBOW {
            // Over the next one, so that nothing shines through between them.
            let at = i as f32;
            let slice = [(cx, cy), corner(at), corner(at + 1.5)];
            page.polygon(&slice, from_hsl([at / RAINBOW as f32, 0.9, 0.62]))?;
        }
        Ok(())
    })
}

fn paint_strip(page: &Page, line: Area, strip: Strip, colour: Color) -> Result<()> {
    let steps = match strip {
        Strip::Hue => 12,
        Strip::Light => 4,
    };
    let at = |step: i32| {
        let share = step as f32 / steps as f32;
        match strip {
            Strip::Hue => from_hsl([share, 0.85, 0.58]),
            Strip::Light => strip.at(colour, share),
        }
    };
    page.rounded(line, line.h / 2.0, || {
        let wide = line.w / steps as f32;
        for step in 0..steps {
            let x = line.x + step as f32 * wide;
            let part = Area::new(x, line.y, wide + 0.5, line.h);
            let way = [(x, 0.0), (x + wide, 0.0)];
            page.fill(part, 0.0, Fill::Blend([at(step), at(step + 1)], way))?;
        }
        Ok(())
    })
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
            board.render(980, 6000, 1.0).unwrap();
            assert!(board.length() < 6000.0);
            for (row, block) in board.blocks().iter().enumerate() {
                let Block::Card(card) = block else { continue };
                for (knob, k) in card.knobs.iter().enumerate() {
                    let part = Part::Knob(Place { row, knob }, 0);
                    assert_eq!(board.area_of(part).is_some(), k.on, "{}", card.title);
                }
            }
        }
    }

    #[test]
    fn controls_stay_on_their_page_in_the_smallest_window() {
        let json = r##"{ "appearance": { "accentColor": "#123456" } }"##;
        let mut board = board(json);
        let (w, h) = (LEAST.0 as i32, LEAST.1 as i32);
        for page in 0..PAGES.len() {
            board.turn_to(page, 0.0, true);
            board.render(w, h, 1.0).unwrap();
            let view = board.view();
            for spot in &board.spots {
                if let Part::Knob(place, _) = spot.part {
                    let inside = spot.area.x >= view.x && spot.area.right() <= view.right();
                    assert!(inside, "page {page}, {place:?}");
                }
            }
        }
    }

    #[test]
    fn a_page_scrolls_no_further_than_its_end() {
        let mut board = board("{}");
        board.turn_to(1, 99_999.0, true);
        board.render(980, 600, 1.0).unwrap();
        assert!(board.scroll > 0.0 && (board.scroll - board.length() + 600.0).abs() < 0.1);
        let thumb = board.thumb(board.content()).unwrap();
        assert!((thumb.bottom() - 600.0).abs() < 0.1);
        board.turn_to(2, 50.0, true);
        board.render(980, 6000, 1.0).unwrap();
        assert_eq!(board.scroll, 0.0);
    }

    #[test]
    fn nothing_below_the_caption_is_hit_through_it() {
        let mut board = board("{}");
        board.turn_to(1, 99_999.0, true);
        board.render(980, 600, 1.0).unwrap();
        let hidden = board.spots.iter().find(|s| s.area.bottom() < PAGE_TOP);
        let spot = hidden.expect("something scrolled out");
        let middle = (
            spot.area.x + spot.area.w / 2.0,
            spot.area.y + spot.area.h / 2.0,
        );
        assert_eq!(board.part_at(middle), None);
    }
}
