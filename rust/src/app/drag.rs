//! What follows the pressed pointer: an app to another place, into a group or off the dock, a tile, the whole dock
//! to another edge, and files from other programs.

use super::*;
use crate::drop::{self, Held};
use crate::flyout::drag_distance;
use crate::look::fade;
use crate::metrics::Metrics;
use crate::paint::Area;
use crate::pins::Pin;
use crate::popup::Popup;
use crate::scene::Aim;

/// Farther away than this (DIP) a pinned app comes off the dock.
const REMOVE_DISTANCE: f32 = 90.0;
const CARRIED_OPACITY: f32 = 0.9;
const REMOVED_OPACITY: f32 = 0.35;
/// How near (in slots) the dragged icon must lie over another to aim at it. Passing it waits until the far side of
/// this zone, so there is room to aim.
const MERGE_ZONE: f32 = 0.25;
/// Resting over an app for so long arms "drop to group".
const MERGE_HOLD_MS: u32 = 400;
/// Moving farther than this (DIP) while aiming starts the rest anew.
const STILL: f32 = 6.0;
/// Files held over a running app bring it forward.
const FILE_HOLD_MS: u32 = 500;
const GHOST_FILL: u8 = 0x38;
const GHOST_LINE: u8 = 0xC0;
const GHOST_LINE_DIP: f32 = 2.0;
/// The glass moves the dock only after a clear pull (DIP).
const MOVE_DISTANCE: f32 = 12.0;

pub(super) enum Drag {
    App(Carried),
    Tile(CarriedTile),
    /// The edge it would go to, if that is another one.
    Dock(Option<Edge>),
}

/// An app on its way. Places count the apps on the dock, offsets are slots.
pub(super) struct Carried {
    /// The row's element of the first app.
    first: usize,
    origin: usize,
    target: usize,
    /// DIP from where it was taken.
    offset: f32,
    pitch: f32,
    /// Which apps it can be grouped with.
    hosts: Vec<bool>,
    aim: Option<usize>,
    armed: bool,
    rest_at: POINT,
}

impl Carried {
    /// Its slot offset when it rests at the target, and the apps then left and right of it.
    fn neighbours(&self) -> (f32, Option<usize>, Option<usize>) {
        let (t, origin) = (self.target, self.origin);
        let left = if t > origin {
            Some(t)
        } else {
            t.checked_sub(1)
        };
        let right = if t >= origin { t + 1 } else { t };
        let right = (right < self.hosts.len()).then_some(right);
        (t as f32 - origin as f32, left, right)
    }

    /// Plain reordering swaps half-way; an app to group with is passed only beyond its zone.
    fn margin(&self, app: usize) -> f32 {
        if self.hosts[app] { MERGE_ZONE } else { -0.5 }
    }

    fn follow(&mut self, slots: f32) {
        loop {
            match self.neighbours() {
                (home, _, Some(right)) if slots > home + 1.0 + self.margin(right) => {
                    self.target += 1
                }
                (home, Some(left), _) if slots < home - 1.0 - self.margin(left) => self.target -= 1,
                _ => return,
            }
        }
    }

    /// The app it lies over closely enough to be grouped with.
    fn over(&self, slots: f32) -> Option<usize> {
        let (home, left, right) = self.neighbours();
        let near = |app: Option<usize>, at: f32| {
            app.filter(|a| self.hosts[*a] && (slots - at).abs() < MERGE_ZONE)
        };
        near(right, home + 1.0).or(near(left, home - 1.0))
    }

    /// How many slots another app makes room.
    fn aside(&self, app: usize) -> f32 {
        if self.origin < app && app <= self.target {
            -1.0
        } else if self.target <= app && app < self.origin {
            1.0
        } else {
            0.0
        }
    }

    /// Where it lands: pins stay among the pins, and other apps have no order of their own.
    fn lands(&self, pinned: usize) -> usize {
        if self.origin < pinned {
            self.target.min(pinned - 1)
        } else if self.target <= pinned {
            self.target
        } else {
            self.origin
        }
    }
}

/// A tile, the apps as one, or a divider.
struct Block {
    id: String,
    elements: std::ops::Range<usize>,
    centre: f32,
}

pub(super) struct CarriedTile {
    blocks: Vec<Block>,
    origin: usize,
    target: usize,
    /// The room it takes, with the space beside it.
    length: f32,
    offset: f32,
}

