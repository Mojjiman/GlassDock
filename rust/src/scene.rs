//! The dock's visual tree. The pictures are uploaded once; a frame of magnification only sets a few numbers on the
//! visuals (and redraws the glass at the pill's two ends), and DWM does the drawing. Fades and slides are
//! animations that DWM runs by itself.

use crate::canvas::{Canvas, Picture};
use crate::draw;
use crate::lens::{Lens, Rect};
use crate::log;
use crate::look::{Look, argb, fade};
use crate::metrics::*;
use crate::motion::{self, Ease};
use crate::shell::Icon;
use std::rc::Rc;
use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::UI::Color;
use windows::UI::Composition::*;
use windows::core::*;

/// Places on the way across, and the divisor of the colour's alpha there (0 for none of it).
const SHEEN: [(f32, u8); 4] = [(0.0, 1), (0.45, 0), (0.85, 0), (1.0, 3)];
const RIM: [(f32, u8); 3] = [(0.0, 1), (0.55, 4), (1.0, 2)];
const RIM_DIP: f32 = 1.2;
const RIM_INSET_DIP: f32 = 0.6;
const OUTLINE_DIP: f32 = 0.8;

pub const INDICATOR_HEIGHT_DIP: f32 = 3.5;
/// From the cell's edge at the screen's side.
const INDICATOR_INSET_DIP: f32 = 2.5;
pub const INDICATOR_RUNNING_DIP: f32 = 10.0;
pub const INDICATOR_ACTIVE_DIP: f32 = 20.0;
pub const RUNNING_ALPHA: u8 = 0xD0;

const PLATE_ALPHA: u8 = 0x30;
/// The hover plate on tiles that are not apps; on apps it has the cell's shape.
const PLATE_CORNER_FRACTION: f32 = 0.28;
const PLATE_MARGIN_DIP: f32 = 1.0;

const DIVIDER_ALPHA: u8 = 0x50;
/// Share of the icon size.
const DIVIDER_LENGTH: f32 = 0.7;

/// A badge and how far it sticks out of the icon, in shares of the icon.
pub const BADGE_SIZE: f32 = 0.45;
const BADGE_OUT: (f32, f32) = (0.12, 0.08);

const RING_DIP: f32 = 2.0;
const RING_OUTSET_DIP: f32 = 2.0;
const RING_FILL_ALPHA: u8 = 0x38;
const RING_AIMED_OPACITY: f32 = 0.4;
const AIMED_SCALE: f32 = 1.06;
const ARMED_SCALE: f32 = 1.2;
const SINK_SCALE: f32 = 0.82;
const PRESS_SCALE: f32 = 0.9;

const HOVER_MS: u32 = 140;
const PRESS_MS: u32 = 90;
const MARK_MS: u32 = 180;
const APPEAR_MS: u32 = 220;
pub const SHIFT_MS: u32 = 170;
pub const LENS_FADE_MS: u32 = 150;
const BOUNCE_MS: u32 = 900;
/// Share of the icon size.
const BOUNCE_HEIGHT: f32 = 0.22;
const LIFT_DIP: f32 = 6.0;
const MARKER_DIP: f32 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Idle,
    Running,
    /// One of the app's windows is in front.
    Active,
}

/// How a tile looks while another one is held over it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Aim {
    None,
    /// The wait has begun.
    Aimed,
    /// Letting go now groups the two.
    Armed,
}

/// The marks of a running app, shared by all tiles: the cell around the icon and the bar at its edge.
struct Marks {
    cell: Picture,
    bar: Picture,
    bar_length: f32,
}

struct Tile {
    key: String,
    part: Part,
    /// Its place among the apps, if it is one.
    app: Option<usize>,
    /// Place in the row and magnification.
    outer: ContainerVisual,
    /// Moved aside or with the pointer while something is dragged.
    shift: ContainerVisual,
    /// Pressed, lifted, faded.
    press: ContainerVisual,
    cell: SpriteVisual,
    plate: ShapeVisual,
    ring: Option<ShapeVisual>,
    /// The icon and its badge, which bounce.
    icon: ContainerVisual,
    picture: SpriteVisual,
    badge: SpriteVisual,
    bar: SpriteVisual,
    /// DIP; 0 without one.
    bar_length: f32,
    state: State,
    bouncing: bool,
}

/// The lens, drawn in three pieces: between the pill's ends it only depends on the place across the dock.
struct Glass {
    lens: Rc<Lens>,
    layer: ContainerVisual,
    straight: SpriteVisual,
    clip: InsetClip,
    ends: [(SpriteVisual, Picture); 2],
    pixels: Vec<u32>,
}

