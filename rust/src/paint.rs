//! Text, glyphs and simple shapes, drawn by Direct2D on the CPU into premultiplied BGRA pixels. Lengths are DIP.

use crate::shell::Icon;
use windows::Foundation::Numerics::Matrix3x2;
use windows::UI::Color;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::*;

const UI_FONT: PCWSTR = w!("Segoe UI Variable Text");
const ICON_FONT: PCWSTR = w!("Segoe Fluent Icons");

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Smaller by `by` on every side.
    pub fn inset(&self, by: f32) -> Self {
        Self::new(
            self.x + by,
            self.y + by,
            self.w - 2.0 * by,
            self.h - 2.0 * by,
        )
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        (self.x..self.right()).contains(&x) && (self.y..self.bottom()).contains(&y)
    }

    /// A box of this size in the middle.
    pub fn middle(&self, w: f32, h: f32) -> Self {
        Self::new(
            self.x + (self.w - w) / 2.0,
            self.y + (self.h - h) / 2.0,
            w,
            h,
        )
    }

    fn rect(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.right(),
            bottom: self.bottom(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wrap {
    /// One line, cut with "…" at the width.
    Cut,
    Lines,
    /// At most two centred lines.
    Two,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Font {
    pub size: f32,
    pub bold: bool,
    icons: bool,
    digits: bool,
}

impl Font {
    /// All digits are equally wide, so a changing number does not move what is around it.
    pub const fn digits(self) -> Self {
        Self {
            digits: true,
            ..self
        }
    }
}

pub const fn plain(size: f32) -> Font {
    Font {
        size,
        bold: false,
        icons: false,
        digits: false,
    }
}

/// Semi-bold, as Windows 11 sets its titles.
pub const fn bold(size: f32) -> Font {
    Font {
        size,
        bold: true,
        icons: false,
        digits: false,
    }
}

pub const fn icons(size: f32) -> Font {
    Font {
        size,
        bold: false,
        icons: true,
        digits: false,
    }
}

pub struct Text {
    layout: IDWriteTextLayout,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone)]
pub struct Painter {
    d2d: ID2D1Factory,
    write: IDWriteFactory,
    wic: IWICImagingFactory,
}

impl Painter {
    pub fn new() -> Result<Self> {
        unsafe {
            Ok(Self {
                d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
            })
        }
    }

    pub fn text(&self, text: &str, font: Font, width: f32, wrap: Wrap) -> Result<Text> {
        unsafe {
            let family = if font.icons { ICON_FONT } else { UI_FONT };
            let weight = if font.bold {
                DWRITE_FONT_WEIGHT_SEMI_BOLD
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            };
            let format = self.write.CreateTextFormat(
                family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font.size,
                w!("ko-KR"),
            )?;
            let units: Vec<u16> = text.encode_utf16().collect();
            let layout = self
                .write
                .CreateTextLayout(&units, &format, width.max(0.0), f32::MAX)?;
            if font.digits {
                let typography = self.write.CreateTypography()?;
                typography.AddFontFeature(DWRITE_FONT_FEATURE {
                    nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES,
                    parameter: 1,
                })?;
                let all = DWRITE_TEXT_RANGE {
                    startPosition: 0,
                    length: units.len() as u32,
                };
                layout.SetTypography(&typography, all)?;
            }
            if wrap != Wrap::Lines {
                if wrap == Wrap::Cut {
                    layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                } else {
                    layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                    let mut lines = 0;
                    let mut first = [DWRITE_LINE_METRICS::default()];
                    // Too little room for all lines is an error, but the count is right even then.
                    let _ = layout.GetLineMetrics(None, &mut lines);
                    if lines > 2 {
                        let mut all = vec![first[0]; lines as usize];
                        layout.GetLineMetrics(Some(&mut all), &mut lines)?;
                        first[0] = all[0];
                        layout.SetMaxHeight(2.0 * first[0].height)?;
                    }
                }
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                };
                let sign = self.write.CreateEllipsisTrimmingSign(&format)?;
                layout.SetTrimming(&trimming, &sign)?;
            }
            let mut size = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut size)?;
            Ok(Text {
                layout,
                width: size.widthIncludingTrailingWhitespace.min(width),
                height: size.height,
            })
        }
    }

    /// One line as wide as it wants to be.
    pub fn line(&self, text: &str, font: Font) -> Result<Text> {
        self.text(text, font, f32::MAX, Wrap::Cut)
    }

    /// `width` and `height` are pixels; `draw` works in DIP.
    pub fn paint(
        &self,
        width: i32,
        height: i32,
        scale: f32,
        draw: impl FnOnce(&Page) -> Result<()>,
    ) -> Result<Vec<u32>> {
        let (width, height) = (width.max(1) as u32, height.max(1) as u32);
        unsafe {
            let bitmap = self.wic.CreateBitmap(
                width,
                height,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnDemand,
            )?;
            let properties = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: PIXELS,
                dpiX: 96.0 * scale,
                dpiY: 96.0 * scale,
                ..Default::default()
            };
            let target = self.d2d.CreateWicBitmapRenderTarget(&bitmap, &properties)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            target.BeginDraw();
            target.Clear(None);
            let page = Page {
                painter: self,
                target,
                scale,
            };
            let drawn = draw(&page);
            page.target.EndDraw(None, None)?;
            drawn?;
            let mut pixels = vec![0u32; (width * height) as usize];
            let bytes =
                std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u8>(), pixels.len() * 4);
            bitmap.CopyPixels(std::ptr::null(), width * 4, bytes)?;
            Ok(pixels)
        }
    }
}

