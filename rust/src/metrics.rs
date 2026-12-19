//! Dock geometry and the magnification maths, the same as the C# dock's `DockMetrics`. Lengths are DIP.

use crate::lens::Rect;
use std::time::Duration;

const CELL_GAP_FRACTION: f32 = 0.05;
const CELL_CORNER_FRACTION: f32 = 0.24;
const CELL_ICON_FRACTION: f32 = 0.72;
/// A group's icon is a plate holding several apps; at app size each one would be tiny.
const GROUP_ICON_FRACTION: f32 = 0.96;
const EASE_TIME_MS: f32 = 18.0;
const SETTLE_EPSILON: f32 = 0.002;

/// The screen edge the dock sits on. Left and right lay it out from top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Bottom,
    Top,
    Left,
    Right,
}

impl Edge {
    pub fn parse(name: &str) -> Self {
        match name {
            "top" => Self::Top,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Bottom,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Left => "left",
            Self::Right => "right",
            Self::Bottom => "bottom",
        }
    }

    pub fn vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    /// 1 where "away from the screen edge" is towards larger coordinates.
    pub fn away(self) -> f32 {
        match self {
            Self::Top | Self::Left => 1.0,
            Self::Bottom | Self::Right => -1.0,
        }
    }

    /// Along the dock and across it, turned into x and y.
    pub fn point(self, along: f32, across: f32) -> (f32, f32) {
        if self.vertical() {
            (across, along)
        } else {
            (along, across)
        }
    }

    /// The part of `whole` that lies within `thickness` of this edge.
    pub fn strip(self, whole: Rect, thickness: i32) -> Rect {
        let mut strip = whole;
        match self {
            Self::Bottom => strip.top = whole.bottom - thickness,
            Self::Top => strip.bottom = whole.top + thickness,
            Self::Left => strip.right = whole.left + thickness,
            Self::Right => strip.left = whole.right - thickness,
        }
        strip
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    /// The chosen icon size, which glyphs and texts go by.
    pub icon: f32,
    pub tile: f32,
    pub spacing: f32,
    pub padding: f32,
    pub edge_gap: f32,
    /// Between the pill and the windows that stop at it.
    pub reserve_gap: f32,
    pub radius: f32,
    /// 1 when magnification is off.
    pub max_scale: f32,
    pub range_items: f32,
    pub edge: Edge,
    /// Along the whole edge instead of a pill.
    pub bar: bool,
}

impl Metrics {
    pub fn pill(&self) -> f32 {
        self.tile + 2.0 * self.padding
    }

    /// The outline around a running app's icon.
    pub fn cell(&self) -> f32 {
        self.tile * (1.0 - 2.0 * CELL_GAP_FRACTION)
    }

    pub fn cell_radius(&self) -> f32 {
        self.tile * CELL_CORNER_FRACTION
    }

    pub fn app_icon(&self, group: bool) -> f32 {
        let share = if group {
            GROUP_ICON_FRACTION
        } else {
            CELL_ICON_FRACTION
        };
        (self.cell() * share).round()
    }

    /// Icons drawn for the one fit the other.
    pub fn same_icons(&self, other: &Self) -> bool {
        (self.tile, self.max_scale) == (other.tile, other.max_scale)
    }

    /// How far a magnified icon can stick out of the pill.
    pub fn headroom(&self) -> f32 {
        (self.max_scale - 1.0) * self.tile
    }

    /// The most the pill can ever grow on one side.
    pub fn max_extension(&self) -> f32 {
        self.headroom() * (self.range_items + 1.0) / 2.0
    }

    /// The strip of the screen that maximized windows leave to the dock.
    pub fn reserved(&self) -> f32 {
        self.edge_gap + self.pill() + self.reserve_gap
    }
}

/// A place in the row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// A tile of this length; apps are magnified and are all one tile long.
    App,
    Tile(f32),
    /// Between groups of tiles. In a bar, what follows goes to its far end.
    Divider,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub start: f32,
    pub length: f32,
}

impl Slot {
    pub fn centre(&self) -> f32 {
        self.start + self.length / 2.0
    }
}

/// Where every part lies while nothing is magnified, from the pill's start.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub slots: Vec<Slot>,
    /// Where the apps start and end (the same place when there are none).
    pub apps: (f32, f32),
    pub length: f32,
    /// Where a bar's far group starts, and whether the apps are in it.
    far: Option<(usize, bool)>,
    bar: bool,
}