pub struct Scene {
    root: ContainerVisual,
    /// Everything, in pixels of the band; the window shows the part around the pill.
    stage: ContainerVisual,
    compositor: Compositor,
    canvas: Canvas,
    look: Look,
    metrics: Metrics,
    scale: f32,
    row: Row,
    /// The pill while nothing is magnified.
    rest: Rect,
    glass: Option<Rect>,
    lens: Option<Glass>,
    /// What lies behind the window, blurred by DWM.
    frost: Option<(SpriteVisual, CompositionRoundedRectangleGeometry)>,
    chrome: ShapeVisual,
    tint: CompositionColorBrush,
    sheen: CompositionSpriteShape,
    shapes: Vec<(CompositionRoundedRectangleGeometry, f32)>,
    tiles_layer: ContainerVisual,
    marker: SpriteVisual,
    running: Marks,
    active: Marks,
    tiles: Vec<Tile>,
}

impl Scene {
    pub fn new(
        compositor: &Compositor,
        canvas: Canvas,
        look: Look,
        metrics: Metrics,
        scale: f32,
    ) -> Result<Self> {
        let root = compositor.CreateContainerVisual()?;
        let stage = compositor.CreateContainerVisual()?;
        root.Children()?.InsertAtTop(&stage)?;
        let layers = stage.Children()?;

        let chrome = compositor.CreateShapeVisual()?;
        let mut shapes = Vec::new();
        let mut shape = |inset: f32| -> Result<CompositionSpriteShape> {
            let geometry = compositor.CreateRoundedRectangleGeometry()?;
            geometry.SetCornerRadius(square((metrics.radius - inset).max(0.0) * scale))?;
            geometry.SetOffset(square(inset * scale))?;
            let shape = compositor.CreateSpriteShapeWithGeometry(&geometry)?;
            chrome.Shapes()?.Append(&shape)?;
            shapes.push((geometry, inset * scale));
            Ok(shape)
        };
        // The light falls across the pill's short side, so an upright pill is the same glass turned on its side.
        let across = |slant: f32| {
            let (x, y) = metrics.edge.point(slant, 1.0);
            size(x, y)
        };
        let tint = compositor.CreateColorBrushWithColor(look.tint)?;
        shape(0.0)?.SetFillBrush(&tint)?;
        let sheen = shape(0.0)?;
        sheen.SetFillBrush(&sheen_brush(compositor, &look, &metrics)?)?;
        // A stroke is centred on its outline, a border lies inside it.
        let rim = shape(RIM_INSET_DIP + RIM_DIP / 2.0)?;
        rim.SetStrokeBrush(&gradient(compositor, &stops(&RIM, look.rim), across(0.35))?)?;
        rim.SetStrokeThickness(RIM_DIP * scale)?;
        let outline = shape(OUTLINE_DIP / 2.0)?;
        outline.SetStrokeBrush(&compositor.CreateColorBrushWithColor(look.outline)?)?;
        outline.SetStrokeThickness(OUTLINE_DIP * scale)?;
        layers.InsertAtTop(&chrome)?;

        let frost = if look.backdrop {
            let frost = frosted(compositor, metrics.radius * scale);
            let frost = frost.inspect_err(|e| log::warn(format!("no live backdrop: {e}")));
            frost.ok()
        } else {
            None
        };
        if let Some((frost, _)) = &frost {
            layers.InsertAtBottom(frost)?;
        }

        let tiles_layer = compositor.CreateContainerVisual()?;
        layers.InsertAtTop(&tiles_layer)?;

        let marker = compositor.CreateSpriteVisual()?;
        marker.SetBrush(&compositor.CreateColorBrushWithColor(look.accent)?)?;
        let (x, y) = metrics.edge.point(MARKER_DIP * scale, metrics.icon * scale);
        marker.SetSize(size(x, y))?;
        marker.SetIsVisible(false)?;
        layers.InsertAtTop(&marker)?;

        // Drawn at the size of a fully magnified tile, so that nothing is ever scaled up.
        let full = scale * metrics.max_scale;
        let px = |dip: f32| (dip * full).round() as i32;
        let marks = |active: bool, bar_length: f32, colour: Color| -> Result<Marks> {
            let side = px(metrics.cell());
            let cell = canvas.picture(side, side)?;
            let radius = metrics.cell_radius() * full;
            canvas.upload(&cell, side, &draw::cell(side, radius, full, active))?;
            let (width, height) = metrics.edge.point(bar_length, INDICATOR_HEIGHT_DIP);
            let (width, height) = (px(width), px(height));
            let bar = canvas.picture(width, height)?;
            canvas.upload(&bar, width, &draw::bar(width, height, colour))?;
            Ok(Marks {
                cell,
                bar,
                bar_length,
            })
        };
        let running = marks(false, INDICATOR_RUNNING_DIP, fade(look.text, RUNNING_ALPHA))?;
        let active = marks(true, INDICATOR_ACTIVE_DIP, look.active)?;

        Ok(Self {
            root,
            stage,
            compositor: compositor.clone(),
            canvas,
            look,
            metrics,
            scale,
            row: Row::default(),
            rest: Rect::default(),
            glass: None,
            lens: None,
            frost,
            chrome,
            tint,
            sheen,
            shapes,
            tiles_layer,
            marker,
            running,
            active,
            tiles: Vec::new(),
        })
    }

