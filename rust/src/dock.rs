//! The dock on the screen: what its row holds, where the pill lies, which pictures are ready and what the pointer
//! is over. What a click does is up to `app`.

use crate::apps::Item;
use crate::band::Band;
use crate::canvas::{self, Canvas};
use crate::flyout::{Flyout, Place};
use crate::images::Images;
use crate::label::Label;
use crate::lens::{Lens, Rect};
use crate::log;
use crate::look::Look;
use crate::media::Command;
use crate::metrics::{Edge, Magnifier, Metrics, Part, Row, Slot};
use crate::paint::{Area, Painter};
use crate::popup::{Popup, attach};
use crate::scene::{BADGE_SIZE, LENS_FADE_MS, Scene, State};
use crate::settings::Settings;
use crate::shell::{IconLoader, Picture, from_icon};
use crate::tiles::System;
use crate::update::Version;
use crate::wallpaper;
use crate::widgets::{self, Readings, Widget};
use crate::window::{self, CLICK_THROUGH, ICONS_READY, PICTURE, Role, WIDGET_IMAGES};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
use windows::UI::Composition::Compositor;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// A row that is too long shrinks in such steps, so that one more window does not redraw every picture.
const FIT_STEP: f32 = 0.05;
const FIT_LEAST: f32 = 0.25;
/// The update button has no tile in the settings.
pub const UPDATE_KEY: &str = "update";
/// A hidden dock lies this much (DIP) farther than just beyond the screen.
const AWAY_DIP: f32 = 12.0;
const SLIDE_MS: u32 = 180;

/// A picture on its way, ready, or without any source that works.
enum Progress {
    Asked,
    Ready(canvas::Picture),
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// Its place in the list of apps.
    App(usize),
    System(System),
    Widget(Widget),
    Divider,
}

/// One thing in the dock's row.
#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// The tile's id in the settings, or the app's key.
    pub key: String,
    pub kind: Kind,
    pub label: String,
    pub part: Part,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Nothing,
    /// The pill, but none of its tiles.
    Glass,
    Tile(usize),
}

/// Whether the dock can be seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Presence {
    Shown,
    /// Off the edge until the pointer comes for it.
    Slid,
    /// A full-screen program has the screen.
    Gone,
}

/// Which part of the screen the dock takes as its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ground {
    Screen,
    /// Beside the bars that are already there: for trying it next to another dock.
    WorkArea,
}

/// The screen with the dock, in its physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub monitor: HMONITOR,
    pub whole: Rect,
    /// The part the dock may lie in.
    ground: Rect,
    pub scale: f32,
}

impl Screen {
    fn primary(ground: Ground) -> Result<Self> {
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            GetMonitorInfoW(monitor, &mut info).ok()?;
            let (mut x, mut y) = (0, 0);
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y)?;
            let whole = Rect::from(info.rcMonitor);
            Ok(Self {
                monitor,
                whole,
                ground: match ground {
                    Ground::Screen => whole,
                    Ground::WorkArea => info.rcWork.into(),
                },
                scale: x as f32 / 96.0,
            })
        }
    }
}

/// The screen, the strip on it, the corners' radius and the screen's scale.
type LensPlace = (Rect, Rect, f32, f32);

pub struct Dock {
    compositor: Compositor,
    painter: Painter,
    canvas: Canvas,
    view: HWND,
    /// Invisible, over the pill; takes the pointer.
    pub input: HWND,
    target: DesktopWindowTarget,
    label: Label,
    ground: Ground,
    pub screen: Screen,
    /// The screen's scale, less when the row would otherwise not fit.
    scale: f32,
    pub look: Look,
    pub metrics: Metrics,
    pub scene: Scene,
    magnifier: Magnifier,
    icons: IconLoader,
    pictures: HashMap<Picture, Progress>,
    /// Programs' badges, by the icon they were made from.
    badges: HashMap<isize, canvas::Picture>,
    pub elements: Vec<Element>,
    /// What the widgets show.
    pub readings: Readings,
    /// There is a newer version to offer.
    pub update: Option<Version>,
    pub row: Row,
    /// The strip of screen the pill can ever cover; the scene's coordinates start at its corner.
    strip: Rect,
    /// What the lens was made for and the lens, as reading the wallpaper takes longer than all the rest.
    lens: Option<(LensPlace, Rc<Lens>)>,
    /// The resting pill, in the band.
    rest: Rect,
    /// Added to every window's place: measuring happens where nobody sees it.
    aside: i32,
    /// The tile under the pointer.
    hover: Option<usize>,
    /// The tile the keyboard is on; the pointer moves nothing meanwhile.
    focus: Option<usize>,
    /// No label and no magnification: something is dragged or a flyout is open.
    still: bool,
    /// Still, but the tile under the pointer is lit.
    unfolded: bool,
    input_at: Rect,
    labels: bool,
    pub animations: bool,
    pub presence: Presence,
    /// The dock can slide off its edge, so its window reaches that far.
    slides: bool,
    /// Nothing but the wallpaper lies behind the dock, so the lens can show.
    clear: bool,
    /// The lens has faded in and hides the live backdrop.
    solid: bool,
    band: Option<Band>,
}