impl Row {
    /// `apps_at` is the place of the apps among `parts`; `whole` the length of a bar.
    pub fn new(m: &Metrics, parts: &[Part], apps_at: usize, whole: f32) -> Self {
        let mut at = m.padding;
        let mut apps = None;
        let mut far = None;
        let mut slots = Vec::with_capacity(parts.len());
        for (i, part) in parts.iter().enumerate() {
            if i == apps_at {
                apps = Some(at);
            }
            let (margin, length) = match part {
                Part::App => (m.spacing / 2.0, m.tile),
                Part::Tile(length) => (m.spacing / 2.0, *length),
                Part::Divider if m.bar => {
                    far.get_or_insert(i);
                    (0.0, 0.0)
                }
                Part::Divider => (m.spacing, 1.0),
            };
            slots.push(Slot {
                start: at + margin,
                length,
            });
            at += length + 2.0 * margin;
        }
        let start = apps.unwrap_or(at);
        let count = parts.iter().filter(|p| **p == Part::App).count();
        let mut apps = (start, start + count as f32 * (m.tile + m.spacing));
        let mut length = at + m.padding;
        if m.bar {
            if let Some(first) = far {
                let shift = whole - length;
                for slot in &mut slots[first..] {
                    slot.start += shift;
                }
                if apps_at > first {
                    apps = (apps.0 + shift, apps.1 + shift);
                }
            }
            length = whole;
        }
        Self {
            slots,
            apps,
            length,
            far: far.map(|first| (first, apps_at > first)),
            bar: m.bar,
        }
    }

    /// How far a tile moves when the magnified apps take `extension` more room on each side. A pill grows with
    /// them; a bar cannot, so there its groups stay where they begin or end.
    pub fn aside(&self, index: usize, app: bool, extension: f32) -> f32 {
        let before = self.slots[index].start < self.apps.0;
        if !self.bar {
            return match (app, before) {
                (true, _) => 0.0,
                (false, true) => -extension,
                (false, false) => extension,
            };
        }
        let (first, apps_far) = self.far.unwrap_or((self.slots.len(), false));
        let lean = if apps_far { -extension } else { extension };
        if app {
            lean
        } else if (index >= first) == apps_far && before == apps_far {
            2.0 * lean
        } else {
            0.0
        }
    }
}

/// Where one tile goes: its scale and its shift along the dock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub scale: f32,
    pub shift: f32,
}

const REST: Placement = Placement {
    scale: 1.0,
    shift: 0.0,
};

/// Moves the apps; everything else only makes room.
pub struct Magnifier {
    metrics: Metrics,
    /// The apps' centres from the pill's start while nothing is magnified.
    centres: Vec<f32>,
    pub placements: Vec<Placement>,
    /// How far the pill grows past each of its ends.
    pub extension: f32,
}

impl Magnifier {
    pub fn new(metrics: Metrics) -> Self {
        Self {
            metrics,
            centres: Vec::new(),
            placements: Vec::new(),
            extension: 0.0,
        }
    }

    pub fn metrics(&self) -> &Metrics {
        &self.metrics
    }

    pub fn set_centres(&mut self, centres: Vec<f32>) {
        self.placements.resize(centres.len(), REST);
        self.centres = centres;
    }

    /// Moves every app towards its target; `pointer` is measured from the unmagnified pill's start.
    /// Returns true while something still moves.
    pub fn step(&mut self, pointer: Option<f32>, elapsed: Duration) -> bool {
        let m = self.metrics;
        let ease = ease_share(elapsed);
        let range = m.range_items * (m.tile + m.spacing);
        let mut moving = false;
        let mut total = 0.0;
        for (centre, place) in self.centres.iter().zip(&mut self.placements) {
            let target = pointer.map_or(1.0, |p| magnify_scale(centre - p, range, m.max_scale));
            let next = place.scale + (target - place.scale) * ease;
            place.scale = if (target - next).abs() < SETTLE_EPSILON {
                target
            } else {
                moving = true;
                next
            };
            total += (place.scale - 1.0) * m.tile;
        }
        let mut before = 0.0;
        for place in &mut self.placements {
            let extra = (place.scale - 1.0) * m.tile;
            let after = total - before - extra;
            place.shift = (before - after) / 2.0;
            before += extra;
        }
        self.extension = total / 2.0;
        moving
    }
}

fn magnify_scale(distance: f32, range: f32, max_scale: f32) -> f32 {
    let c = ((distance / range).clamp(-1.0, 1.0) * std::f32::consts::FRAC_PI_2)
        .cos()
        .max(0.0);
    1.0 + (max_scale - 1.0) * c * c
}

