//! A piece of the dock's glass on the user's own wallpaper, in small, as the settings would have it.

use crate::lens::{self, Lens, Rect};
use crate::look::{Look, fade, rgb};
use crate::paint::{Area, Fill, Image, Page, Painter};
use crate::wallpaper;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::UI::Color;
use windows::core::Result;

/// The wallpaper is kept this wide, in pixels: for large pictures and for small ones.
const WIDTHS: [i32; 2] = [1280, 320];
/// The dock is this high at full size; less of it gets a finer lens.
const FULL: f32 = 60.0;
/// More pictures than one page needs are left from other window sizes.
const KNOWN_MOST: usize = 24;
/// Until the wallpaper has been read.
const SKY: (Color, Color) = (rgb(0x3E, 0x7F, 0xC4), rgb(0x6C, 0xA9, 0xDE));

/// The glass' pixels go by the picture's size, the glass' place on it, and whether it bends.
type Known = HashMap<([i32; 2], [i32; 4], bool), Rc<Image>>;

pub struct Preview {
    painter: Painter,
    wallpapers: Vec<Image>,
    known: RefCell<Known>,
}

/// Takes a while: the picture is read from its file.
pub fn wallpapers(monitor: Rect) -> Vec<Image> {
    let of = |width| wallpaper::small(monitor, width);
    WIDTHS.into_iter().map(of).collect()
}

impl Preview {
    pub fn new(painter: &Painter) -> Self {
        Self {
            painter: painter.clone(),
            wallpapers: Vec::new(),
            known: RefCell::default(),
        }
    }

    pub fn set(&mut self, wallpapers: Vec<Image>) {
        self.wallpapers = wallpapers;
        self.known.borrow_mut().clear();
    }

    /// Fills the area with the wallpaper, and puts glass with this look on it.
    pub fn paint(&self, page: &Page, area: Area, glass: Area, look: &Look) -> Result<()> {
        let wanted = area.w * page.scale;
        let fits = |w: &&Image| w.width as f32 >= wanted;
        let wallpaper = self.wallpapers.iter().rev().find(fits);
        match wallpaper.or(self.wallpapers.first()) {
            Some(wallpaper) => {
                page.cover(wallpaper, area, 1.0)?;
                if look.backdrop {
                    let pixels = self.glass(wallpaper, area, glass, look.lens, page.scale)?;
                    page.rounded(glass, glass.h / 2.0, || page.cover(&pixels, glass, 1.0))?;
                }
            }
            None => page.fill(area, 0.0, Fill::down(area, SKY.0, SKY.1))?,
        }
        let radius = glass.h / 2.0;
        page.fill(glass, radius, look.tint)?;
        let light = [look.sheen, fade(look.sheen, 0)];
        let way = [(glass.x, glass.y), (glass.x, glass.y + radius)];
        page.fill(glass, radius, Fill::Blend(light, way))?;
        page.outline(glass.inset(-1.0), radius + 1.0, 1.0, look.outline)?;
        let rim = Fill::down(glass, look.rim, fade(look.rim, look.rim.A / 3));
        page.outline(glass, radius, 1.0, rim)
    }

    /// What is seen through the glass.
    fn glass(
        &self,
        wallpaper: &Image,
        area: Area,
        glass: Area,
        bends: bool,
        scale: f32,
    ) -> Result<Rc<Image>> {
        let px = |dip: f32| (dip * scale).round() as i32;
        let (w, h) = (px(area.w).max(1), px(area.h).max(1));
        let pill = Rect::sized(px(glass.w).max(1), px(glass.h).max(1))
            .moved(px(glass.x - area.x), px(glass.y - area.y));
        let key = (
            [w, h],
            [pill.left, pill.top, pill.right, pill.bottom],
            bends,
        );
        if let Some(known) = self.known.borrow().get(&key) {
            return Ok(known.clone());
        }
        let whole = Area::new(0.0, 0.0, w as f32, h as f32);
        let draw = |page: &Page| page.cover(wallpaper, whole, 1.0);
        let sharp = self.painter.paint(w, h, 1.0, draw)?;
        let scale = scale * (glass.h / FULL).min(1.0);
        let blurred = lens::blur(&sharp, w as usize, h as usize, lens::BLUR_DIP * scale);
        let mut pixels = Vec::new();
        if bends {
            let lens = Lens {
                sharp,
                blurred,
                width: w,
                height: h,
                radius: pill.height() as f32 / 2.0,
                scale,
            };
            lens.render(pill, pill, &mut pixels);
        } else {
            for y in pill.top..pill.bottom {
                let at = |x: i32| (y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize;
                pixels.extend((pill.left..pill.right).map(|x| blurred[at(x)]));
            }
        }
        let image = Rc::new(Image {
            pixels,
            width: pill.width(),
            height: pill.height(),
        });
        let mut known = self.known.borrow_mut();
        if known.len() >= KNOWN_MOST {
            known.clear();
        }
        known.insert(key, image.clone());
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::parse;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

    #[test]
    fn each_style_looks_different_on_the_wallpaper() {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .unwrap();
        let painter = Painter::new().unwrap();
        let mut preview = Preview::new(&painter);
        let (width, height) = (320, 180);
        // Stripes, which a blur evens out and a lens bends.
        let stripe = |i: i32| {
            if i % width / 8 % 2 == 0 {
                0xFF20_4060
            } else {
                0xFFE0_C0A0
            }
        };
        let pixels = (0..width * height).map(stripe).collect();
        preview.set(vec![Image {
            pixels,
            width,
            height,
        }]);
        let area = Area::new(0.0, 0.0, 110.0, 60.0);
        let glass = Area::new(10.0, 28.0, 90.0, 22.0);
        let mut seen = Vec::new();
        for style in ["liquidGlass", "frosted", "clear", "black", "white"] {
            let json = format!(r#"{{ "appearance": {{ "style": "{style}", "theme": "dark" }} }}"#);
            let look = Look::new(&parse(&json));
            let draw = |page: &Page| preview.paint(page, area, glass, &look);
            let pixels = painter.paint(110, 60, 1.0, draw).unwrap();
            assert!(pixels.iter().all(|p| p >> 24 == 0xFF), "{style} has holes");
            assert!(!seen.contains(&pixels), "{style}");
            seen.push(pixels);
        }
    }
}