impl Dock {
    pub fn new(
        compositor: &Compositor,
        painter: &Painter,
        host: HWND,
        settings: &Settings,
        ground: Ground,
        hardware: bool,
    ) -> Result<Self> {
        let screen = Screen::primary(ground)?;
        let canvas = Canvas::new(compositor, hardware)?;
        let view = window::create(Role::View, "GlassDock", PICTURE | CLICK_THROUGH, None)?;
        let input = window::create(Role::Input, "GlassDock Input", PICTURE, Some(view))?;
        let label = Label::new(compositor, &canvas, input)?;
        window::use_backdrop(view);
        let (look, metrics) = (Look::new(settings), settings.metrics);
        let scene = Scene::new(compositor, canvas.clone(), look, metrics, screen.scale)?;
        let target = attach(compositor, view)?;
        target.SetRoot(scene.root())?;

        let icons = IconLoader::start(window::caller(host, ICONS_READY));
        Ok(Self {
            compositor: compositor.clone(),
            painter: painter.clone(),
            canvas,
            view,
            input,
            target,
            label,
            ground,
            scale: screen.scale,
            screen,
            look,
            metrics,
            scene,
            magnifier: Magnifier::new(metrics),
            icons,
            pictures: HashMap::new(),
            badges: HashMap::new(),
            elements: Vec::new(),
            readings: Readings::new(Images::new(window::caller(host, WIDGET_IMAGES))),
            update: None,
            row: Row::default(),
            strip: Rect::default(),
            lens: None,
            rest: Rect::default(),
            aside: 0,
            hover: None,
            focus: None,
            still: false,
            unfolded: false,
            input_at: Rect::default(),
            labels: settings.labels,
            animations: settings.animations,
            presence: Presence::Shown,
            slides: settings.auto_hide.enabled,
            clear: true,
            solid: true,
            band: None,
        })
    }

    pub fn show(&mut self, aside: i32) -> Result<()> {
        self.aside = aside;
        self.move_windows()?;
        self.show_windows(true, true);
        Ok(())
    }

    fn show_windows(&self, view: bool, input: bool) {
        for (hwnd, on) in [(self.view, view), (self.input, input)] {
            let _ = unsafe { ShowWindow(hwnd, if on { SW_SHOWNA } else { SW_HIDE }) };
        }
    }

    /// Shows or hides the dock. A dock that slides away hides its window when `slid` is called after the given time.
    pub fn set_presence(&mut self, to: Presence) -> Result<Option<u32>> {
        let from = std::mem::replace(&mut self.presence, to);
        if from == to {
            return Ok(None);
        }
        log::debug(format!("the dock is {to:?}"));
        let ms = if self.animations { SLIDE_MS } else { 0 };
        let away = self.metrics.pill() + self.metrics.edge_gap + AWAY_DIP;
        match to {
            Presence::Shown => {
                if from == Presence::Gone {
                    self.scene.slide_away(0.0, 0)?;
                }
                self.move_windows()?;
                self.show_windows(true, true);
                self.scene.slide_away(0.0, ms)?;
                Ok(None)
            }
            Presence::Slid if from == Presence::Shown => {
                self.set_hover(None)?;
                self.show_windows(true, false);
                self.scene.slide_away(away, ms)?;
                Ok(Some(ms.max(1)))
            }
            Presence::Slid => self.scene.slide_away(away, 0).map(|()| None),
            Presence::Gone => {
                self.set_hover(None)?;
                self.show_windows(false, false);
                Ok(None)
            }
        }
    }

    /// The slide has ended.
    pub fn slid(&self) {
        if self.presence == Presence::Slid {
            self.show_windows(false, false);
        }
    }