const PIXELS: D2D1_PIXEL_FORMAT = D2D1_PIXEL_FORMAT {
    format: DXGI_FORMAT_B8G8R8A8_UNORM,
    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
};

/// A picture of any shape, premultiplied.
pub struct Image {
    pub pixels: Vec<u32>,
    pub width: i32,
    pub height: i32,
}

/// What a shape is filled with.
#[derive(Clone, Copy)]
pub enum Fill {
    Plain(Color),
    /// From the first colour at the first point to the second at the second (DIP on the page).
    Blend([Color; 2], [(f32, f32); 2]),
}

impl From<Color> for Fill {
    fn from(colour: Color) -> Self {
        Self::Plain(colour)
    }
}

impl Fill {
    pub fn down(area: Area, top: Color, bottom: Color) -> Self {
        Self::Blend([top, bottom], [(area.x, area.y), (area.x, area.bottom())])
    }
}

fn colour(c: Color) -> D2D1_COLOR_F {
    let share = |v: u8| v as f32 / 255.0;
    D2D1_COLOR_F {
        r: share(c.R),
        g: share(c.G),
        b: share(c.B),
        a: share(c.A),
    }
}

fn point((x, y): (f32, f32)) -> D2D_POINT_2F {
    D2D_POINT_2F { x, y }
}

pub struct Page<'a> {
    pub painter: &'a Painter,
    target: ID2D1RenderTarget,
    pub scale: f32,
}