/// Share of the way to the target covered in `elapsed`, however many frames that took.
fn ease_share(elapsed: Duration) -> f32 {
    1.0 - (-(elapsed.as_secs_f32() * 1000.0) / EASE_TIME_MS).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bar_keeps_its_ends_and_a_pill_grows() {
        let parts = [
            Part::Tile(50.0),
            Part::App,
            Part::Tile(50.0),
            Part::Divider,
            Part::Tile(50.0),
        ];
        let asides = |m: &Metrics| {
            let row = Row::new(m, &parts, 1, 1000.0);
            let aside = |i| row.aside(i, parts[i] == Part::App, 10.0);
            [0, 1, 2, 4].map(aside)
        };
        assert_eq!(asides(&M), [-10.0, 0.0, 10.0, 10.0]);
        assert_eq!(asides(&Metrics { bar: true, ..M }), [0.0, 10.0, 20.0, 0.0]);
    }

    const M: Metrics = Metrics {
        icon: 40.0,
        reserve_gap: 6.0,
        edge: Edge::Bottom,
        bar: false,
        tile: 52.0,
        spacing: 6.0,
        padding: 8.0,
        edge_gap: 8.0,
        radius: 28.0,
        max_scale: 1.5,
        range_items: 2.5,
    };

    fn magnifier(metrics: Metrics) -> Magnifier {
        let mut m = Magnifier::new(metrics);
        m.set_centres(centres());
        m
    }

    fn centres() -> Vec<f32> {
        let row = Row::new(&M, &[Part::App; 20], 0, 0.0);
        row.slots.iter().map(Slot::centre).collect()
    }

    #[test]
    fn a_row_holds_tiles_dividers_and_apps() {
        let parts = [
            Part::Tile(52.0),
            Part::App,
            Part::App,
            Part::Divider,
            Part::Tile(80.0),
        ];
        let row = Row::new(&M, &parts, 1, 0.0);
        assert_eq!(
            row.slots[0],
            Slot {
                start: 11.0,
                length: 52.0
            }
        );
        assert_eq!(row.apps, (66.0, 182.0));
        assert_eq!(
            row.slots[3],
            Slot {
                start: 188.0,
                length: 1.0
            }
        );
        assert_eq!(row.length, 8.0 + 58.0 * 3.0 + 13.0 + 86.0 + 8.0);
    }

    #[test]
    fn a_bar_puts_the_rest_at_its_far_end() {
        let bar = Metrics { bar: true, ..M };
        let parts = [Part::App, Part::Divider, Part::Tile(80.0)];
        let row = Row::new(&bar, &parts, 0, 1000.0);
        assert_eq!(row.slots[0].start, 11.0);
        assert_eq!(row.slots[2].start + 80.0 + 3.0 + 8.0, 1000.0);
        assert_eq!((row.apps, row.length), ((8.0, 66.0), 1000.0));
    }

    fn settled(pointer: Option<f32>) -> Magnifier {
        let mut m = magnifier(M);
        while m.step(pointer, Duration::from_millis(7)) {}
        m
    }

    #[test]
    fn icon_under_the_pointer_is_largest_and_stays_put() {
        let m = settled(Some(centres()[10]));
        assert_eq!(m.placements[10].scale, M.max_scale);
        assert!(m.placements[10].shift.abs() < 0.01);
        assert_eq!(m.placements[0].scale, 1.0);
        assert!((m.placements[0].shift + m.extension).abs() < 0.01);
    }

    #[test]
    fn icons_never_overlap_and_stay_inside_the_pill() {
        for step in 0..120 {
            let m = settled(Some(step as f32 * 10.0));
            let edges: Vec<_> = m
                .placements
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let half = p.scale * M.tile / 2.0;
                    let at = centres()[i] + p.shift;
                    (at - half, at + half)
                })
                .collect();
            for pair in edges.windows(2) {
                assert!((pair[1].0 - pair[0].1 - M.spacing).abs() < 0.01);
            }
            let start = M.padding + M.spacing / 2.0;
            assert!((edges[0].0 - (start - m.extension)).abs() < 0.01);
            assert!(m.extension <= M.max_extension());
        }
    }

    #[test]
    fn easing_does_not_depend_on_the_frame_rate() {
        let (mut fast, mut slow) = (magnifier(M), magnifier(M));
        for _ in 0..4 {
            fast.step(Some(300.0), Duration::from_millis(5));
        }
        slow.step(Some(300.0), Duration::from_millis(20));
        assert!((fast.extension - slow.extension).abs() < 0.2);
    }

    #[test]
    fn leaving_puts_everything_back() {
        let mut m = settled(Some(500.0));
        while m.step(None, Duration::from_millis(7)) {}
        assert_eq!(m.extension, 0.0);
        assert!(
            m.placements
                .iter()
                .all(|p| p.scale == 1.0 && p.shift == 0.0)
        );
    }

    #[test]
    fn nothing_moves_with_magnification_off() {
        let mut m = magnifier(Metrics {
            max_scale: 1.0,
            ..M
        });
        assert!(!m.step(Some(100.0), Duration::from_millis(7)));
        assert!(m.placements.iter().all(|p| *p == REST));
    }
}