    /// Whether a window lies behind the dock. The lens only knows the wallpaper, so the live backdrop takes over
    /// then. `settled` is due after the given time.
    pub fn set_clear(&mut self, clear: bool) -> Result<Option<u32>> {
        if self.clear == clear {
            return Ok(None);
        }
        self.clear = clear;
        self.solid = false;
        // The backdrop stays below the lens until that hides it fully, so the change never shows a hole.
        self.scene.show_frost(true)?;
        let animate = self.animations && self.presence == Presence::Shown;
        self.scene.show_lens(clear, animate)?;
        Ok(clear.then_some(if animate { LENS_FADE_MS } else { 1 }))
    }

    pub fn settled(&mut self) -> Result<()> {
        self.solid = self.clear;
        self.show_glass()
    }

    /// The glass as it is now, on a new scene or with a new lens.
    fn show_glass(&self) -> Result<()> {
        let lens = self.scene.has_lens();
        self.scene.show_frost(!(lens && self.clear && self.solid))?;
        self.scene.show_lens(self.clear, false)
    }

    /// The band under a maximized window.
    pub fn set_band(&mut self, on: bool) -> Result<()> {
        if !on {
            self.band = None;
            return Ok(());
        }
        let strip = self.metrics.edge.strip(self.screen.ground, self.reserved());
        let band = match &self.band {
            Some(band) => band,
            None => self.band.insert(Band::new(&self.compositor, &self.look)?),
        };
        band.show(strip, self.view)
    }

    /// How much of the screen's edge the dock keeps free, in pixels.
    pub fn reserved(&self) -> i32 {
        (self.metrics.reserved() * self.screen.scale).ceil() as i32
    }

    pub fn view(&self) -> HWND {
        self.view
    }

    /// The screen or Windows' colours are not what the dock was made for.
    pub fn outdated(&self, settings: &Settings) -> Result<bool> {
        Ok(Screen::primary(self.ground)? != self.screen || Look::new(settings) != self.look)
    }

    // ---- what it shows ------------------------------------------------------------------------------

    /// Makes everything anew for other settings, colours or another screen.
    pub fn rebuild(&mut self, settings: &Settings, items: &[Item]) -> Result<()> {
        self.look = Look::new(settings);
        self.metrics = settings.metrics;
        self.labels = settings.labels;
        self.animations = settings.animations;
        self.slides = settings.auto_hide.enabled;
        self.band = None;
        self.screen = Screen::primary(self.ground)?;
        self.remake(self.screen.scale)?;
        self.sync(settings, items, false)
    }

    /// Only the glass' transparency is another one. Quick enough to follow a slider.
    pub fn thin(&mut self, settings: &Settings) -> Result<()> {
        self.look = Look::new(settings);
        if let Some(band) = &self.band {
            band.thin(&self.look)?;
        }
        self.scene.thin(self.look)
    }

    fn remake(&mut self, scale: f32) -> Result<()> {
        self.set_hover(None)?;
        let before = std::mem::replace(&mut self.scale, scale);
        let same_icons = before == scale && self.magnifier.metrics().same_icons(&self.metrics);
        let canvas = self.canvas.clone();
        self.scene = Scene::new(&self.compositor, canvas, self.look, self.metrics, scale)?;
        self.target.SetRoot(self.scene.root())?;
        self.magnifier = Magnifier::new(self.metrics);
        if !same_icons {
            self.pictures.clear();
        }
        self.elements.clear();
        self.strip = Rect::default();
        if self.presence == Presence::Slid {
            let away = self.metrics.pill() + self.metrics.edge_gap + AWAY_DIP;
            self.scene.slide_away(away, 0)?;
        }
        self.show_glass()
    }