    /// Glass that lets more or less through, and is the same in everything else.
    pub fn thin(&mut self, look: Look) -> Result<()> {
        self.look = look;
        self.tint.SetColor(look.tint)?;
        let sheen = sheen_brush(&self.compositor, &look, &self.metrics)?;
        self.sheen.SetFillBrush(&sheen)
    }

    pub fn root(&self) -> &ContainerVisual {
        &self.root
    }

    /// The glass over the wallpaper under the band; it starts out invisible. The place must be set before.
    pub fn set_lens(&mut self, lens: Option<Rc<Lens>>) -> Result<()> {
        if let Some(old) = self.lens.take() {
            self.stage.Children()?.Remove(&old.layer)?;
        }
        self.glass = None;
        let Some(lens) = lens else { return Ok(()) };
        let layer = self.compositor.CreateContainerVisual()?;
        layer.SetOpacity(0.0)?;
        match &self.frost {
            Some((frost, _)) => self.stage.Children()?.InsertAbove(&layer, frost)?,
            None => self.stage.Children()?.InsertAtBottom(&layer)?,
        }
        let layers = layer.Children()?;
        let sprite = |width: i32, height: i32| -> Result<_> {
            let picture = self.canvas.picture(width, height)?;
            let visual = self.compositor.CreateSpriteVisual()?;
            visual.SetBrush(&picture.brush)?;
            visual.SetSize(size(width as f32, height as f32))?;
            layers.InsertAtTop(&visual)?;
            Ok((visual, picture))
        };
        let mut pixels = Vec::new();
        let (end, vertical) = (lens.end_length(), self.metrics.edge.vertical());
        let whole = if vertical { lens.height } else { lens.width };
        let strip = stretch(vertical, self.rest, 0, whole);
        // A pill whose ends lie beyond the band leaves only the straight part inside it.
        let endless = stretch(vertical, self.rest, -2 * end, whole + 2 * end);
        lens.render(strip, endless, &mut pixels);
        let (straight, picture) = sprite(strip.width(), strip.height())?;
        self.canvas.upload(&picture, strip.width(), &pixels)?;
        straight.SetOffset(at(strip.left as f32, strip.top as f32))?;
        let clip = self.compositor.CreateInsetClip()?;
        straight.SetClip(&clip)?;
        let piece = stretch(vertical, self.rest, 0, end);
        let ends = [
            sprite(piece.width(), piece.height())?,
            sprite(piece.width(), piece.height())?,
        ];
        self.lens = Some(Glass {
            lens,
            layer,
            straight,
            clip,
            ends,
            pixels,
        });
        Ok(())
    }

    /// Where the pill rests in the band, and where the window starts in it.
    pub fn set_place(&mut self, rest: Rect, window: (i32, i32)) -> Result<()> {
        self.rest = rest;
        self.glass = None;
        self.stage.SetOffset(at(-window.0 as f32, -window.1 as f32))
    }

    /// Tiles keep their state by key; new ones fade in when asked to.
    pub fn set_tiles(&mut self, tiles: &[(String, Part)], row: Row, animate: bool) -> Result<()> {
        let mut old = std::mem::take(&mut self.tiles);
        let mut apps = 0..;
        for (key, part) in tiles {
            let known = old.iter().position(|t| t.key == *key && t.part == *part);
            let mut tile = match known {
                Some(at) => old.remove(at),
                None => {
                    let tile = self.tile(key, *part)?;
                    if animate {
                        tile.outer.SetOpacity(0.0)?;
                        motion::fade(&tile.outer, 1.0, APPEAR_MS)?;
                    }
                    tile
                }
            };
            tile.app = (*part == Part::App).then(|| apps.next()).flatten();
            self.tiles.push(tile);
        }
        let layer = self.tiles_layer.Children()?;
        for tile in old {
            layer.Remove(&tile.outer)?;
        }
        self.row = row;
        Ok(())
    }