impl CarriedTile {
    fn follow(&mut self, offset: f32) {
        self.offset = offset;
        let centre = self.blocks[self.origin].centre + offset;
        let before = self.blocks[..self.origin].iter();
        let after = self.blocks[self.origin + 1..].iter();
        let passed = after.filter(|b| centre > b.centre).count();
        self.target = self.origin + passed - before.filter(|b| centre < b.centre).count();
    }

    fn aside(&self, block: usize) -> f32 {
        if block < self.origin && block >= self.target {
            self.length
        } else if block > self.origin && block <= self.target {
            -self.length
        } else {
            0.0
        }
    }
}

/// Only apps go into groups: a folder opens by itself, and groups do not nest.
fn can_join(item: &Item) -> bool {
    !item.is_folder() && !item.is_group()
}

fn can_host(item: &Item) -> bool {
    item.pin.as_ref().is_some_and(|p| !Pin::is_folder(p))
}

impl App {
    fn pinned(&self) -> usize {
        self.items.iter().filter(|i| i.pin.is_some()).count()
    }

    /// The row's element of the first app.
    pub(super) fn first_app(&self) -> Option<usize> {
        let app = |e: &crate::dock::Element| matches!(e.kind, Kind::App(_));
        self.dock.elements.iter().position(app)
    }

    /// The pressed pointer moved.
    pub(super) fn pull(&mut self, at: POINT) -> Result<()> {
        if self.drag.is_some() {
            return self.carry(at);
        }
        let Some(press) = &self.press else {
            return Ok(());
        };
        if let Hit::Tile(tile) = press.hit
            && self.dock.hit(at) != press.hit
        {
            // Letting go out here does nothing.
            self.dock.scene.press(tile, false)?;
        }
        if self.store.now.locked {
            return Ok(());
        }
        let scale = self.dock.screen.scale;
        let (dx, dy) = (at.x - press.at.x, at.y - press.at.y);
        let far = (dx as f32).hypot(dy as f32) / scale;
        let hit = press.hit;
        let wanted = if hit == Hit::Glass {
            MOVE_DISTANCE
        } else {
            drag_distance()
        };
        if far < wanted {
            return Ok(());
        }
        let drag = match hit {
            Hit::Nothing => return Ok(()),
            Hit::Glass => {
                unsafe { SetCursor(LoadCursorW(None, IDC_SIZEALL)?) };
                Drag::Dock(None)
            }
            Hit::Tile(tile) => {
                self.dock.scene.press(tile, false)?;
                let drag = match self.dock.elements[tile].kind {
                    Kind::App(app) => self.take_app(tile, app),
                    _ => match self.take_tile(tile) {
                        Some(tile) => Drag::Tile(tile),
                        None => return Ok(()),
                    },
                };
                self.dock.scene.lift(tile, true)?;
                self.dock.scene.set_opacity(tile, CARRIED_OPACITY)?;
                drag
            }
        };
        self.dock.set_still(true)?;
        self.drag = Some(drag);
        self.carry(at)
    }

    fn take_app(&self, tile: usize, app: usize) -> Drag {
        let m = &self.dock.metrics;
        let joins = can_join(&self.items[app]);
        let hosts = self.items.iter().enumerate();
        Drag::App(Carried {
            first: tile - app,
            origin: app,
            target: app,
            offset: 0.0,
            pitch: m.tile + m.spacing,
            hosts: hosts
                .map(|(i, item)| joins && i != app && can_host(item))
                .collect(),
            aim: None,
            armed: false,
            rest_at: POINT::default(),
        })
    }

    fn take_tile(&self, tile: usize) -> Option<CarriedTile> {
        let (elements, slots) = (&self.dock.elements, &self.dock.row.slots);
        let tiles = &self.store.now.tiles;
        let mut blocks: Vec<Block> = Vec::new();
        let mut i = 0;
        while i < elements.len() {
            let mut end = i + 1;
            let mut id = elements[i].key.clone();
            if matches!(elements[i].kind, Kind::App(_)) {
                while end < elements.len() && matches!(elements[end].kind, Kind::App(_)) {
                    end += 1;
                }
                id = tiles.iter().find(|t| t.kind == "apps")?.id.clone();
            }
            let (start, stop) = (slots[i].start, slots[end - 1].start + slots[end - 1].length);
            // The update button is not one of the user's tiles.
            if tiles.iter().any(|t| t.id == id) {
                blocks.push(Block {
                    id,
                    elements: i..end,
                    centre: (start + stop) / 2.0,
                });
            }
            i = end;
        }
        let origin = blocks.iter().position(|b| b.elements.contains(&tile))?;
        Some(CarriedTile {
            blocks,
            origin,
            target: origin,
            length: slots[tile].length + self.dock.metrics.spacing,
            offset: 0.0,
        })
    }