    /// Follows the list of apps. What is new fades in when `animate` is set.
    pub fn sync(&mut self, settings: &Settings, items: &[Item], animate: bool) -> Result<()> {
        self.readings.ai_view.clone_from(&settings.ai_view);
        let (elements, apps_at) = self.arrange(settings, items)?;
        let shape = |list: &[Element]| -> Vec<(String, Part)> {
            list.iter().map(|e| (e.key.clone(), e.part)).collect()
        };
        let tiles = shape(&elements);
        let changed = tiles != shape(&self.elements) || self.strip == Rect::default();
        if changed {
            self.set_hover(None)?;
            let parts: Vec<Part> = elements.iter().map(|e| e.part).collect();
            if self.fit(settings, &parts, apps_at)? {
                return self.sync(settings, items, false);
            }
            let fade_in = animate && self.animations && !self.elements.is_empty();
            self.scene.set_tiles(&tiles, self.row.clone(), fade_in)?;
            let centre = |(e, slot): (&Element, &Slot)| {
                matches!(e.kind, Kind::App(_)).then(|| slot.centre())
            };
            let centres = elements.iter().zip(&self.row.slots).filter_map(centre);
            self.magnifier.set_centres(centres.collect());
        }
        let before = std::mem::replace(&mut self.elements, elements);
        for i in 0..self.elements.len() {
            let e = &self.elements[i];
            let known = before.iter().any(|b| b.key == e.key && b.part == e.part);
            if matches!(e.kind, Kind::System(_) | Kind::Widget(_)) && !known {
                self.paint(i, settings)?;
            }
        }
        self.sync_apps(settings, items, &before)?;
        if changed {
            self.move_windows()?;
        }
        self.scene.apply(&self.magnifier)
    }

    /// The row for these settings, and the apps' place in it.
    fn arrange(&self, settings: &Settings, items: &[Item]) -> Result<(Vec<Element>, usize)> {
        let mut row = Vec::new();
        let mut apps_at = None;
        // Beside the clock, or at the end without one.
        let update = self.update.map(|to| self.update_button(settings, to));
        let mut update = update.transpose()?;
        for tile in settings.tiles.iter().filter(|t| t.enabled) {
            if tile.kind == "clock" {
                row.extend(update.take());
            }
            match tile.kind.as_str() {
                "spacer" => row.push(Element {
                    key: tile.id.clone(),
                    kind: Kind::Divider,
                    label: String::new(),
                    part: Part::Divider,
                }),
                "apps" => {
                    apps_at = Some(row.len());
                    row.extend(items.iter().enumerate().map(|(i, item)| Element {
                        key: app_key(&item.key),
                        kind: Kind::App(i),
                        label: item.name.clone(),
                        part: Part::App,
                    }));
                }
                kind => {
                    let (m, painter) = (&self.metrics, &self.painter);
                    let (kind, label, length) = if let Some(system) = System::parse(kind) {
                        let length = system.length(m, painter, &settings.clock)?;
                        (Kind::System(system), system.label().into(), length)
                    } else if let Some(widget) = Widget::parse(kind) {
                        let length = widget.length(m, painter, &self.readings)?;
                        (Kind::Widget(widget), widget.label(&self.readings), length)
                    } else {
                        log::warn(format!("unknown tile type {kind}"));
                        continue;
                    };
                    row.push(Element {
                        key: tile.id.clone(),
                        kind,
                        label,
                        part: Part::Tile(length),
                    });
                }
            }
        }
        row.extend(update);
        let apps_at = apps_at.unwrap_or(row.len());
        Ok((row, apps_at))
    }

    fn update_button(&self, settings: &Settings, to: Version) -> Result<Element> {
        let system = System::Update;
        let length = system.length(&self.metrics, &self.painter, &settings.clock)?;
        Ok(Element {
            key: UPDATE_KEY.into(),
            kind: Kind::System(system),
            label: format!("GlassDock {to} 업데이트"),
            part: Part::Tile(length),
        })
    }

    /// Places the pill for this row. True when a too long row made everything smaller and the work starts anew.
    fn fit(&mut self, settings: &Settings, parts: &[Part], apps_at: usize) -> Result<bool> {
        let (m, ground) = (self.metrics, self.screen.ground);
        let vertical = m.edge.vertical();
        let whole = if vertical {
            ground.height()
        } else {
            ground.width()
        };
        let row = Row::new(&m, parts, apps_at, whole as f32 / self.scale);
        if !m.bar {
            let most = whole as f32 * settings.max_length_percent / 100.0;
            let share = most / (row.length * self.screen.scale);
            let share = (share / FIT_STEP).floor() * FIT_STEP;
            let scale = self.screen.scale * share.clamp(FIT_LEAST, 1.0);
            if scale != self.scale {
                self.remake(scale)?;
                return Ok(true);
            }
        }
        let (band, rest) = self.lay(&m, row.length);
        self.row = row;
        self.rest = rest;
        let moved = std::mem::replace(&mut self.strip, band) != band;
        let view = self.view_rect();
        self.scene.set_place(rest, (view.left, view.top))?;
        if moved {
            self.make_lens()?;
        }
        Ok(false)
    }