    fn tile(&self, key: &str, part: Part) -> Result<Tile> {
        let (m, s, edge) = (&self.metrics, self.scale, self.metrics.edge);
        let length = match part {
            Part::App => m.tile,
            Part::Tile(length) => length,
            Part::Divider => 1.0,
        };
        let (width, height) = edge.point(length * s, m.tile * s);
        // Everything grows from the side at the screen's edge, so nothing ever pokes over it.
        let anchor = match edge {
            Edge::Bottom => at(width / 2.0, height),
            Edge::Top => at(width / 2.0, 0.0),
            Edge::Left => at(0.0, height / 2.0),
            Edge::Right => at(width, height / 2.0),
        };
        let container = |parent: &ContainerVisual| -> Result<ContainerVisual> {
            let visual = self.compositor.CreateContainerVisual()?;
            visual.SetSize(size(width, height))?;
            visual.SetCenterPoint(anchor)?;
            parent.Children()?.InsertAtTop(&visual)?;
            Ok(visual)
        };
        let outer = container(&self.tiles_layer)?;
        let shift = container(&outer)?;
        let press = container(&shift)?;
        let layer = |parent: &ContainerVisual| -> Result<SpriteVisual> {
            let layer = self.compositor.CreateSpriteVisual()?;
            parent.Children()?.InsertAtTop(&layer)?;
            Ok(layer)
        };
        let cell = layer(&press)?;
        cell.SetOpacity(0.0)?;
        let side = m.cell() * s;
        cell.SetSize(square(side))?;
        cell.SetOffset(at((width - side) / 2.0, (height - side) / 2.0))?;

        let (inset, radius) = match part {
            Part::App => ((m.tile - m.cell()) / 2.0, m.cell_radius()),
            _ => (PLATE_MARGIN_DIP, m.tile * PLATE_CORNER_FRACTION),
        };
        let shade = if self.look.dark { 0xFF } else { 0 };
        let colour = argb(PLATE_ALPHA, shade, shade, shade);
        let plate = self.plate(size(width, height), inset, radius, colour, None)?;
        press.Children()?.InsertAtTop(&plate)?;

        let icon = container(&press)?;
        let (picture, badge, bar) = (layer(&icon)?, layer(&icon)?, layer(&press)?);
        match part {
            Part::App => {}
            Part::Tile(_) => picture.SetSize(size(width, height))?,
            Part::Divider => {
                let colour = fade(self.look.text, DIVIDER_ALPHA);
                picture.SetBrush(&self.compositor.CreateColorBrushWithColor(colour)?)?;
                let long = m.icon * DIVIDER_LENGTH * s;
                let (w, h) = edge.point(s.round().max(1.0), long);
                picture.SetSize(size(w, h))?;
                let (x, y) = edge.point(0.0, (m.tile * s - long) / 2.0);
                picture.SetOffset(at(x, y))?;
                // In a bar it only says where the far group starts.
                picture.SetIsVisible(!m.bar)?;
            }
        }
        Ok(Tile {
            key: key.into(),
            part,
            app: None,
            outer,
            shift,
            press,
            cell,
            plate,
            ring: None,
            icon,
            picture,
            badge,
            bar,
            bar_length: 0.0,
            state: State::Idle,
            bouncing: false,
        })
    }

    /// A rounded plate that starts out invisible; lengths but the size are DIP.
    fn plate(
        &self,
        whole: Vector2,
        inset: f32,
        radius: f32,
        fill: Color,
        ring: Option<(Color, f32)>,
    ) -> Result<ShapeVisual> {
        let s = self.scale;
        let visual = self.compositor.CreateShapeVisual()?;
        visual.SetSize(whole)?;
        visual.SetOpacity(0.0)?;
        let geometry = self.compositor.CreateRoundedRectangleGeometry()?;
        geometry.SetCornerRadius(square(radius * s))?;
        geometry.SetOffset(square(inset * s))?;
        let both = 2.0 * inset * s;
        // A divider is thinner than the margins; its plate is never shown.
        let inner = size((whole.X - both).max(0.0), (whole.Y - both).max(0.0));
        geometry.SetSize(inner)?;
        let shape = self.compositor.CreateSpriteShapeWithGeometry(&geometry)?;
        shape.SetFillBrush(&self.compositor.CreateColorBrushWithColor(fill)?)?;
        if let Some((colour, thickness)) = ring {
            shape.SetStrokeBrush(&self.compositor.CreateColorBrushWithColor(colour)?)?;
            shape.SetStrokeThickness(thickness * s)?;
        }
        visual.Shapes()?.Append(&shape)?;
        Ok(visual)
    }

