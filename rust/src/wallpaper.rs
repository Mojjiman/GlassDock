//! What the desktop shows under the dock, so that the glass can bend it without capturing the screen. It follows
//! each monitor's own wallpaper and the way Windows fits it. Port of `WallpaperSource`.

use crate::lens::{self, Lens, Rect};
use crate::log;
use crate::paint::Image;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// The shell's own copy of the wallpaper.
const TRANSCODED: &str = r"Microsoft\Windows\Themes\TranscodedWallpaper";
const OPAQUE: u32 = 0xFF00_0000;

struct Wallpaper {
    path: Option<PathBuf>,
    position: DESKTOP_WALLPAPER_POSITION,
    /// Where no picture is.
    background: u32,
}

/// The wallpaper under `band` on this monitor, sharp and blurred.
pub fn lens(monitor: Rect, band: Rect, radius: f32, scale: f32) -> Lens {
    let wallpaper = find(monitor);
    let (width, height) = (band.width(), band.height());
    let mut sharp = vec![wallpaper.background; (width * height) as usize];
    if let Some(path) = &wallpaper.path
        && let Err(e) = draw(&mut sharp, band, path, wallpaper.position, monitor)
    {
        let path = path.display();
        log::warn(format!("no picture for the glass from {path}: {e}"));
    }
    let radius_px = lens::BLUR_DIP * scale;
    let blurred = lens::blur(&sharp, width as usize, height as usize, radius_px);
    Lens {
        sharp,
        blurred,
        width,
        height,
        radius,
        scale,
    }
}

/// The whole wallpaper of this monitor, this many pixels wide.
pub fn small(monitor: Rect, width: i32) -> Image {
    let wallpaper = find(monitor);
    let height = (width * monitor.height() / monitor.width().max(1)).max(1);
    let mut pixels = vec![wallpaper.background; (width * height) as usize];
    // Copies and pictures across all screens would need the places of those; this only has to look alike.
    let position = match wallpaper.position {
        own @ (DWPOS_FIT | DWPOS_STRETCH) => own,
        _ => DWPOS_FILL,
    };
    let room = Rect::sized(width, height);
    if let Some(path) = &wallpaper.path
        && let Err(e) = draw(&mut pixels, room, path, position, room)
    {
        log::warn(format!("no small wallpaper from {}: {e}", path.display()));
    }
    Image {
        pixels,
        width,
        height,
    }
}

fn find(monitor: Rect) -> Wallpaper {
    let mut found = Wallpaper {
        path: None,
        position: DWPOS_FILL,
        background: OPAQUE,
    };
    if let Err(e) = ask(monitor, &mut found) {
        log::warn(format!("Windows names no wallpaper: {e}"));
    }
    if !found.path.as_ref().is_some_and(|p| p.is_file()) {
        found.path = transcoded();
    }
    found
}

fn ask(monitor: Rect, found: &mut Wallpaper) -> Result<()> {
    unsafe {
        let desktop: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        found.position = desktop.GetPosition()?;
        let [red, green, blue, _] = desktop.GetBackgroundColor()?.0.to_le_bytes();
        found.background = OPAQUE | u32::from_be_bytes([0, red, green, blue]);
        for i in 0..desktop.GetMonitorDevicePathCount()? {
            let id = Text(desktop.GetMonitorDevicePathAt(i)?);
            // Windows still lists monitors that are not attached, which have no place.
            let here = desktop.GetMonitorRECT(PCWSTR(id.0.0));
            if here.is_ok_and(|r| Rect::from(r) == monitor) {
                let path = Text(desktop.GetWallpaper(PCWSTR(id.0.0))?);
                found.path = Some(PathBuf::from(path.0.to_string()?));
                break;
            }
        }
    }
    Ok(())
}

/// Spotlight and some slideshows name no file, but the shell's copy is still the current one. When the settings
/// name no wallpaper at all, the desktop is a plain colour and the copy is an old one.
fn transcoded() -> Option<PathBuf> {
    let mut name = [0u16; 1024];
    let mut size = size_of_val(&name) as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Control Panel\Desktop"),
            w!("WallPaper"),
            RRF_RT_REG_SZ,
            None,
            Some(name.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if read != ERROR_SUCCESS || name[0] == 0 {
        return None;
    }
    let copy = Path::new(&std::env::var_os("APPDATA")?).join(TRANSCODED);
    copy.is_file().then_some(copy)
}

/// A string of COM's.
struct Text(PWSTR);

impl Drop for Text {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0.0.cast())) }
    }
}

/// All screens as one.
fn all_screens() -> Rect {
    let metric = |index| unsafe { GetSystemMetrics(index) };
    let size = Rect::sized(metric(SM_CXVIRTUALSCREEN), metric(SM_CYVIRTUALSCREEN));
    size.moved(metric(SM_XVIRTUALSCREEN), metric(SM_YVIRTUALSCREEN))
}