    /// The strip for a row of this length (DIP), and the resting pill in it.
    fn lay(&self, m: &Metrics, length: f32) -> (Rect, Rect) {
        let px = |dip: f32| (dip * self.scale).round() as i32;
        let gap = px(m.edge_gap);
        let mut inner = self.screen.ground;
        match m.edge {
            Edge::Bottom => inner.bottom -= gap,
            Edge::Top => inner.top += gap,
            Edge::Left => inner.left += gap,
            Edge::Right => inner.right -= gap,
        }
        let band = m.edge.strip(inner, px(m.pill()) + px(m.headroom()));
        let vertical = m.edge.vertical();
        let whole = if vertical {
            band.height()
        } else {
            band.width()
        };
        let length = px(length).min(whole);
        let start = (whole - length) / 2;
        let mut rest = m
            .edge
            .strip(Rect::sized(band.width(), band.height()), px(m.pill()));
        if vertical {
            (rest.top, rest.bottom) = (start, start + length);
        } else {
            (rest.left, rest.right) = (start, start + length);
        }
        (band, rest)
    }

    /// Where the pill would about lie on another edge of the screen.
    pub fn rest_on(&self, edge: Edge, max_percent: f32) -> Rect {
        let m = Metrics {
            edge,
            ..self.metrics
        };
        let ground = self.screen.ground;
        let whole = if edge.vertical() {
            ground.height()
        } else {
            ground.width()
        };
        let whole = whole as f32 / self.scale;
        let length = if m.bar {
            whole
        } else {
            self.row.length.min(whole * max_percent / 100.0)
        };
        let (band, rest) = self.lay(&m, length);
        rest.moved(band.left + self.aside, band.top)
    }

    /// A picture of its own on the screen that takes no clicks.
    pub fn popup(&self, name: &str) -> Result<Popup> {
        let style = PICTURE | CLICK_THROUGH;
        Popup::new(
            &self.compositor,
            &self.canvas,
            Role::Picture,
            name,
            style,
            None,
        )
    }

    pub fn flyout(&self, place: Place, owner: Option<HWND>) -> Result<Flyout> {
        Flyout::new(
            &self.compositor,
            &self.canvas,
            &self.painter,
            &self.look,
            place,
            owner,
        )
    }

    /// Another label like the dock's own, for the parts of a flyout.
    pub fn tip(&self, owner: HWND) -> Result<Label> {
        Label::new(&self.compositor, &self.canvas, owner)
    }

    /// The wallpaper may be another one, which the next lens is to show.
    pub fn forget_wallpaper(&mut self) {
        self.lens = None;
    }

    /// The wallpaper changed.
    pub fn load_wallpaper(&mut self) -> Result<()> {
        self.lens = None;
        self.make_lens()?;
        self.scene.apply(&self.magnifier)
    }

    fn make_lens(&mut self) -> Result<()> {
        if !self.look.lens {
            self.lens = None;
            return Ok(());
        }
        let (radius, screen) = (self.metrics.radius * self.scale, &self.screen);
        let place = (screen.whole, self.strip, radius, screen.scale);
        let lens = match &self.lens {
            Some((known, lens)) if *known == place => lens.clone(),
            _ => Rc::new(wallpaper::lens(place.0, place.1, place.2, place.3)),
        };
        self.lens = Some((place, lens.clone()));
        self.scene.set_lens(Some(lens))?;
        self.show_glass()
    }

    /// A tile as its own page.
    fn page_of(&self, index: usize) -> Area {
        let (w, h) = self.scene.tile_pixels(index);
        Area::new(0.0, 0.0, w as f32 / self.scale, h as f32 / self.scale)
    }

    /// Draws a built-in tile or a widget.
    fn paint(&self, index: usize, settings: &Settings) -> Result<()> {
        let Kind::System(system) = self.elements[index].kind else {
            return self.paint_widget(index);
        };
        let (w, h) = self.scene.tile_pixels(index);
        let pixels = self.painter.paint(w, h, self.scale, |page| {
            let whole = self.page_of(index);
            system.paint(page, whole, &self.metrics, &self.look, &settings.clock)
        })?;
        self.scene.set_picture(index, &pixels)
    }

    fn paint_widget(&self, index: usize) -> Result<()> {
        let Kind::Widget(widget) = self.elements[index].kind else {
            return Ok(());
        };
        let (w, h) = self.scene.tile_pixels(index);
        let pixels = self.painter.paint(w, h, self.scale, |page| {
            let whole = self.page_of(index);
            widget.paint(page, whole, &self.metrics, &self.look, &self.readings)
        })?;
        self.scene.set_picture(index, &pixels)
    }