    pub fn set_state(&mut self, index: usize, state: State) -> Result<()> {
        let tile = &mut self.tiles[index];
        if tile.state == state {
            return Ok(());
        }
        tile.state = state;
        let marks = match state {
            State::Idle => None,
            State::Running => Some(&self.running),
            State::Active => Some(&self.active),
        };
        let before = std::mem::replace(&mut tile.bar_length, marks.map_or(0.0, |m| m.bar_length));
        let Some(marks) = marks else {
            tile.bar.SetBrush(None)?;
            return motion::fade(&tile.cell, 0.0, MARK_MS);
        };
        let (m, s) = (&self.metrics, self.scale);
        let inset = (m.tile - m.cell()) / 2.0 + INDICATOR_INSET_DIP;
        let across = match m.edge {
            Edge::Bottom | Edge::Right => m.tile - inset - INDICATOR_HEIGHT_DIP,
            Edge::Top | Edge::Left => inset,
        };
        let (x, y) = m.edge.point((m.tile - marks.bar_length) / 2.0, across);
        tile.bar.SetOffset(at(x * s, y * s))?;
        let (w, h) = m.edge.point(marks.bar_length * s, INDICATOR_HEIGHT_DIP * s);
        tile.bar.SetSize(size(w, h))?;
        tile.bar.SetCenterPoint(at(w / 2.0, h / 2.0))?;
        if before > 0.0 {
            let (x, y) = m.edge.point(before / marks.bar_length, 1.0);
            motion::stretch(&tile.bar, (x, y), MARK_MS)?;
        }
        tile.bar.SetBrush(&marks.bar.brush)?;
        tile.cell.SetBrush(&marks.cell.brush)?;
        motion::fade(&tile.cell, 1.0, MARK_MS)
    }

    /// None while the picture is not there yet.
    pub fn set_icon(&self, index: usize, picture: Option<&Picture>, group: bool) -> Result<()> {
        let icon = &self.tiles[index].picture;
        let side = self.metrics.app_icon(group) * self.scale;
        let inset = (self.metrics.tile * self.scale - side) / 2.0;
        icon.SetSize(square(side))?;
        icon.SetOffset(at(inset, inset))?;
        icon.SetBrush(picture.map(|p| &p.brush))
    }

    pub fn set_badge(&self, index: usize, picture: Option<&Picture>) -> Result<()> {
        let badge = &self.tiles[index].badge;
        let icon = self.metrics.app_icon(false) * self.scale;
        let end = (self.metrics.tile * self.scale + icon) / 2.0;
        let side = icon * BADGE_SIZE;
        badge.SetSize(square(side))?;
        let (x, y) = (end + icon * BADGE_OUT.0, end + icon * BADGE_OUT.1);
        badge.SetOffset(at(x - side, y - side))?;
        badge.SetBrush(picture.map(|p| &p.brush))
    }

    /// The picture of a tile that is not an app, as large as `tile_pixels` says.
    pub fn set_picture(&self, index: usize, pixels: &[u32]) -> Result<()> {
        let (w, h) = self.tile_pixels(index);
        let picture = self.canvas.picture(w, h)?;
        self.canvas.upload(&picture, w, pixels)?;
        let visual = &self.tiles[index].picture;
        visual.SetSize(size(w as f32, h as f32))?;
        visual.SetBrush(&picture.brush)
    }

    pub fn tile_pixels(&self, index: usize) -> (i32, i32) {
        let length = self.row.slots[index].length;
        let (w, h) = self.metrics.edge.point(length, self.metrics.tile);
        let px = |dip: f32| ((dip * self.scale).round() as i32).max(1);
        (px(w), px(h))
    }

    pub fn upload(&self, icon: &Icon) -> Result<Picture> {
        let picture = self.canvas.picture(icon.size, icon.size)?;
        self.canvas.upload(&picture, icon.size, &icon.pixels)?;
        Ok(picture)
    }

