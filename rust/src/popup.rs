//! A small window that shows one picture, such as the label over an icon. DWM keeps the picture, so moving the
//! window draws nothing. One of glass also blurs what lies behind it, with round corners and a shadow.

use crate::canvas::{Canvas, Picture};
use crate::log;
use crate::look::{Look, argb};
use crate::metrics::Edge;
use crate::motion::{self, Ease};
use crate::paint::{Area, Painter};
use crate::scene::{at, frosted, size};
use crate::window::{self, Role, create};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionRoundedRectangleGeometry, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result};

/// Glass has corners this round, in DIP.
pub const GLASS_RADIUS: f32 = 14.0;
/// How far its shadow reaches, and how much lower it lies.
const SHADOW: f32 = 18.0;
const SHADOW_DROP: f32 = 3.0;
/// The shadow right at the glass: in dark and in light.
const SHADOW_ALPHA: (f32, f32) = (0.38, 0.22);
/// It comes out of the dock this far.
const RISE: f32 = 10.0;
const RISE_MS: u32 = 160;
const FADE_MS: u32 = 90;

/// What the compositor draws in a window lasts as long as this does.
pub fn attach(compositor: &Compositor, hwnd: HWND) -> Result<DesktopWindowTarget> {
    let interop: ICompositorDesktopInterop = compositor.cast()?;
    unsafe { interop.CreateDesktopWindowTarget(hwnd, true) }
}

/// What lies below the picture of a window of glass.
struct Glass {
    frost: Option<(SpriteVisual, CompositionRoundedRectangleGeometry)>,
    shadow: SpriteVisual,
    cast: Option<Picture>,
    scale: f32,
    dark: bool,
    /// The shadow's room on each side, in pixels.
    margin: i32,
}

pub struct Popup {
    pub hwnd: HWND,
    _target: DesktopWindowTarget,
    stage: ContainerVisual,
    visual: SpriteVisual,
    canvas: Canvas,
    picture: Option<Picture>,
    glass: Option<Glass>,
    size: (i32, i32),
    at: (i32, i32),
    shown: bool,
}

impl Popup {
    pub fn new(
        compositor: &Compositor,
        canvas: &Canvas,
        role: Role,
        name: &str,
        style: WINDOW_EX_STYLE,
        owner: Option<HWND>,
    ) -> Result<Self> {
        let hwnd = create(role, name, style, owner)?;
        let target = attach(compositor, hwnd)?;
        let root = compositor.CreateContainerVisual()?;
        let stage = compositor.CreateContainerVisual()?;
        let visual = compositor.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&stage)?;
        stage.Children()?.InsertAtTop(&visual)?;
        target.SetRoot(&root)?;
        Ok(Self {
            hwnd,
            _target: target,
            stage,
            visual,
            canvas: canvas.clone(),
            picture: None,
            glass: None,
            size: (0, 0),
            at: (0, 0),
            shown: false,
        })
    }

    /// Puts glass below the picture. Where the pictures of other windows are shown it would hide them.
    pub fn make_glass(&mut self, compositor: &Compositor, look: &Look, scale: f32) -> Result<()> {
        let margin = ((SHADOW + SHADOW_DROP) * scale).ceil() as i32;
        window::set_margin(self.hwnd, margin);
        let layers = self.stage.Children()?;
        let offset = at(margin as f32, margin as f32);
        self.visual.SetOffset(offset)?;
        let frost = if look.clear {
            window::use_backdrop(self.hwnd);
            let frost = frosted(compositor, GLASS_RADIUS * scale);
            let frost = frost.inspect_err(|e| log::warn(format!("a flyout without glass: {e}")));
            frost.ok()
        } else {
            None
        };
        if let Some((frost, _)) = &frost {
            frost.SetOffset(offset)?;
            layers.InsertAtBottom(frost)?;
        }
        let shadow = compositor.CreateSpriteVisual()?;
        layers.InsertAtBottom(&shadow)?;
        self.glass = Some(Glass {
            frost,
            shadow,
            cast: None,
            scale,
            dark: look.dark,
            margin,
        });
        Ok(())
    }

    pub fn draw(&mut self, width: i32, height: i32, pixels: &[u32]) -> Result<()> {
        if self.size != (width, height) || self.picture.is_none() {
            let picture = self.canvas.picture(width, height)?;
            let whole = size(width as f32, height as f32);
            self.visual.SetBrush(&picture.brush)?;
            self.visual.SetSize(whole)?;
            if let Some(glass) = &mut self.glass {
                if let Some((frost, shape)) = &glass.frost {
                    frost.SetSize(whole)?;
                    shape.SetSize(whole)?;
                }
                glass.cast_shadow(&self.canvas, width, height)?;
            }
            self.picture = Some(picture);
            self.size = (width, height);
            if self.shown {
                self.set_place(self.at)?;
            }
        }
        match &self.picture {
            Some(picture) => self.canvas.upload(picture, width, pixels),
            None => Ok(()),
        }
    }

    /// The picture's size.
    pub fn size(&self) -> (i32, i32) {
        self.size
    }

    /// The left top corner of the picture on the screen.
    pub fn at(&self) -> (i32, i32) {
        self.at
    }

    /// How far into the window the picture starts.
    pub fn margin(&self) -> i32 {
        self.glass.as_ref().map_or(0, |g| g.margin)
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// Shows the window at this place on the screen without activating it.
    pub fn show(&mut self, at: (i32, i32)) -> Result<()> {
        if self.shown && self.at == at {
            return Ok(());
        }
        self.set_place(at)?;
        self.shown = true;
        Ok(())
    }

    /// It will fade in, coming from the dock's side.
    pub fn rise(&self, edge: Edge, scale: f32) -> Result<()> {
        let way = RISE * scale;
        let from = match edge {
            Edge::Bottom => at(0.0, way),
            Edge::Top => at(0.0, -way),
            Edge::Left => at(-way, 0.0),
            Edge::Right => at(way, 0.0),
        };
        self.stage.SetOffset(from)?;
        motion::slide(&self.stage, at(0.0, 0.0), RISE_MS, Ease::Out)?;
        // One by one: glass inside a fading whole has nothing behind it to blur.
        let mut layers = vec![&self.visual];
        if let Some(glass) = &self.glass {
            layers.push(&glass.shadow);
            layers.extend(glass.frost.as_ref().map(|(frost, _)| frost));
        }
        for layer in layers {
            layer.SetOpacity(0.0)?;
            motion::fade(layer, 1.0, FADE_MS)?;
        }
        Ok(())
    }

    fn set_place(&mut self, at: (i32, i32)) -> Result<()> {
        self.at = at;
        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        let margin = self.margin();
        let (x, y) = (at.0 - margin, at.1 - margin);
        let (width, height) = (self.size.0 + 2 * margin, self.size.1 + 2 * margin);
        unsafe { SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, width, height, flags) }
    }

    pub fn hide(&mut self) {
        if std::mem::take(&mut self.shown) {
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }
}