    fn carry(&mut self, at: POINT) -> Result<()> {
        let Some(start) = self.press.as_ref().map(|p| p.at) else {
            return self.cancel_drag();
        };
        let Some(mut drag) = self.drag.take() else {
            return Ok(());
        };
        let offset = self.dock.along(at) - self.dock.along(start);
        let carried = match &mut drag {
            Drag::App(app) => self.carry_app(app, offset, at),
            Drag::Tile(tile) => self.carry_tile(tile, offset),
            Drag::Dock(edge) => self.carry_dock(edge, at),
        };
        self.drag = Some(drag);
        carried
    }

    fn carry_app(&mut self, app: &mut Carried, offset: f32, at: POINT) -> Result<()> {
        let tile = app.first + app.origin;
        app.offset = offset;
        self.dock.scene.shift(tile, offset, false)?;
        let slots = offset / app.pitch;
        let before = app.target;
        app.follow(slots);
        if app.target != before {
            for other in (0..app.hosts.len()).filter(|o| *o != app.origin) {
                let aside = app.aside(other) * app.pitch;
                self.dock.scene.shift(app.first + other, aside, true)?;
            }
        }
        let outside = self.outside(at);
        let over = if outside { None } else { app.over(slots) };
        self.aim(app, over, at)?;
        let gone = outside && self.items[app.origin].pin.is_some();
        let opacity = if gone {
            REMOVED_OPACITY
        } else {
            CARRIED_OPACITY
        };
        self.dock.scene.set_opacity(tile, opacity)
    }

    /// The rest over another app counts only while the pointer is nearly still: an icon swept across an app on its
    /// way elsewhere never groups.
    fn aim(&mut self, app: &mut Carried, over: Option<usize>, at: POINT) -> Result<()> {
        if over.is_some() && over == app.aim {
            let (dx, dy) = (at.x - app.rest_at.x, at.y - app.rest_at.y);
            let far = (dx as f32).hypot(dy as f32) / self.dock.screen.scale;
            if !app.armed && far > STILL {
                app.rest_at = at;
                set_timer(self.host, REST, MERGE_HOLD_MS);
            }
            return Ok(());
        }
        let scene = &mut self.dock.scene;
        if let Some(old) = app.aim.take() {
            scene.set_drop(app.first + old, Aim::None)?;
            scene.sink(app.first + app.origin, false)?;
        }
        app.armed = false;
        stop_timer(self.host, REST);
        if let Some(new) = over {
            scene.set_drop(app.first + new, Aim::Aimed)?;
            app.aim = Some(new);
            app.rest_at = at;
            set_timer(self.host, REST, MERGE_HOLD_MS);
        }
        Ok(())
    }

    /// The pointer rested where it is.
    pub(super) fn rested(&mut self) -> Result<()> {
        stop_timer(self.host, REST);
        if let Some(key) = &self.files_over {
            let window = self.find(key).and_then(|i| i.windows.first());
            if let Some(handle) = window.map(|w| w.handle) {
                self.activator.activate(handle);
            }
            return Ok(());
        }
        if let Some(Drag::App(app)) = &mut self.drag
            && let Some(aim) = app.aim
        {
            app.armed = true;
            let scene = &mut self.dock.scene;
            scene.set_drop(app.first + aim, Aim::Armed)?;
            scene.sink(app.first + app.origin, true)?;
        }
        Ok(())
    }

    fn outside(&self, at: POINT) -> bool {
        let pill = self.dock.pill();
        let far = match self.dock.metrics.edge {
            Edge::Bottom => pill.top - at.y,
            Edge::Top => at.y - pill.bottom,
            Edge::Left => at.x - pill.right,
            Edge::Right => pill.left - at.x,
        };
        far as f32 / self.dock.screen.scale > REMOVE_DISTANCE
    }