    pub fn hover(&self, index: usize, on: bool) -> Result<()> {
        let to = if on { 1.0 } else { 0.0 };
        motion::fade(&self.tiles[index].plate, to, HOVER_MS)
    }

    pub fn press(&self, index: usize, on: bool) -> Result<()> {
        let to = if on { PRESS_SCALE } else { 1.0 };
        motion::grow(&self.tiles[index].press, to, PRESS_MS)
    }

    /// The dragged icon shrinks a little while it is about to go into a group.
    pub fn sink(&self, index: usize, on: bool) -> Result<()> {
        let to = if on { SINK_SCALE } else { 1.0 };
        motion::grow(&self.tiles[index].press, to, PRESS_MS)
    }

    pub fn set_drop(&mut self, index: usize, state: Aim) -> Result<()> {
        if self.tiles[index].ring.is_none() {
            let m = &self.metrics;
            let side = self.tiles[index].press.Size()?;
            let inset = (m.tile - m.cell()) / 2.0 - RING_OUTSET_DIP + RING_DIP / 2.0;
            let radius = m.cell_radius() + RING_OUTSET_DIP - RING_DIP / 2.0;
            let accent = self.look.accent;
            let fill = fade(accent, RING_FILL_ALPHA);
            let ring = self.plate(side, inset, radius, fill, Some((accent, RING_DIP)))?;
            let tile = &mut self.tiles[index];
            tile.press.Children()?.InsertAbove(&ring, &tile.plate)?;
            tile.ring = Some(ring);
        }
        let (opacity, scale) = match state {
            Aim::None => (0.0, 1.0),
            Aim::Aimed => (RING_AIMED_OPACITY, AIMED_SCALE),
            Aim::Armed => (1.0, ARMED_SCALE),
        };
        let tile = &self.tiles[index];
        if let Some(ring) = &tile.ring {
            motion::fade(ring, opacity, HOVER_MS)?;
        }
        self.hover(index, state != Aim::None)?;
        motion::grow(&tile.press, scale, PRESS_MS)
    }

    /// Moves a tile along the dock: exactly with the pointer, or gliding out of the way.
    pub fn shift(&self, index: usize, along: f32, glide: bool) -> Result<()> {
        let (x, y) = self.metrics.edge.point(along * self.scale, 0.0);
        let shift = &self.tiles[index].shift;
        if glide {
            motion::slide(shift, at(x, y), SHIFT_MS, Ease::Out)
        } else {
            motion::place(shift, at(x, y))
        }
    }

    /// Picks a tile up, above the others, or puts it down.
    pub fn lift(&self, index: usize, on: bool) -> Result<()> {
        let tile = &self.tiles[index];
        let away = if on {
            LIFT_DIP * self.metrics.edge.away()
        } else {
            0.0
        };
        let (x, y) = self.metrics.edge.point(0.0, away * self.scale);
        motion::slide(&tile.press, at(x, y), SHIFT_MS, Ease::Out)?;
        if on {
            let layer = self.tiles_layer.Children()?;
            layer.Remove(&tile.outer)?;
            layer.InsertAtTop(&tile.outer)?;
        }
        Ok(())
    }

    pub fn set_opacity(&self, index: usize, opacity: f32) -> Result<()> {
        self.tiles[index].press.SetOpacity(opacity)
    }

    /// While an app starts or wants attention.
    pub fn bounce(&mut self, index: usize, on: bool) -> Result<()> {
        let tile = &mut self.tiles[index];
        if tile.bouncing == on {
            return Ok(());
        }
        tile.bouncing = on;
        if !on {
            return motion::place(&tile.icon, at(0.0, 0.0));
        }
        let m = &self.metrics;
        let height = m.edge.away() * m.icon * BOUNCE_HEIGHT * self.scale;
        let (x, y) = m.edge.point(0.0, height);
        motion::bounce(&tile.icon, at(x, y), BOUNCE_MS)
    }

    /// Where dropped files would go, from the pill's start; none hides the mark.
    pub fn mark_drop(&self, along: Option<f32>) -> Result<()> {
        self.marker.SetIsVisible(along.is_some())?;
        let Some(along) = along else { return Ok(()) };
        let m = &self.metrics;
        let across = m.padding + (m.tile - m.icon) / 2.0;
        self.marker
            .SetOffset(self.in_band(along - MARKER_DIP / 2.0, across))
    }

