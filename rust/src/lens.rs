//! The liquid glass lens on the CPU: the wallpaper under the pill, bent and lit along the outline.
//! Port of the C# dock's `LensRenderer`. Lengths are physical pixels, pixels premultiplied BGRA.

use windows::Win32::Foundation::RECT;

const BEZEL_DIP: f32 = 16.0;
const REFRACTION_DIP: f32 = 12.0;
const FROST: f32 = 0.06;
const RIM_FROST: f32 = 0.45;
const CHROMA: f32 = 0.10;
const RIM_GLOW: f32 = 0.10;
const VIBRANCY: f32 = 1.2;
pub const BLUR_DIP: f32 = 8.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn sized(width: i32, height: i32) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        }
    }

    pub fn moved(&self, x: i32, y: i32) -> Self {
        Self {
            left: self.left + x,
            top: self.top + y,
            right: self.right + x,
            bottom: self.bottom + y,
        }
    }

    pub fn union(&self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// The part both cover, if any.
    pub fn common(&self, other: Self) -> Option<Self> {
        let common = Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        (common.left < common.right && common.top < common.bottom).then_some(common)
    }

    /// Covers all of `other`.
    pub fn holds(&self, other: Self) -> bool {
        self.union(other) == *self
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }
}

impl From<RECT> for Rect {
    fn from(r: RECT) -> Self {
        Self {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

/// The wallpaper under the dock window, sharp and blurred.
pub struct Lens {
    pub sharp: Vec<u32>,
    pub blurred: Vec<u32>,
    pub width: i32,
    pub height: i32,
    pub radius: f32,
    pub scale: f32,
}

impl Lens {
    /// How far from the pill's end its curve or bevel still shows.
    pub fn end_length(&self) -> i32 {
        self.radius.max(BEZEL_DIP * self.scale).ceil() as i32 + 1
    }

    /// The lens of `pill` for the pixels of `region`; transparent outside the pill.
    pub fn render(&self, region: Rect, pill: Rect, out: &mut Vec<u32>) {
        out.clear();
        let (hx, hy) = (pill.width() as f32 / 2.0, pill.height() as f32 / 2.0);
        let (cx, cy) = (pill.left as f32 + hx, pill.top as f32 + hy);
        let shape = Shape {
            hx,
            hy,
            r: self.radius.min(hx.min(hy)),
        };
        for y in region.top..region.bottom {
            let py = y as f32 + 0.5 - cy;
            out.extend(
                (region.left..region.right)
                    .map(|x| self.shade(x, y, x as f32 + 0.5 - cx, py, &shape)),
            );
        }
    }

    fn shade(&self, x: i32, y: i32, px: f32, py: f32, shape: &Shape) -> u32 {
        let d = shape.distance(px, py);
        let alpha = (0.5 - d).clamp(0.0, 1.0);
        if alpha <= 0.0 {
            return 0;
        }

        // Convex bevel: flat in the middle, bending steeply towards the outline.
        let t = (1.0 + d / (BEZEL_DIP * self.scale)).clamp(0.0, 1.0);
        let k = 1.0 - (1.0 - t * t).sqrt();
        let (sharp, soft) = if k <= 0.0 {
            (
                self.pixel(&self.sharp, x, y),
                self.pixel(&self.blurred, x, y),
            )
        } else {
            let nx = shape.distance(px + 1.0, py) - shape.distance(px - 1.0, py);
            let ny = shape.distance(px, py + 1.0) - shape.distance(px, py - 1.0);
            let length = (nx * nx + ny * ny).sqrt().max(1e-4);
            // Samples are pulled inwards, so lookups stay under the pill and the rim magnifies.
            let bend = REFRACTION_DIP * self.scale * k;
            let (ox, oy) = (-nx / length * bend, -ny / length * bend);
            let (x, y) = (x as f32, y as f32);
            let at = |source, share: f32| self.sample(source, x + ox * share, y + oy * share);
            let sharp = [
                at(&self.sharp, 1.0 - CHROMA)[0],
                at(&self.sharp, 1.0)[1],
                at(&self.sharp, 1.0 + CHROMA)[2],
            ];
            (sharp, at(&self.blurred, 1.0))
        };

        let frost = (FROST + RIM_FROST * k).clamp(0.0, 1.0);
        let mixed: [f32; 3] = std::array::from_fn(|i| sharp[i] + (soft[i] - sharp[i]) * frost);
        let luma = mixed[2] * 0.299 + mixed[1] * 0.587 + mixed[0] * 0.114;
        let glow = RIM_GLOW * k * k * 255.0;
        let channel = |i: usize| {
            ((luma + (mixed[i] - luma) * VIBRANCY + glow).clamp(0.0, 255.0) * alpha + 0.5) as u32
        };
        ((alpha * 255.0 + 0.5) as u32) << 24 | channel(2) << 16 | channel(1) << 8 | channel(0)
    }

    /// Blue, green, red.
    fn pixel(&self, source: &[u32], x: i32, y: i32) -> [f32; 3] {
        let c = source
            [(y.clamp(0, self.height - 1) * self.width + x.clamp(0, self.width - 1)) as usize];
        [
            (c & 0xFF) as f32,
            (c >> 8 & 0xFF) as f32,
            (c >> 16 & 0xFF) as f32,
        ]
    }

    fn sample(&self, source: &[u32], x: f32, y: f32) -> [f32; 3] {
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i32, y0 as i32);
        let corners = [
            (self.pixel(source, x0, y0), (1.0 - fx) * (1.0 - fy)),
            (self.pixel(source, x0 + 1, y0), fx * (1.0 - fy)),
            (self.pixel(source, x0, y0 + 1), (1.0 - fx) * fy),
            (self.pixel(source, x0 + 1, y0 + 1), fx * fy),
        ];
        std::array::from_fn(|i| corners.iter().map(|(c, w)| c[i] * w).sum())
    }
}

pub struct Shape {
    pub hx: f32,
    pub hy: f32,
    pub r: f32,
}

impl Shape {
    /// Distance to the rounded rectangle's outline, negative inside.
    pub fn distance(&self, px: f32, py: f32) -> f32 {
        let (qx, qy) = (px.abs() - self.hx + self.r, py.abs() - self.hy + self.r);
        let (ox, oy) = (qx.max(0.0), qy.max(0.0));
        (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - self.r
    }
}

/// Three box blurs, close to a Gaussian of that radius.
pub fn blur(source: &[u32], width: usize, height: usize, radius: f32) -> Vec<u32> {
    let half = (radius / 2.0).round().max(1.0) as usize;
    let mut image = source.to_vec();
    let mut line = Vec::new();
    for _ in 0..3 {
        for y in 0..height {
            box_line(&mut image, y * width, 1, width, half, &mut line);
        }
        for x in 0..width {
            box_line(&mut image, x, width, height, half, &mut line);
        }
    }
    image
}

fn box_line(
    image: &mut [u32],
    start: usize,
    step: usize,
    len: usize,
    half: usize,
    line: &mut Vec<u32>,
) {
    line.clear();
    line.extend((0..len).map(|i| image[start + i * step]));
    let at = |i: isize| line[i.clamp(0, len as isize - 1) as usize];
    let window = (2 * half + 1) as u32;
    let mut sum = [0u32; 3];
    let add = |sum: &mut [u32; 3], c: u32, on: bool| {
        for (i, s) in sum.iter_mut().enumerate() {
            let v = c >> (8 * i) & 0xFF;
            if on { *s += v } else { *s -= v }
        }
    };
    for i in -(half as isize)..=half as isize {
        add(&mut sum, at(i), true);
    }
    for i in 0..len {
        image[start + i * step] =
            0xFF00_0000 | (0..3).fold(0, |c, k| c | (((sum[k] + window / 2) / window) << (8 * k)));
        add(&mut sum, at(i as isize + half as isize + 1), true);
        add(&mut sum, at(i as isize - half as isize), false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(colour: u32) -> Lens {
        let (width, height) = (400, 102);
        let image = vec![colour; (width * height) as usize];
        Lens {
            blurred: blur(&image, width as usize, height as usize, 12.0),
            sharp: image,
            width,
            height,
            radius: 42.0,
            scale: 1.5,
        }
    }

    #[test]
    fn grey_stays_grey_in_the_middle_and_corners_are_clear() {
        let lens = flat(0xFF80_8080);
        let pill = Rect {
            left: 0,
            top: 0,
            right: 400,
            bottom: 102,
        };
        let mut out = Vec::new();
        lens.render(pill, pill, &mut out);
        assert_eq!(out[51 * 400 + 200], 0xFF80_8080);
        assert_eq!(out[0], 0);
        assert!(out[200] >> 24 > 0xF0);
    }

    #[test]
    fn ends_drawn_alone_match_the_whole_pill() {
        let mut lens = flat(0xFF20_4060);
        for (i, c) in lens.sharp.iter_mut().enumerate() {
            *c = 0xFF00_0000 | (i as u32).wrapping_mul(2_654_435_761) >> 8;
        }
        let pill = Rect {
            left: 10,
            top: 0,
            right: 390,
            bottom: 102,
        };
        let (mut whole, mut end) = (Vec::new(), Vec::new());
        lens.render(
            Rect {
                left: 0,
                top: 0,
                right: 400,
                bottom: 102,
            },
            pill,
            &mut whole,
        );
        let n = lens.end_length();
        lens.render(
            Rect {
                left: 10,
                top: 0,
                right: 10 + n,
                bottom: 102,
            },
            pill,
            &mut end,
        );
        for y in 0..102 {
            for x in 0..n {
                assert_eq!(
                    end[(y * n + x) as usize],
                    whole[(y * 400 + 10 + x) as usize]
                );
            }
        }
    }

    #[test]
    fn blur_keeps_a_flat_colour() {
        assert!(
            blur(&vec![0xFF12_3456; 40 * 20], 40, 20, 12.0)
                .iter()
                .all(|&c| c == 0xFF12_3456)
        );
    }
}