impl Glass {
    /// The shadow around glass of this size. Below the glass there is none, as it would shine through.
    fn cast_shadow(&mut self, canvas: &Canvas, width: i32, height: i32) -> Result<()> {
        let (w, h) = (width + 2 * self.margin, height + 2 * self.margin);
        let (dark, light) = SHADOW_ALPHA;
        let deep = if self.dark { dark } else { light };
        let pixels = shadow(w, h, self.scale, self.margin, deep)?;
        let picture = canvas.picture(w, h)?;
        canvas.upload(&picture, w, &pixels)?;
        self.shadow.SetBrush(&picture.brush)?;
        self.shadow.SetSize(size(w as f32, h as f32))?;
        self.cast = Some(picture);
        Ok(())
    }
}

/// Layer upon layer, each a little smaller than the one before, so that it fades outwards.
fn shadow(w: i32, h: i32, scale: f32, margin: i32, deep: f32) -> Result<Vec<u32>> {
    let room = Area::new(0.0, 0.0, w as f32 / scale, h as f32 / scale);
    let glass = room.inset(margin as f32 / scale);
    Painter::new()?.paint(w, h, scale, |page| {
        page.around(glass, GLASS_RADIUS, room, || {
            let steps = SHADOW as i32;
            let all = (steps * (steps + 1) / 2) as f32;
            for step in (1..=steps).rev() {
                let alpha = 255.0 * deep * (steps + 1 - step) as f32 / all;
                let ring = glass.inset(-step as f32);
                let ring = Area {
                    y: ring.y + SHADOW_DROP,
                    ..ring
                };
                let ink = argb(alpha.round().max(1.0) as u8, 0, 0, 0);
                page.fill(ring, GLASS_RADIUS + step as f32, ink)?;
            }
            Ok(())
        })
    })
}

impl std::ops::Drop for Popup {
    fn drop(&mut self) {
        // Already gone when its owner was destroyed first.
        if unsafe { IsWindow(self.hwnd) }.as_bool()
            && let Err(e) = unsafe { DestroyWindow(self.hwnd) }
        {
            log::warn(format!("closing a popup failed: {e}"));
        }
    }
}
