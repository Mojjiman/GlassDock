//! The name shown next to what the pointer is on.

use crate::canvas::Canvas;
use crate::lens::Rect;
use crate::look::{INK, WHITE, argb};
use crate::metrics::Edge;
use crate::paint::{Area, Painter, Wrap, plain};
use crate::popup::Popup;
use crate::window::{CLICK_THROUGH, PICTURE, Role};
use windows::UI::Composition::Compositor;
use windows::Win32::Foundation::HWND;
use windows::core::Result;

const SIZE: f32 = 12.0;
const PADDING: (f32, f32) = (11.0, 5.0);
const RADIUS: f32 = 8.0;
/// Between the label and what it names.
const GAP: f32 = 6.0;
/// It stays this far from the screen's ends.
const MARGIN: f32 = 4.0;
const MAX_WIDTH: f32 = 400.0;

pub struct Label {
    popup: Popup,
}

impl Label {
    pub fn new(compositor: &Compositor, canvas: &Canvas, owner: HWND) -> Result<Self> {
        let style = PICTURE | CLICK_THROUGH;
        let name = "GlassDock Label";
        let popup = Popup::new(compositor, canvas, Role::Picture, name, style, Some(owner))?;
        Ok(Self { popup })
    }

    /// Each line of the text is cut at the greatest width.
    pub fn draw(&mut self, painter: &Painter, dark: bool, text: &str, scale: f32) -> Result<()> {
        let (back, ink) = if dark {
            (argb(0xE6, 0x24, 0x24, 0x28), WHITE)
        } else {
            (argb(0xEE, 0xFA, 0xFA, 0xFA), INK)
        };
        let lines = text.lines().take(MAX_LINES);
        let lines = lines.map(|line| painter.text(line, plain(SIZE), MAX_WIDTH, Wrap::Cut));
        let lines: Vec<_> = lines.collect::<Result<_>>()?;
        let wide = lines.iter().map(|l| l.width).fold(0.0, f32::max);
        let high: f32 = lines.iter().map(|l| l.height).sum();
        let (px, py) = PADDING;
        let (w, h) = (wide + 2.0 * px, high + 2.0 * py);
        let (w, h) = ((w * scale).ceil() as i32, (h * scale).ceil() as i32);
        let whole = Area::new(0.0, 0.0, w as f32 / scale, h as f32 / scale);
        let pixels = painter.paint(w, h, scale, |page| {
            page.fill(whole, RADIUS, back)?;
            page.outline(whole, RADIUS, 1.0, argb(0x30, 0x80, 0x80, 0x80))?;
            let mut y = py;
            for line in &lines {
                page.text(line, px, y, ink)?;
                y += line.height;
            }
            Ok(())
        })?;
        self.popup.draw(w, h, &pixels)
    }

    /// Next to this part of the screen, away from the edge.
    pub fn show(&mut self, beside: Rect, edge: Edge, screen: Rect, scale: f32) -> Result<()> {
        let (w, h) = self.popup.size();
        let px = |dip: f32| (dip * scale).round() as i32;
        let (gap, margin) = (px(GAP), px(MARGIN));
        let centred = |middle: i32, size: i32, from: i32, to: i32| {
            let least = from + margin;
            (middle - size / 2).clamp(least, (to - size - margin).max(least))
        };
        let x = centred(
            (beside.left + beside.right) / 2,
            w,
            screen.left,
            screen.right,
        );
        let y = centred(
            (beside.top + beside.bottom) / 2,
            h,
            screen.top,
            screen.bottom,
        );
        self.popup.show(match edge {
            Edge::Bottom => (x, beside.top - h - gap),
            Edge::Top => (x, beside.bottom + gap),
            Edge::Left => (beside.right + gap, y),
            Edge::Right => (beside.left - w - gap, y),
        })
    }

    pub fn shown(&self) -> bool {
        self.popup.shown()
    }

    pub fn hide(&mut self) {
        self.popup.hide();
    }
}

const MAX_LINES: usize = 8;