    /// Draws a widget with what `readings` says now. False when it needs a longer or shorter tile, which `sync` makes.
    pub fn show_widget(&mut self, widget: Widget) -> Result<bool> {
        let kind = Kind::Widget(widget);
        let Some(index) = self.elements.iter().position(|e| e.kind == kind) else {
            return Ok(true);
        };
        let length = widget.length(&self.metrics, &self.painter, &self.readings)?;
        if self.elements[index].part != Part::Tile(length) {
            return Ok(false);
        }
        self.paint_widget(index)?;
        let label = widget.label(&self.readings);
        if std::mem::replace(&mut self.elements[index].label, label.clone()) != label
            && self.hover == Some(index)
            && self.label.shown()
        {
            self.draw_label(index)?;
            self.put_label(index)?;
        }
        Ok(true)
    }

    /// The media button at this place of the screen.
    pub fn media_button(&self, p: POINT) -> Option<Command> {
        let Hit::Tile(tile) = self.hit(p) else {
            return None;
        };
        if self.elements[tile].kind != Kind::Widget(Widget::Media) {
            return None;
        }
        self.readings.track.as_ref()?;
        let at = self.tile(tile);
        let place = |px: i32| px as f32 / self.scale;
        let place = (place(p.x - at.left), place(p.y - at.top));
        widgets::media_button(self.page_of(tile), &self.metrics, place)
    }

    /// Lights the media button under the pointer.
    fn hover_button(&mut self, button: Option<Command>) -> Result<()> {
        if self.readings.button == button {
            return Ok(());
        }
        self.readings.button = button;
        window::set_pointer(if button.is_some() {
            IDC_HAND
        } else {
            PCWSTR::null()
        });
        self.show_widget(Widget::Media).map(drop)
    }

    /// The clock's text changed; a longer one needs a longer tile.
    pub fn tick_clock(&mut self, settings: &Settings, items: &[Item]) -> Result<()> {
        self.sync(settings, items, false)?;
        let clock = Kind::System(System::Clock);
        match self.elements.iter().position(|e| e.kind == clock) {
            Some(index) => self.paint(index, settings),
            None => Ok(()),
        }
    }

    fn sync_apps(&mut self, settings: &Settings, items: &[Item], before: &[Element]) -> Result<()> {
        let wanted: Vec<Picture> = items.iter().map(Item::picture).collect();
        self.pictures.retain(|picture, _| wanted.contains(picture));
        for (i, element) in self.elements.iter().enumerate() {
            let Kind::App(app) = element.kind else {
                continue;
            };
            let (item, picture) = (&items[app], &wanted[app]);
            let state = if item.windows.is_empty() || !settings.show_indicator {
                State::Idle
            } else if item.active {
                State::Active
            } else {
                State::Running
            };
            self.scene.set_state(i, state)?;
            self.scene.bounce(i, item.bouncing)?;
            match self.pictures.get(picture) {
                Some(Progress::Ready(ready)) => {
                    self.scene.set_icon(i, Some(ready), item.is_group())?
                }
                // The same app keeps its icon until the new one is there.
                _ if before.iter().any(|b| b.key == element.key) => {}
                _ => self.scene.set_icon(i, None, item.is_group())?,
            }
            if !self.pictures.contains_key(picture) {
                let full = self.metrics.app_icon(item.is_group()) * self.metrics.max_scale;
                let size = (full * self.scale).round() as i32;
                self.icons.request(picture.clone(), size);
                self.pictures.insert(picture.clone(), Progress::Asked);
            }
        }
        Ok(())
    }

    pub fn take_icons(&mut self, items: &[Item]) -> Result<()> {
        while let Ok((picture, _, icon)) = self.icons.done.try_recv() {
            // Not wanted any more: the app closed meanwhile.
            let Some(progress) = self.pictures.get_mut(&picture) else {
                continue;
            };
            *progress = match icon {
                Some(icon) => Progress::Ready(self.scene.upload(&icon)?),
                None => Progress::Failed,
            };
            let Progress::Ready(ready) = progress else {
                continue;
            };
            for (i, element) in self.elements.iter().enumerate() {
                if let Kind::App(app) = element.kind
                    && items[app].picture() == picture
                {
                    self.scene.set_icon(i, Some(ready), items[app].is_group())?;
                }
            }
        }
        Ok(())
    }