impl Page<'_> {
    fn brush(&self, fill: impl Into<Fill>) -> Result<ID2D1Brush> {
        unsafe {
            match fill.into() {
                Fill::Plain(c) => self.target.CreateSolidColorBrush(&colour(c), None)?.cast(),
                Fill::Blend([from, to], [start, end]) => {
                    let stop = |position, c| D2D1_GRADIENT_STOP {
                        position,
                        color: colour(c),
                    };
                    let stops = self.target.CreateGradientStopCollection(
                        &[stop(0.0, from), stop(1.0, to)],
                        D2D1_GAMMA_2_2,
                        D2D1_EXTEND_MODE_CLAMP,
                    )?;
                    let line = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                        startPoint: point(start),
                        endPoint: point(end),
                    };
                    self.target
                        .CreateLinearGradientBrush(&line, None, &stops)?
                        .cast()
                }
            }
        }
    }

    pub fn fill(&self, area: Area, radius: f32, fill: impl Into<Fill>) -> Result<()> {
        let shape = D2D1_ROUNDED_RECT {
            rect: area.rect(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe { self.target.FillRoundedRectangle(&shape, &self.brush(fill)?) };
        Ok(())
    }

    /// A border inside the area's edge.
    pub fn outline(
        &self,
        area: Area,
        radius: f32,
        thickness: f32,
        fill: impl Into<Fill>,
    ) -> Result<()> {
        let radius = (radius - thickness / 2.0).max(0.0);
        let shape = D2D1_ROUNDED_RECT {
            rect: area.inset(thickness / 2.0).rect(),
            radiusX: radius,
            radiusY: radius,
        };
        let brush = self.brush(fill)?;
        unsafe {
            self.target
                .DrawRoundedRectangle(&shape, &brush, thickness, None)
        };
        Ok(())
    }

    pub fn text(&self, text: &Text, x: f32, y: f32, fill: impl Into<Fill>) -> Result<()> {
        unsafe {
            self.target.DrawTextLayout(
                point((x, y)),
                &text.layout,
                &self.brush(fill)?,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            )
        };
        Ok(())
    }

    /// One line in the middle of the area.
    pub fn centred(&self, text: &str, font: Font, area: Area, fill: impl Into<Fill>) -> Result<()> {
        let text = self.painter.line(text, font)?;
        let at = area.middle(text.width, text.height);
        self.text(&text, at.x, at.y, fill)
    }

    pub fn image(&self, icon: &Icon, area: Area, opacity: f32) -> Result<()> {
        let size = (icon.size, icon.size);
        self.pixels(&icon.pixels, size, area, None, opacity)
    }

    /// As much of the picture's middle as has the area's shape.
    pub fn cover(&self, image: &Image, area: Area, opacity: f32) -> Result<()> {
        let (w, h) = (image.width as f32, image.height as f32);
        let share = (w / area.w).min(h / area.h);
        let part = Area::new(0.0, 0.0, w, h).middle(area.w * share, area.h * share);
        let size = (image.width, image.height);
        self.pixels(&image.pixels, size, area, Some(part), opacity)
    }

    fn pixels(
        &self,
        pixels: &[u32],
        (width, height): (i32, i32),
        area: Area,
        part: Option<Area>,
        opacity: f32,
    ) -> Result<()> {
        let size = D2D_SIZE_U {
            width: width as u32,
            height: height as u32,
        };
        let part = part.map(|p| p.rect());
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: PIXELS,
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            let bitmap = self.target.CreateBitmap(
                size,
                Some(pixels.as_ptr().cast()),
                width as u32 * 4,
                &properties,
            )?;
            self.target.DrawBitmap(
                &bitmap,
                Some(&area.rect()),
                opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                part.as_ref().map(|p| p as *const _),
            );
        }
        Ok(())
    }

    /// A round-capped arc around the area's middle, clockwise from the top; `share` is 0 to 1.
    pub fn arc(&self, area: Area, thickness: f32, share: f32, fill: impl Into<Fill>) -> Result<()> {
        let radius = (area.w.min(area.h) - thickness) / 2.0;
        let (cx, cy) = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        let brush = self.brush(fill)?;
        unsafe {
            if share >= 1.0 {
                let circle = D2D1_ELLIPSE {
                    point: point((cx, cy)),
                    radiusX: radius,
                    radiusY: radius,
                };
                self.target.DrawEllipse(&circle, &brush, thickness, None);
                return Ok(());
            }
            let angle = share.max(0.0) * std::f32::consts::TAU;
            let path = self.painter.d2d.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(point((cx, cy - radius)), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: point((cx + radius * angle.sin(), cy - radius * angle.cos())),
                size: D2D_SIZE_F {
                    width: radius,
                    height: radius,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if share > 0.5 {
                    D2D1_ARC_SIZE_LARGE
                } else {
                    D2D1_ARC_SIZE_SMALL
                },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            let caps = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 1.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
            };
            let style = self.painter.d2d.CreateStrokeStyle(&caps, None)?;
            self.target.DrawGeometry(&path, &brush, thickness, &style);
        }
        Ok(())
    }

    /// A closed shape with straight sides.
    pub fn polygon(&self, corners: &[(f32, f32)], fill: impl Into<Fill>) -> Result<()> {
        let Some((first, rest)) = corners.split_first() else {
            return Ok(());
        };
        unsafe {
            let path = self.painter.d2d.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(point(*first), D2D1_FIGURE_BEGIN_FILLED);
            let rest: Vec<_> = rest.iter().copied().map(point).collect();
            sink.AddLines(&rest);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            self.target.FillGeometry(&path, &self.brush(fill)?, None);
        }
        Ok(())
    }

    /// Draws only inside the area, moved by (dx, dy).
    pub fn inside(
        &self,
        area: Area,
        (dx, dy): (f32, f32),
        draw: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        unsafe {
            let mut before = Matrix3x2::default();
            self.target.GetTransform(&mut before);
            self.target
                .PushAxisAlignedClip(&area.rect(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            let moved = Matrix3x2 {
                M31: before.M31 + dx,
                M32: before.M32 + dy,
                ..before
            };
            self.target.SetTransform(&moved);
            let drawn = draw();
            self.target.SetTransform(&before);
            self.target.PopAxisAlignedClip();
            drawn
        }
    }

    /// Draws only inside the area with round corners.
    pub fn rounded(
        &self,
        area: Area,
        radius: f32,
        draw: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let shape = D2D1_ROUNDED_RECT {
            rect: area.rect(),
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            let shape = self.painter.d2d.CreateRoundedRectangleGeometry(&shape)?;
            self.masked(area, shape.cast()?, draw)
        }
    }

    /// Draws only in the room around an area with round corners.
    pub fn around(
        &self,
        area: Area,
        radius: f32,
        room: Area,
        draw: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        let hole = D2D1_ROUNDED_RECT {
            rect: area.rect(),
            radiusX: radius,
            radiusY: radius,
        };
        let d2d = &self.painter.d2d;
        unsafe {
            let hole = d2d.CreateRoundedRectangleGeometry(&hole)?.cast()?;
            let room_shape = d2d.CreateRectangleGeometry(&room.rect())?.cast()?;
            let both = [Some(room_shape), Some(hole)];
            let ring = d2d.CreateGeometryGroup(D2D1_FILL_MODE_ALTERNATE, &both)?;
            self.masked(room, ring.cast()?, draw)
        }
    }

    fn masked(
        &self,
        area: Area,
        shape: ID2D1Geometry,
        draw: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        unsafe {
            let mut layer = D2D1_LAYER_PARAMETERS {
                contentBounds: area.rect(),
                geometricMask: std::mem::ManuallyDrop::new(Some(shape)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                layerOptions: D2D1_LAYER_OPTIONS_NONE,
                ..Default::default()
            };
            self.target.PushLayer(&layer, None);
            let drawn = draw();
            self.target.PopLayer();
            std::mem::ManuallyDrop::drop(&mut layer.geometricMask);
            drawn
        }
    }

    /// What is drawn inside is this opaque as a whole.
    pub fn faded(&self, area: Area, opacity: f32, draw: impl FnOnce() -> Result<()>) -> Result<()> {
        let room = area.inset(-area.w.max(area.h));
        let layer = D2D1_LAYER_PARAMETERS {
            contentBounds: room.rect(),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity,
            layerOptions: D2D1_LAYER_OPTIONS_NONE,
            ..Default::default()
        };
        unsafe {
            self.target.PushLayer(&layer, None);
            let drawn = draw();
            self.target.PopLayer();
            drawn
        }
    }

    /// What is drawn inside grows around the area's middle.
    pub fn scaled(&self, area: Area, scale: f32, draw: impl FnOnce() -> Result<()>) -> Result<()> {
        let (cx, cy) = (area.x + area.w / 2.0, area.y + area.h / 2.0);
        unsafe {
            let mut before = Matrix3x2::default();
            self.target.GetTransform(&mut before);
            let grown = Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: before.M31 + cx * (1.0 - scale),
                M32: before.M32 + cy * (1.0 - scale),
            };
            self.target.SetTransform(&grown);
            let drawn = draw();
            self.target.SetTransform(&before);
            drawn
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::{INK, WHITE};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

    fn painter() -> Painter {
        let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        assert!(started.is_ok());
        Painter::new().unwrap()
    }

    #[test]
    fn long_text_is_cut_and_lines_wrap() {
        let p = painter();
        let text = "카카오톡 - 아주 긴 창 제목이 여기에 있습니다";
        let whole = p.line(text, plain(12.0)).unwrap();
        let cut = p.text(text, plain(12.0), 80.0, Wrap::Cut).unwrap();
        let lines = p.text(text, plain(12.0), 80.0, Wrap::Lines).unwrap();
        assert!(whole.width > 200.0 && cut.width <= 80.0);
        assert!(lines.height > 2.0 * cut.height);
        let two = p.text(text, plain(12.0), 80.0, Wrap::Two).unwrap();
        assert!(two.height > cut.height && two.height <= 2.1 * cut.height);
    }

    #[test]
    fn a_hole_stays_empty_and_a_picture_is_cut_at_its_ends() {
        let whole = Area::new(0.0, 0.0, 40.0, 40.0);
        let image = Image {
            pixels: [
                vec![0xFF00_0000; 10],
                vec![u32::MAX; 20],
                vec![0xFF00_0000; 10],
            ]
            .concat(),
            width: 1,
            height: 40,
        };
        let pixels = painter()
            .paint(40, 40, 1.0, |page| {
                page.around(whole.inset(10.0), 0.0, whole, || page.fill(whole, 0.0, INK))?;
                page.cover(&image, Area::new(0.0, 0.0, 1.0, 1.0), 1.0)
            })
            .unwrap();
        let at = |x: usize, y: usize| pixels[y * 40 + x];
        assert_eq!((at(5, 20), at(20, 20)), (0xFF1A_1A1A, 0));
        assert_eq!(at(0, 0), u32::MAX);
    }

    #[test]
    fn shapes_land_where_they_should() {
        let pixels = painter()
            .paint(40, 40, 2.0, |page| {
                page.fill(Area::new(5.0, 5.0, 10.0, 10.0), 0.0, WHITE)?;
                page.fill(Area::new(0.0, 0.0, 2.0, 2.0), 0.0, INK)
            })
            .unwrap();
        let at = |x: usize, y: usize| pixels[y * 40 + x];
        assert_eq!(
            (at(10, 10), at(29, 29), at(30, 30)),
            (u32::MAX, u32::MAX, 0)
        );
        assert_eq!(at(0, 0), 0xFF1A_1A1A);
    }
}