    fn carry_tile(&mut self, tile: &mut CarriedTile, offset: f32) -> Result<()> {
        let before = tile.target;
        tile.follow(offset);
        let scene = &self.dock.scene;
        scene.shift(tile.blocks[tile.origin].elements.start, offset, false)?;
        if tile.target == before {
            return Ok(());
        }
        for (i, block) in tile.blocks.iter().enumerate() {
            if i != tile.origin {
                for element in block.elements.clone() {
                    scene.shift(element, tile.aside(i), true)?;
                }
            }
        }
        Ok(())
    }

    fn carry_dock(&mut self, wanted: &mut Option<Edge>, at: POINT) -> Result<()> {
        let m = self.dock.metrics;
        let near = nearest_edge(self.dock.screen.whole, at);
        let edge = (near != m.edge).then_some(near);
        if edge == *wanted {
            return Ok(());
        }
        *wanted = edge;
        let Some(edge) = edge else {
            if let Some(ghost) = &mut self.ghost {
                ghost.hide();
            }
            return Ok(());
        };
        let at = self.dock.rest_on(edge, self.store.now.max_length_percent);
        let ghost = match &mut self.ghost {
            Some(ghost) => ghost,
            none => none.insert(self.dock.popup("GlassDock Ghost")?),
        };
        let scale = self.dock.screen.scale;
        draw_ghost(ghost, &self.painter, &self.dock.look, &m, at, scale)?;
        ghost.show((at.left, at.top))
    }

    /// The button went up after a drag.
    pub(super) fn let_go(&mut self, at: POINT) -> Result<()> {
        let Some(drag) = self.drag.take() else {
            return Ok(());
        };
        stop_timer(self.host, REST);
        self.press = None;
        self.dock.set_still(false)?;
        let done = match drag {
            Drag::App(app) => self.drop_app(app, at),
            Drag::Tile(tile) => self.drop_tile(tile),
            Drag::Dock(edge) => {
                self.ghost = None;
                match edge {
                    Some(edge) => self.act(Action::MoveDock(edge)),
                    None => Ok(()),
                }
            }
        };
        // Windows may have come and gone meanwhile.
        done.and_then(|()| self.refresh())
    }

    fn drop_app(&mut self, app: Carried, at: POINT) -> Result<()> {
        let item = self.items[app.origin].clone();
        let key = crate::dock::app_key(&item.key);
        let was = self.dock.row.slots[app.first + app.origin].start + app.offset;
        self.release_tiles(app.first + app.origin)?;
        if let Some(aim) = app.aim {
            self.dock.scene.set_drop(app.first + aim, Aim::None)?;
        }
        let host = app.aim.filter(|_| app.armed);
        let lands = app.lands(self.pinned());
        match (&item.pin, host) {
            (pin, Some(host)) => {
                let into = self.items[host].pin.as_ref().map(|p| p.id.clone());
                let pin = pin.as_ref().map(|p| p.id.clone());
                if let Some(into) = into {
                    self.change(|all| {
                        let app = match pin {
                            Some(id) => pins::remove(all, &id),
                            None => Some(item.to_pin()),
                        };
                        if let Some(app) = app {
                            pins::merge(all, app, &into);
                        }
                    })?;
                }
            }
            (Some(_), None) if self.outside(at) => return self.act(Action::Unpin(item.key)),
            (Some(pin), None) if lands != app.origin => {
                self.change(|all| pins::move_to(all, &pin.id, lands))?
            }
            (None, None) if lands != app.origin => {
                let pin = item.to_pin();
                self.change(|all| pins::insert(all, lands, pin))?
            }
            _ => log::info(format!(
                "{key} was pulled, not clicked, and stays where it was"
            )),
        }
        self.settle(&key, was)
    }

    fn drop_tile(&mut self, tile: CarriedTile) -> Result<()> {
        let element = tile.blocks[tile.origin].elements.start;
        let key = self.dock.elements[element].key.clone();
        let was = self.dock.row.slots[element].start + tile.offset;
        self.release_tiles(element)?;
        if tile.target != tile.origin {
            let mut order: Vec<String> = tile.blocks.into_iter().map(|b| b.id).collect();
            let moved = order.remove(tile.origin);
            order.insert(tile.target, moved);
            self.change(|all| pins::reorder_tiles(all, &order))?;
        }
        self.settle(&key, was)
    }