    /// Puts on each app the small picture that `of` finds for it.
    pub fn set_badges(
        &mut self,
        items: &[Item],
        of: impl Fn(&Item) -> Option<HICON>,
    ) -> Result<()> {
        let mut used = Vec::new();
        let size = self.metrics.app_icon(false) * self.metrics.max_scale * BADGE_SIZE;
        let size = (size * self.scale).round() as i32;
        for (i, element) in self.elements.iter().enumerate() {
            let Kind::App(app) = element.kind else {
                continue;
            };
            let Some(icon) = of(&items[app]) else {
                self.scene.set_badge(i, None)?;
                continue;
            };
            let key = icon.0 as isize;
            if !self.badges.contains_key(&key) {
                let picture = self.scene.upload(&from_icon(icon, size)?)?;
                self.badges.insert(key, picture);
            }
            self.scene.set_badge(i, self.badges.get(&key))?;
            used.push(key);
        }
        self.badges.retain(|key, _| used.contains(key));
        Ok(())
    }

    /// Some pictures are not there yet.
    pub fn waiting(&self) -> bool {
        self.pictures.values().any(|p| matches!(p, Progress::Asked))
    }

    // ---- where it is --------------------------------------------------------------------------------

    /// The part of the band the view shows: room on each side for the pill at its widest.
    fn view_rect(&self) -> Rect {
        let side = (self.metrics.max_extension() * self.scale).round() as i32 + 1;
        let mut view = Rect::sized(self.strip.width(), self.strip.height());
        if self.metrics.edge.vertical() {
            view.top = (self.rest.top - side).max(0);
            view.bottom = (self.rest.bottom + side).min(view.bottom);
        } else {
            view.left = (self.rest.left - side).max(0);
            view.right = (self.rest.right + side).min(view.right);
        }
        if self.slides {
            let gap = (self.metrics.edge_gap * self.scale).round() as i32;
            match self.metrics.edge {
                Edge::Bottom => view.bottom += gap,
                Edge::Top => view.top -= gap,
                Edge::Left => view.left -= gap,
                Edge::Right => view.right += gap,
            }
        }
        view
    }

    fn on_screen(&self, r: Rect) -> Rect {
        r.moved(self.strip.left + self.aside, self.strip.top)
    }

    fn move_windows(&mut self) -> Result<()> {
        place(self.view, self.on_screen(self.view_rect()), true)?;
        self.input_at = Rect::default();
        self.move_input()
    }

    /// The input window covers the pill and the tile under the pointer, which may stick out of it.
    fn move_input(&mut self) -> Result<()> {
        let mut area = self.scene.pill();
        if let Some(tile) = self.hover {
            area = area.union(self.scene.tile_rect(tile, &self.magnifier));
        }
        let at = self.on_screen(area);
        if at != self.input_at {
            self.input_at = at;
            place(self.input, at, false)?;
        }
        Ok(())
    }

    /// The pill on the screen, as it is drawn now.
    pub fn pill(&self) -> Rect {
        self.on_screen(self.scene.pill())
    }

    pub fn tile(&self, index: usize) -> Rect {
        self.on_screen(self.scene.tile_rect(index, &self.magnifier))
    }

    pub fn index_of(&self, key: &str) -> Option<usize> {
        self.elements.iter().position(|e| e.key == key)
    }

    /// The resting pill's length in DIP.
    pub fn length(&self) -> f32 {
        self.row.length
    }

    /// A place on the screen as DIP along the dock, from the resting pill's start.
    pub fn along(&self, p: POINT) -> f32 {
        let start = self.on_screen(self.rest);
        let px = if self.metrics.edge.vertical() {
            p.y - start.top
        } else {
            p.x - start.left
        };
        px as f32 / self.scale
    }

    /// What lies at this place of the screen.
    pub fn hit(&self, p: POINT) -> Hit {
        let tile = (0..self.elements.len())
            .filter(|&i| self.elements[i].kind != Kind::Divider)
            .find(|&i| self.tile(i).contains(p.x, p.y));
        match tile {
            Some(tile) => Hit::Tile(tile),
            None if self.pill().contains(p.x, p.y) => Hit::Glass,
            None => Hit::Nothing,
        }
    }

    // ---- the pointer --------------------------------------------------------------------------------

