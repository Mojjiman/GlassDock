//! The dock's small pictures drawn on the CPU: the cell around a running app, its indicator and a group's plate.
//! Pixels are premultiplied BGRA.

use crate::lens::Shape;
use crate::shell::Icon;
use windows::UI::Color;

const CELL_EDGE_DIP: f32 = 1.0;
/// Alphas of the black at a cell's top edge and the white at its bottom edge: the icon looks pressed into the glass.
const CELL_SHADE: (f32, f32) = (28.0, 48.0);
const CELL_SHADE_ACTIVE: (f32, f32) = (44.0, 80.0);

// A group's plate, in shares of its size.
const PLATE_RADIUS: f32 = 0.24;
const PLATE_PAD: f32 = 0.06;
const PLATE_GAP: f32 = 0.04;
/// Half the C# dock's pen: the plate's outline cuts off the other half.
const PLATE_EDGE: f32 = 0.0075;
const PLATE_FILL_ALPHA: f32 = 56.0;
const PLATE_EDGE_ALPHA: f32 = 96.0;

/// A rounded rectangle; `paint` gives alpha (0-255) and colour for a distance from the outline (negative inside)
/// and a height (0 at the top, 1 at the bottom).
fn rounded(
    width: i32,
    height: i32,
    radius: f32,
    paint: impl Fn(f32, f32) -> (f32, Color),
) -> Vec<u32> {
    let (hx, hy) = (width as f32 / 2.0, height as f32 / 2.0);
    let r = radius.min(hx.min(hy));
    let shape = Shape { hx, hy, r };
    let pixel = |x: i32, y: i32| {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let d = shape.distance(px - hx, py - hy);
        let (alpha, c) = paint(d, py / height as f32);
        let alpha = alpha * (0.5 - d).clamp(0.0, 1.0);
        let channel = |v: u8| (v as f32 * alpha / 255.0 + 0.5) as u32;
        ((alpha + 0.5) as u32) << 24 | channel(c.R) << 16 | channel(c.G) << 8 | channel(c.B)
    };
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| pixel(x, y))
        .collect()
}

fn grey(v: u8) -> Color {
    Color {
        A: 255,
        R: v,
        G: v,
        B: v,
    }
}

/// How much of a pixel lies in the band of `thickness` inside the outline.
fn edge(distance: f32, thickness: f32) -> f32 {
    (distance + thickness + 0.5).clamp(0.0, 1.0)
}

/// The outline around a running app's icon.
pub fn cell(size: i32, radius: f32, scale: f32, active: bool) -> Vec<u32> {
    let (top, bottom) = if active {
        CELL_SHADE_ACTIVE
    } else {
        CELL_SHADE
    };
    rounded(size, size, radius, |d, y| {
        let alpha = (top + (bottom - top) * y) * edge(d, CELL_EDGE_DIP * scale);
        (alpha, grey((255.0 * y) as u8))
    })
}

pub fn bar(width: i32, height: i32, colour: Color) -> Vec<u32> {
    let alpha = colour.A as f32;
    rounded(width, height, height as f32 / 2.0, |_, _| (alpha, colour))
}

/// A group's icon: its first apps on a glass plate. `icon` draws app number n at the given size.
pub fn collage(size: i32, count: usize, icon: impl Fn(usize, i32) -> Option<Icon>) -> Icon {
    let whole = size as f32;
    let mut pixels = rounded(size, size, PLATE_RADIUS * whole, |d, _| {
        let line = PLATE_EDGE_ALPHA * edge(d, PLATE_EDGE * whole);
        let alpha = line + PLATE_FILL_ALPHA * (1.0 - line / 255.0);
        (alpha, grey(255))
    });
    for i in 0..count {
        let (x, y, side) = slot(i, count);
        let px = |share: f32| (share * whole).round() as i32;
        if let Some(icon) = icon(i, px(side)) {
            blend(&mut pixels, size, &icon, px(x), px(y));
        }
    }
    Icon { pixels, size }
}

/// Where item `i` of `count` goes (left, top, side): a 2×2 grid for four, two side by side in the middle for two,
/// two over one for three, one large for one, so a small group does not leave half the plate empty.
fn slot(i: usize, count: usize) -> (f32, f32, f32) {
    let side = (1.0 - 2.0 * PLATE_PAD - PLATE_GAP) / 2.0;
    let middle = (1.0 - side) / 2.0;
    let place = |n: usize| PLATE_PAD + n as f32 * (side + PLATE_GAP);
    let (column, row) = (place(i % 2), place(i / 2));
    match count {
        1 => (PLATE_PAD, PLATE_PAD, 1.0 - 2.0 * PLATE_PAD),
        2 => (column, middle, side),
        3 if i == 2 => (middle, row, side),
        _ => (column, row, side),
    }
}

fn blend(under: &mut [u32], width: i32, over: &Icon, left: i32, top: i32) {
    for (row, line) in over.pixels.chunks_exact(over.size as usize).enumerate() {
        let start = ((top + row as i32) * width + left) as usize;
        for (below, &above) in under[start..].iter_mut().zip(line) {
            *below = self::over(*below, above);
        }
    }
}

/// One premultiplied pixel over another.
pub fn over(under: u32, above: u32) -> u32 {
    let rest = 255 - (above >> 24);
    (0..4).fold(0, |c, k| {
        let channel = |p: u32| p >> (8 * k) & 0xFF;
        let sum = channel(above) + (channel(under) * rest + 127) / 255;
        c | sum.min(255) << (8 * k)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAINT: u32 = 0xFF11_2233;

    #[test]
    fn a_collage_keeps_its_icons_apart_and_inside() {
        for (count, size) in (1..=4).flat_map(|n| [(n, 39), (n, 78), (n, 100)]) {
            let icon = collage(size, count, |_, size| {
                let pixels = vec![PAINT; (size * size) as usize];
                Some(Icon { pixels, size })
            });
            let filled = icon.pixels.iter().filter(|p| **p == PAINT).count();
            let side = (slot(0, count).2 * size as f32).round() as usize;
            assert_eq!(filled, count * side * side);
        }
    }

    #[test]
    fn a_cell_is_dark_above_light_below_and_empty_inside() {
        let pixels = cell(50, 12.0, 1.0, false);
        let at = |y: usize| pixels[y * 50 + 25];
        let (alpha, blue) = (|p: u32| p >> 24, |p: u32| p & 0xFF);
        assert_eq!(at(25), 0);
        assert!(alpha(at(0)) > 0x10 && blue(at(0)) < 4);
        assert!(alpha(at(49)) > 0x20 && blue(at(49)) > 0x20);
    }
}