    /// The dragged tile lies down and the others are back in their slots.
    fn release_tiles(&mut self, dragged: usize) -> Result<()> {
        let scene = &self.dock.scene;
        for i in (0..self.dock.elements.len()).filter(|i| *i != dragged) {
            scene.shift(i, 0.0, false)?;
        }
        scene.sink(dragged, false)?;
        scene.lift(dragged, false)?;
        scene.set_opacity(dragged, 1.0)
    }

    /// Glides from where it was let go to its slot.
    fn settle(&mut self, key: &str, was: f32) -> Result<()> {
        let Some(tile) = self.dock.index_of(key) else {
            return Ok(());
        };
        let from = was - self.dock.row.slots[tile].start;
        self.dock.scene.shift(tile, from, false)?;
        self.dock.scene.shift(tile, 0.0, true)
    }

    /// Something took the pointer away.
    pub(super) fn cancel_drag(&mut self) -> Result<()> {
        self.press = None;
        let Some(drag) = self.drag.take() else {
            return Ok(());
        };
        stop_timer(self.host, REST);
        self.dock.set_still(false)?;
        let dragged = match drag {
            Drag::App(app) => {
                if let Some(aim) = app.aim {
                    self.dock.scene.set_drop(app.first + aim, Aim::None)?;
                }
                Some(app.first + app.origin)
            }
            Drag::Tile(tile) => Some(tile.blocks[tile.origin].elements.start),
            Drag::Dock(_) => {
                self.ghost = None;
                None
            }
        };
        if let Some(dragged) = dragged {
            let scene = &self.dock.scene;
            for i in 0..self.dock.elements.len() {
                scene.shift(i, 0.0, true)?;
            }
            scene.sink(dragged, false)?;
            scene.lift(dragged, false)?;
            scene.set_opacity(dragged, 1.0)?;
        }
        self.refresh()
    }

    // ---- files from other programs ------------------------------------------------------------------

    pub(super) fn hold_files(&mut self, held: Held) -> Result<()> {
        self.places.files = matches!(held, Held::Over(_));
        if self.files_at_edge()? {
            drop::answer(false);
            return Ok(());
        }
        match held {
            Held::Over(at) => self.files_at(at),
            Held::Left => self.end_files(),
            Held::Dropped(at, files) => {
                let place = self.insert_at(at);
                self.end_files()?;
                let mut found = Vec::new();
                for file in files {
                    match pins::from_path(Path::new(&file)) {
                        Some(pin) => found.push(pin),
                        None => log::warn(format!("{file} cannot be pinned")),
                    }
                }
                if found.is_empty() {
                    return Ok(());
                }
                self.change(|all| {
                    for (i, pin) in found.into_iter().enumerate() {
                        pins::insert(all, place + i, pin);
                    }
                })
            }
        }
    }

    fn end_files(&mut self) -> Result<()> {
        drop::answer(false);
        if self.files_over.take().is_some() {
            stop_timer(self.host, REST);
        }
        self.dock.scene.mark_drop(None)
    }

    fn files_at(&mut self, at: POINT) -> Result<()> {
        if self.store.now.locked {
            return self.end_files();
        }
        if let Hit::Tile(tile) = self.dock.hit(at)
            && let Kind::App(app) = self.dock.elements[tile].kind
            && !self.items[app].windows.is_empty()
        {
            drop::answer(false);
            let key = &self.items[app].key;
            if self.files_over.as_ref() != Some(key) {
                self.files_over = Some(key.clone());
                set_timer(self.host, REST, FILE_HOLD_MS);
            }
            return self.dock.scene.mark_drop(None);
        }
        self.end_files()?;
        drop::answer(true);
        let (row, m) = (&self.dock.row, &self.dock.metrics);
        let place = self.insert_at(at);
        let along = match self.first_app() {
            None => row.apps.0,
            Some(first) if place < self.items.len() => {
                row.slots[first + place].start - m.spacing / 2.0
            }
            Some(first) => {
                let last = &row.slots[first + self.items.len() - 1];
                last.start + last.length + m.spacing / 2.0
            }
        };
        self.dock.scene.mark_drop(Some(along))
    }

    /// The place among the pins for something dropped here.
    fn insert_at(&self, at: POINT) -> usize {
        let Some(first) = self.first_app() else {
            return 0;
        };
        let along = self.dock.along(at);
        let slots = &self.dock.row.slots[first..first + self.items.len()];
        let before = slots.iter().filter(|s| s.centre() <= along).count();
        before.min(self.pinned())
    }
}