    /// One frame for the pointer where it is now; true while something still moves.
    pub fn follow(&mut self, elapsed: Duration) -> Result<bool> {
        let mut p = POINT::default();
        let hit = unsafe {
            GetCursorPos(&mut p)?;
            // Something else may lie over the dock, such as a menu.
            if WindowFromPoint(p) == self.input {
                self.hit(p)
            } else {
                Hit::Nothing
            }
        };
        if !self.still || self.unfolded {
            self.set_hover(match hit {
                _ if self.focus.is_some() => self.focus,
                Hit::Tile(tile) => Some(tile),
                _ => None,
            })?;
        }
        let button = (hit != Hit::Nothing).then(|| self.media_button(p));
        self.hover_button(button.flatten())?;
        let over = hit != Hit::Nothing && !self.still && self.focus.is_none();
        self.step(over.then(|| self.along(p)), elapsed)
    }

    /// One frame with the pointer this far along the dock; true while something still moves.
    pub fn step(&mut self, pointer: Option<f32>, elapsed: Duration) -> Result<bool> {
        let moving = self.magnifier.step(pointer, elapsed);
        self.scene.apply(&self.magnifier)?;
        self.move_input()?;
        match self.hover {
            Some(tile) if self.label.shown() => self.put_label(tile)?,
            _ => {}
        }
        Ok(moving)
    }

    /// Puts the hover plate and the label on this tile.
    pub fn set_hover(&mut self, tile: Option<usize>) -> Result<()> {
        if self.hover == tile {
            return Ok(());
        }
        if let Some(old) = self.hover {
            self.scene.hover(old, false)?;
        }
        self.hover = tile;
        self.label.hide();
        let Some(tile) = tile else { return Ok(()) };
        self.scene.hover(tile, true)?;
        if self.labels && !self.still && !self.elements[tile].label.is_empty() {
            self.draw_label(tile)?;
            self.put_label(tile)?;
        }
        Ok(())
    }

    pub fn set_focus(&mut self, tile: Option<usize>) -> Result<()> {
        self.focus = tile;
        if self.still {
            Ok(())
        } else {
            self.set_hover(tile)
        }
    }

    /// Nothing is magnified, lit or labelled while something is dragged or a menu is open.
    pub fn set_still(&mut self, still: bool) -> Result<()> {
        self.still = still;
        self.unfolded = false;
        self.set_hover(if still { None } else { self.focus })
    }

    /// Under an open flyout nothing is magnified or labelled.
    pub fn set_unfolded(&mut self) -> Result<()> {
        self.still = true;
        self.unfolded = true;
        self.label.hide();
        Ok(())
    }

    fn draw_label(&mut self, tile: usize) -> Result<()> {
        let (text, scale) = (&self.elements[tile].label, self.screen.scale);
        self.label.draw(&self.painter, self.look.dark, text, scale)
    }

    fn put_label(&mut self, tile: usize) -> Result<()> {
        // Beyond both the pill and the tile as it is drawn, which may stick out of it.
        let (at, pill) = (self.tile(tile), self.pill());
        let beside = match self.metrics.edge {
            Edge::Bottom | Edge::Top => Rect {
                top: pill.top.min(at.top),
                bottom: pill.bottom.max(at.bottom),
                ..at
            },
            Edge::Left | Edge::Right => Rect {
                left: pill.left.min(at.left),
                right: pill.right.max(at.right),
                ..at
            },
        };
        let screen = self.screen.whole.moved(self.aside, 0);
        self.label
            .show(beside, self.metrics.edge, screen, self.screen.scale)
    }

    /// Width, height and pixels of what the view shows, over the wallpaper.
    pub fn snapshot(&self, pump: impl Fn()) -> Result<(i32, i32, Vec<u32>)> {
        let view = self.view_rect();
        let (screen, scale) = (self.screen.whole, self.screen.scale);
        let under = wallpaper::lens(screen, self.strip, 0.0, scale);
        let pixels = self.scene.snapshot(&under, view, pump)?;
        Ok((view.width(), view.height(), pixels))
    }
}

/// An app's key in the row; a tile's id never holds a space.
pub fn app_key(item: &str) -> String {
    format!("app {item}")
}

fn place(window: HWND, at: Rect, lift: bool) -> Result<()> {
    let flags = if lift {
        SWP_NOACTIVATE
    } else {
        SWP_NOACTIVATE | SWP_NOZORDER
    };
    let (w, h) = (at.width(), at.height());
    unsafe { SetWindowPos(window, HWND_TOPMOST, at.left, at.top, w, h, flags) }
}