    /// A place in the resting pill, in DIP, as pixels of the band.
    fn in_band(&self, along: f32, across: f32) -> Vector3 {
        let (x, y) = self.metrics.edge.point(along, across);
        at(
            self.rest.left as f32 + x * self.scale,
            self.rest.top as f32 + y * self.scale,
        )
    }

    pub fn has_lens(&self) -> bool {
        self.lens.is_some()
    }

    /// Cross-fades the lens over the live backdrop below it.
    pub fn show_lens(&self, on: bool, animate: bool) -> Result<()> {
        let Some(glass) = &self.lens else {
            return Ok(());
        };
        let ms = if animate { LENS_FADE_MS } else { 0 };
        motion::fade(&glass.layer, if on { 1.0 } else { 0.0 }, ms)
    }

    /// The blur costs DWM work, so it is off while the lens hides it.
    pub fn show_frost(&self, on: bool) -> Result<()> {
        match &self.frost {
            Some((frost, _)) => frost.SetIsVisible(on),
            None => Ok(()),
        }
    }

    /// Slides the whole dock this far (DIP) off its edge, or back with 0; at once when `ms` is 0.
    pub fn slide_away(&self, distance: f32, ms: u32) -> Result<()> {
        let off = -self.metrics.edge.away() * distance * self.scale;
        let (x, y) = self.metrics.edge.point(0.0, off);
        let ease = if distance > 0.0 { Ease::In } else { Ease::Out };
        if ms == 0 {
            return motion::place(&self.root, at(x, y));
        }
        motion::slide(&self.root, at(x, y), ms, ease)
    }

    /// The pill as it is now, in the band.
    pub fn pill(&self) -> Rect {
        self.glass.unwrap_or(self.rest)
    }

    /// A tile as it is drawn now, in pixels of the band.
    pub fn tile_rect(&self, index: usize, magnifier: &Magnifier) -> Rect {
        let m = &self.metrics;
        let slot = self.row.slots[index];
        let place = self.placement(index, magnifier);
        let along = slot.centre() + place.shift;
        let half = slot.length * place.scale / 2.0;
        let high = m.tile * place.scale;
        let near = match m.edge {
            Edge::Top | Edge::Left => m.padding,
            Edge::Bottom | Edge::Right => m.padding + m.tile - high,
        };
        let start = self.in_band(along - half, near);
        let end = self.in_band(along + half, near + high);
        Rect {
            left: start.X.round() as i32,
            top: start.Y.round() as i32,
            right: end.X.round() as i32,
            bottom: end.Y.round() as i32,
        }
    }

    /// Only apps are magnified; what lies before and after them makes room.
    fn placement(&self, index: usize, magnifier: &Magnifier) -> Placement {
        let app = self.tiles[index].app;
        let place = app.map(|app| magnifier.placements[app]);
        let mut place = place.unwrap_or(Placement {
            scale: 1.0,
            shift: 0.0,
        });
        place.shift += self.row.aside(index, app.is_some(), magnifier.extension);
        place
    }

    pub fn apply(&mut self, magnifier: &Magnifier) -> Result<()> {
        for (index, tile) in self.tiles.iter().enumerate() {
            let place = self.placement(index, magnifier);
            let along = self.row.slots[index].start + place.shift;
            // The outer visual scales around its middle, which the shift already accounts for.
            tile.outer
                .SetOffset(self.in_band(along, self.metrics.padding))?;
            tile.outer.SetScale(Vector3 {
                X: place.scale,
                Y: place.scale,
                Z: 1.0,
            })?;
        }
        // Whole pixels, so every glass layer agrees on where the pill ends. A bar has no room to grow.
        let grow = if self.metrics.bar {
            0
        } else {
            (magnifier.extension * self.scale).round() as i32
        };
        let mut pill = self.rest;
        if self.metrics.edge.vertical() {
            pill.top -= grow;
            pill.bottom += grow;
        } else {
            pill.left -= grow;
            pill.right += grow;
        }
        if self.glass != Some(pill) {
            self.shape_glass(pill)?;
            self.glass = Some(pill);
        }
        Ok(())
    }