/// The screen's diagonals split it into four triangles, one for each edge.
fn nearest_edge(screen: Rect, at: POINT) -> Edge {
    let share = |v: i32, from: i32, size: i32| ((v - from) as f32 / size as f32).clamp(0.0, 1.0);
    let x = share(at.x, screen.left, screen.width());
    let y = share(at.y, screen.top, screen.height());
    let edges = [
        (Edge::Left, x),
        (Edge::Right, 1.0 - x),
        (Edge::Top, y),
        (Edge::Bottom, 1.0 - y),
    ];
    let nearest = edges.into_iter().min_by(|a, b| a.1.total_cmp(&b.1));
    nearest.map_or(Edge::Bottom, |(edge, _)| edge)
}

fn draw_ghost(
    ghost: &mut Popup,
    painter: &Painter,
    look: &Look,
    m: &Metrics,
    at: Rect,
    scale: f32,
) -> Result<()> {
    let (w, h) = (at.width(), at.height());
    let pixels = painter.paint(w, h, scale, |page| {
        let whole = Area::new(0.0, 0.0, w as f32 / scale, h as f32 / scale);
        let radius = m.radius.min(whole.h / 2.0).min(whole.w / 2.0);
        page.fill(whole, radius, fade(look.accent, GHOST_FILL))?;
        page.outline(whole, radius, GHOST_LINE_DIP, fade(look.accent, GHOST_LINE))
    })?;
    ghost.draw(w, h, &pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn carried(origin: usize, hosts: &[bool]) -> Carried {
        Carried {
            first: 0,
            origin,
            target: origin,
            offset: 0.0,
            pitch: 10.0,
            hosts: hosts.to_vec(),
            aim: None,
            armed: false,
            rest_at: POINT::default(),
        }
    }

    #[test]
    fn plain_neighbours_swap_half_way() {
        let mut app = carried(1, &[false; 4]);
        app.follow(0.4);
        assert_eq!(app.target, 1);
        app.follow(0.6);
        assert_eq!((app.target, app.aside(2), app.aside(3)), (2, -1.0, 0.0));
        app.follow(9.0);
        assert_eq!(app.target, 3);
        app.follow(-9.0);
        assert_eq!((app.target, app.aside(0), app.aside(2)), (0, 1.0, 0.0));
    }

    #[test]
    fn an_app_to_group_with_is_aimed_at_before_it_is_passed() {
        let mut app = carried(0, &[false, true, true]);
        app.follow(0.9);
        assert_eq!((app.target, app.over(0.9)), (0, Some(1)));
        app.follow(1.3);
        assert_eq!((app.target, app.over(1.3)), (1, None));
        app.follow(1.9);
        assert_eq!(app.over(1.9), Some(2));
        // And back over the one it passed, which now lies on its left.
        app.follow(0.1);
        assert_eq!((app.target, app.over(0.1)), (1, Some(1)));
    }

    #[test]
    fn pins_stay_among_pins_and_others_have_no_order() {
        let lands = |origin, target| {
            let mut app = carried(origin, &[false; 6]);
            app.target = target;
            app.lands(3)
        };
        assert_eq!((lands(0, 2), lands(0, 5)), (2, 2));
        assert_eq!((lands(4, 1), lands(4, 3), lands(4, 5)), (1, 3, 4));
    }

    #[test]
    fn tiles_pass_each_other_by_their_middles() {
        let block = |centre| Block {
            id: String::new(),
            elements: 0..1,
            centre,
        };
        let mut tile = CarriedTile {
            blocks: vec![block(10.0), block(50.0), block(100.0), block(140.0)],
            origin: 1,
            target: 1,
            length: 20.0,
            offset: 0.0,
        };
        tile.follow(60.0);
        assert_eq!((tile.target, tile.aside(2), tile.aside(0)), (2, -20.0, 0.0));
        tile.follow(-45.0);
        assert_eq!((tile.target, tile.aside(2), tile.aside(0)), (0, 0.0, 20.0));
    }

    #[test]
    fn the_diagonals_decide_the_edge() {
        let screen = Rect::sized(1000, 500);
        let edge = |x, y| nearest_edge(screen, POINT { x, y });
        assert_eq!(edge(500, 480), Edge::Bottom);
        assert_eq!(edge(60, 250), Edge::Left);
        assert_eq!(edge(950, 240), Edge::Right);
        assert_eq!(edge(500, 10), Edge::Top);
    }
}