fn draw(
    pixels: &mut [u32],
    band: Rect,
    path: &Path,
    position: DESKTOP_WALLPAPER_POSITION,
    monitor: Rect,
) -> Result<()> {
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = wic.CreateDecoderFromFilename(
            &HSTRING::from(path),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        for place in places(position, (w as i32, h as i32), band, monitor, all_screens()) {
            let Some(part) = place.common(band).and_then(|p| p.common(monitor)) else {
                continue;
            };
            let scaler = wic.CreateBitmapScaler()?;
            let size = (place.width() as u32, place.height() as u32);
            scaler.Initialize(&frame, size.0, size.1, WICBitmapInterpolationModeFant)?;
            let converter = wic.CreateFormatConverter()?;
            converter.Initialize(
                &scaler,
                &GUID_WICPixelFormat32bppBGR,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let from = WICRect {
                X: part.left - place.left,
                Y: part.top - place.top,
                Width: part.width(),
                Height: part.height(),
            };
            let first = (part.top - band.top) * band.width() + part.left - band.left;
            let last = first + (part.height() - 1) * band.width() + part.width();
            let target = &mut pixels[first as usize..last as usize];
            let bytes =
                std::slice::from_raw_parts_mut(target.as_mut_ptr().cast::<u8>(), target.len() * 4);
            converter.CopyPixels(&from, band.width() as u32 * 4, bytes)?;
        }
    }
    for c in pixels {
        *c |= OPAQUE;
    }
    Ok(())
}

/// Where copies of the picture lie on the screen, as far as they touch `band`.
fn places(
    position: DESKTOP_WALLPAPER_POSITION,
    image: (i32, i32),
    band: Rect,
    monitor: Rect,
    all: Rect,
) -> Vec<Rect> {
    let (w, h) = (image.0 as f32, image.1 as f32);
    let centred = |inside: Rect, scale: f32| {
        let (w, h) = ((w * scale).round() as i32, (h * scale).round() as i32);
        let (x, y) = ((inside.width() - w) / 2, (inside.height() - h) / 2);
        Rect::sized(w.max(1), h.max(1)).moved(inside.left + x, inside.top + y)
    };
    let shares = |inside: Rect| (inside.width() as f32 / w, inside.height() as f32 / h);
    let fill = |inside: Rect| {
        let (x, y) = shares(inside);
        centred(inside, x.max(y))
    };
    match position {
        DWPOS_CENTER => vec![centred(monitor, 1.0)],
        DWPOS_STRETCH => vec![monitor],
        DWPOS_FIT => {
            let (x, y) = shares(monitor);
            vec![centred(monitor, x.min(y))]
        }
        DWPOS_TILE => {
            // The first copy lies in the corner of all screens, not of this one.
            let copies = |from: i32, to: i32, start: i32, step: i32| {
                let first = start + (from - start).div_euclid(step) * step;
                (first..to).step_by(step as usize)
            };
            let rows = copies(band.top, band.bottom, all.top, image.1);
            rows.flat_map(|y| {
                copies(band.left, band.right, all.left, image.0)
                    .map(move |x| Rect::sized(image.0, image.1).moved(x, y))
            })
            .collect()
        }
        // One picture across all screens; this one shows its part of it.
        DWPOS_SPAN => vec![fill(all)],
        _ => vec![fill(monitor)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    fn one(position: DESKTOP_WALLPAPER_POSITION, image: (i32, i32)) -> Rect {
        places(position, image, SCREEN, SCREEN, SCREEN)[0]
    }

    #[test]
    fn pictures_are_fitted_as_windows_does() {
        let wide = (4000, 1000);
        let filled = Rect::sized(4320, 1080).moved(-1200, 0);
        assert_eq!(one(DWPOS_FILL, wide), filled);
        let fitted = Rect::sized(1920, 480).moved(0, 300);
        assert_eq!(one(DWPOS_FIT, wide), fitted);
        assert_eq!(one(DWPOS_STRETCH, wide), SCREEN);
        let centred = Rect::sized(100, 80).moved(910, 500);
        assert_eq!(one(DWPOS_CENTER, (100, 80)), centred);
    }

    #[test]
    fn tiles_start_in_the_corner_of_all_screens() {
        let all = Rect {
            left: -1000,
            ..SCREEN
        };
        let band = Rect {
            left: 0,
            top: 1000,
            right: 500,
            bottom: 1080,
        };
        let tiles = places(DWPOS_TILE, (300, 300), band, SCREEN, all);
        let corners: Vec<_> = tiles.iter().map(|t| (t.left, t.top)).collect();
        assert_eq!(corners, [(-100, 900), (200, 900)]);
    }

    #[test]
    fn a_spanning_picture_covers_all_screens() {
        let all = Rect {
            right: 3840,
            ..SCREEN
        };
        let place = places(DWPOS_SPAN, (3840, 1080), SCREEN, SCREEN, all);
        assert_eq!(place, [all]);
    }
}