    fn shape_glass(&mut self, pill: Rect) -> Result<()> {
        let vertical = self.metrics.edge.vertical();
        if let Some(glass) = &mut self.lens {
            let lens = &glass.lens;
            let end = lens.end_length();
            let (start, stop, whole) = if vertical {
                (pill.top, pill.bottom, lens.height)
            } else {
                (pill.left, pill.right, lens.width)
            };
            let (before, after) = ((start + end) as f32, (whole - stop + end) as f32);
            if vertical {
                glass.clip.SetTopInset(before)?;
                glass.clip.SetBottomInset(after)?;
            } else {
                glass.clip.SetLeftInset(before)?;
                glass.clip.SetRightInset(after)?;
            }
            glass.straight.SetIsVisible(stop - start > 2 * end)?;
            for ((visual, picture), from) in glass.ends.iter().zip([start, stop - end]) {
                let region = stretch(vertical, pill, from, from + end);
                lens.render(region, pill, &mut glass.pixels);
                self.canvas.upload(picture, region.width(), &glass.pixels)?;
                visual.SetOffset(at(region.left as f32, region.top as f32))?;
            }
        }
        let (width, height) = (pill.width() as f32, pill.height() as f32);
        if let Some((frost, shape)) = &self.frost {
            frost.SetOffset(at(pill.left as f32, pill.top as f32))?;
            frost.SetSize(size(width, height))?;
            shape.SetSize(size(width, height))?;
        }
        self.chrome
            .SetOffset(at(pill.left as f32, pill.top as f32))?;
        self.chrome.SetSize(size(width, height))?;
        for (geometry, inset) in &self.shapes {
            geometry.SetSize(size(width - 2.0 * inset, height - 2.0 * inset))?;
        }
        Ok(())
    }

    /// What DWM draws for this tree, over this wallpaper: a check that needs no window on the screen.
    /// `window` is the part of the band to show.
    pub fn snapshot(&self, lens: &Lens, window: Rect, pump: impl Fn()) -> Result<Vec<u32>> {
        let (width, height) = (window.width(), window.height());
        let mut seen = self.canvas.capture(&self.root, width, height, pump)?;
        let under = (window.top..window.bottom).flat_map(|y| {
            let row = y.clamp(0, lens.height - 1) * lens.width;
            let at = move |x: i32| (row + x.clamp(0, lens.width - 1)) as usize;
            (window.left..window.right).map(move |x| &lens.sharp[at(x)])
        });
        for (over, &under) in seen.iter_mut().zip(under) {
            *over = draw::over(under, *over);
        }
        Ok(seen)
    }
}

fn stops(of: &[(f32, u8)], colour: Color) -> Vec<(f32, Color)> {
    let part = |by: u8| fade(colour, colour.A.checked_div(by).unwrap_or(0));
    of.iter().map(|(at, by)| (*at, part(*by))).collect()
}

/// The light that falls into the glass from its edge.
fn sheen_brush(
    compositor: &Compositor,
    look: &Look,
    metrics: &Metrics,
) -> Result<CompositionLinearGradientBrush> {
    let (x, y) = metrics.edge.point(0.0, 1.0);
    gradient(compositor, &stops(&SHEEN, look.sheen), size(x, y))
}

/// The live backdrop with round corners.
pub fn frosted(
    compositor: &Compositor,
    radius: f32,
) -> Result<(SpriteVisual, CompositionRoundedRectangleGeometry)> {
    let visual = compositor.CreateSpriteVisual()?;
    visual.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
    let geometry = compositor.CreateRoundedRectangleGeometry()?;
    geometry.SetCornerRadius(square(radius))?;
    visual.SetClip(&compositor.CreateGeometricClipWithGeometry(&geometry)?)?;
    Ok((visual, geometry))
}

/// The stretch of a pill between two places along the dock.
fn stretch(vertical: bool, pill: Rect, from: i32, to: i32) -> Rect {
    let mut stretch = pill;
    if vertical {
        (stretch.top, stretch.bottom) = (from, to);
    } else {
        (stretch.left, stretch.right) = (from, to);
    }
    stretch
}

fn square(side: f32) -> Vector2 {
    size(side, side)
}

pub fn size(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

pub fn at(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

/// Colours at shares of the way from the top left corner to `end` (itself in shares of the shape).
fn gradient(
    compositor: &Compositor,
    stops: &[(f32, Color)],
    end: Vector2,
) -> Result<CompositionLinearGradientBrush> {
    let brush = compositor.CreateLinearGradientBrush()?;
    brush.SetStartPoint(square(0.0))?;
    brush.SetEndPoint(end)?;
    for &(offset, colour) in stops {
        let stop = compositor.CreateColorGradientStopWithOffsetAndColor(offset, colour)?;
        brush.ColorStops()?.Append(&stop)?;
    }
    Ok(brush)
}
