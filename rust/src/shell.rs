//! What the dock takes from the shell: names, icons and the wallpaper under the dock.

use crate::draw;
use crate::log;
use std::sync::mpsc::{Receiver, Sender, channel};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, PROPERTYKEY};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const WINDOW_ICON_TIMEOUT_MS: u32 = 200;

/// A square of premultiplied pixels.
pub struct Icon {
    pub pixels: Vec<u32>,
    pub size: i32,
}

/// Where an icon can come from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// Anything the shell can name: a file, a folder, `shell:AppsFolder\<app id>`.
    Item(String),
    /// An icon inside a file and its index.
    Resource(String, i32),
    /// The icon a window shows in its title bar.
    Window(isize),
    /// A file's preview, or its icon when it has none.
    Thumbnail(String),
}

impl Source {
    pub fn app(aumid: &str) -> Self {
        Self::Item(app_item(aumid))
    }
}

/// What to draw for a tile; the sources of one icon are tried in turn.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Picture {
    Single(Vec<Source>),
    Collage(Vec<Vec<Source>>),
}

pub fn app_item(aumid: &str) -> String {
    format!(r"shell:AppsFolder\{aumid}")
}

/// The name Start shows for an app id; none when Start does not know it.
pub fn app_name(aumid: &str) -> Option<String> {
    let item = HSTRING::from(app_item(aumid));
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&item, None).ok()?;
        let text = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let name = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        name.filter(|n| !n.is_empty())
    }
}

pub fn text_property(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    unsafe {
        let value = store.GetValue(key).ok()?;
        let text = PropVariantToStringAlloc(&value).ok()?;
        let copy = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast()));
        copy.filter(|t| !t.is_empty())
    }
}

const DESKTOP: &str = "바탕 화면";

/// The user's own folders that exist, with the names the menu shows.
pub fn known_folders() -> Vec<(&'static str, String)> {
    let all = [
        ("다운로드", FOLDERID_Downloads),
        ("문서", FOLDERID_Documents),
        ("사진", FOLDERID_Pictures),
        (DESKTOP, FOLDERID_Desktop),
    ];
    let find = |(label, id): (&'static str, GUID)| unsafe {
        let path = SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0.cast()));
        Some((label, text.filter(|p| std::path::Path::new(p).is_dir())?))
    };
    all.into_iter().filter_map(find).collect()
}

pub fn desktop() -> Option<String> {
    let mut folders = known_folders().into_iter();
    folders.find_map(|(name, path)| (name == DESKTOP).then_some(path))
}

/// Lets the user choose a folder; none when they change their mind.
pub fn pick_folder(owner: HWND) -> Result<Option<String>> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        if let Err(e) = dialog.Show(owner) {
            let changed_mind = e.code() == ERROR_CANCELLED.to_hresult();
            return if changed_mind { Ok(None) } else { Err(e) };
        }
        let path = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        Ok(Some(text?))
    }
}

/// The program's own icon.
pub fn logo() -> Picture {
    let program = std::env::current_exe().inspect_err(|e| log::warn(format!("no logo: {e}")));
    let file = program.map_or(String::new(), |p| p.to_string_lossy().into_owned());
    Picture::Single(vec![Source::Resource(file, 0)])
}

/// The text on the clipboard, if that is what is there.
pub fn pasted_text(owner: HWND) -> Option<String> {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    unsafe {
        OpenClipboard(owner)
            .inspect_err(|e| log::debug(format!("the clipboard is in use: {e}")))
            .ok()?;
        let text = GetClipboardData(CF_UNICODETEXT.0 as u32)
            .ok()
            .and_then(|data| {
                let memory = HGLOBAL(data.0);
                let from = GlobalLock(memory);
                let text = (!from.is_null()).then(|| PCWSTR(from.cast()).to_string());
                let _ = GlobalUnlock(memory);
                text?.ok()
            });
        if let Err(e) = CloseClipboard() {
            log::debug(format!("closing the clipboard: {e}"));
        }
        text
    }
}

/// Puts text on the clipboard.
pub fn copy_text(owner: HWND, text: &str) -> Result<()> {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        OpenClipboard(owner)?;
        let copied = (|| {
            EmptyClipboard()?;
            let memory = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2)?;
            let to = GlobalLock(memory);
            if to.is_null() {
                return Err(Error::from_win32());
            }
            std::ptr::copy_nonoverlapping(text.as_ptr(), to.cast(), text.len());
            // Reports an error when the lock count reaches zero, which is what we want.
            let _ = GlobalUnlock(memory);
            // The clipboard owns the memory from now on.
            SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(memory.0)).map(drop)
        })();
        CloseClipboard()?;
        copied
    }
}

/// Draws pictures on a thread of its own: shell objects can block, and a window may not answer.
pub struct IconLoader {
    jobs: Sender<(Picture, i32)>,
    pub done: Receiver<(Picture, i32, Option<Icon>)>,
}

impl IconLoader {
    /// `notify` runs on that thread each time a picture is ready.
    pub fn start(notify: impl Fn() + Send + 'static) -> Self {
        let (jobs, work) = channel();
        let (finished, done) = channel();
        std::thread::spawn(move || {
            let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if started.is_err() {
                log::warn(format!(
                    "starting COM on the icon thread failed: {started:?}"
                ));
            }
            for (picture, size) in work {
                let icon = draw_picture(&picture, size);
                if finished.send((picture, size, icon)).is_err() {
                    break;
                }
                notify();
            }
        });
        Self { jobs, done }
    }

    pub fn request(&self, picture: Picture, size: i32) {
        if self.jobs.send((picture, size)).is_err() {
            log::warn("the icon thread has ended");
        }
    }
}

fn draw_picture(picture: &Picture, size: i32) -> Option<Icon> {
    match picture {
        Picture::Single(sources) => first_icon(sources, size),
        Picture::Collage(apps) => Some(draw::collage(size, apps.len(), |i, slot| {
            first_icon(&apps[i], slot)
        })),
    }
}

fn first_icon(sources: &[Source], size: i32) -> Option<Icon> {
    sources.iter().find_map(|source| {
        load(source, size)
            .inspect_err(|e| log::debug(format!("no icon from {source:?}: {e}")))
            .ok()
    })
}

pub fn load(source: &Source, size: i32) -> Result<Icon> {
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        match source {
            Source::Item(name) => shell_picture(&wic, name, size, SIIGBF_ICONONLY),
            Source::Thumbnail(name) => shell_picture(&wic, name, size, SIIGBF_RESIZETOFIT),
            Source::Resource(file, index) => {
                let mut large = HICON::default();
                let file = HSTRING::from(file);
                SHDefExtractIconW(&file, *index, 0, Some(&mut large), None, size as u32).ok()?;
                if large.is_invalid() {
                    return Err(Error::new(E_FAIL, "the file has no such icon"));
                }
                let large = Owned::new(large);
                fit(&wic, &wic.CreateBitmapFromHICON(*large)?.cast()?, size)
            }
            Source::Window(handle) => {
                let icon = window_icon(HWND(*handle as _))
                    .ok_or_else(|| Error::new(E_FAIL, "the window has no icon"))?;
                fit(&wic, &wic.CreateBitmapFromHICON(icon)?.cast()?, size)
            }
        }
    }
}

/// An icon that somebody else owns.
pub fn from_icon(icon: HICON, size: i32) -> Result<Icon> {
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        fit(&wic, &wic.CreateBitmapFromHICON(icon)?.cast()?, size)
    }
}

/// A picture's file as a full square of this many pixels; what does not fit is cut at its ends.
pub fn decode(file: &[u8], size: i32) -> Result<Icon> {
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = SHCreateMemStream(Some(file)).ok_or_else(|| Error::from(E_OUTOFMEMORY))?;
        let decoder =
            wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let side = w.min(h);
        let middle = WICRect {
            X: ((w - side) / 2) as i32,
            Y: ((h - side) / 2) as i32,
            Width: side as i32,
            Height: side as i32,
        };
        let square = wic.CreateBitmapClipper()?;
        square.Initialize(&frame, &middle)?;
        fit(&wic, &square.cast()?, size)
    }
}

fn shell_picture(wic: &IWICImagingFactory, name: &str, size: i32, kind: SIIGBF) -> Result<Icon> {
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(name), None)?;
        let wanted = SIZE { cx: size, cy: size };
        let bitmap = Owned::new(factory.GetImage(wanted, kind)?);
        fit(wic, &shell_bitmap(wic, *bitmap)?, size)
    }
}

/// The window owns the icon, so it is not ours to destroy.
fn window_icon(window: HWND) -> Option<HICON> {
    let asked = [ICON_BIG, ICON_SMALL2].into_iter().find_map(|kind| {
        let mut answer = 0;
        unsafe {
            SendMessageTimeoutW(
                window,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                WINDOW_ICON_TIMEOUT_MS,
                Some(&mut answer),
            )
        };
        (answer != 0).then_some(answer)
    });
    let class = || match unsafe { GetClassLongPtrW(window, GCLP_HICON) } {
        0 => None,
        icon => Some(icon),
    };
    asked.or_else(class).map(|icon| HICON(icon as _))
}

fn shell_bitmap(wic: &IWICImagingFactory, bitmap: HBITMAP) -> Result<IWICBitmapSource> {
    unsafe {
        let mut shape = BITMAP::default();
        let length = size_of::<BITMAP>() as i32;
        if GetObjectW(bitmap, length, Some((&raw mut shape).cast())) == 0 {
            return Err(Error::new(E_FAIL, "the shell's bitmap is not readable"));
        }
        let (width, height) = (shape.bmWidth, shape.bmHeight);
        let pixels = bitmap_pixels(bitmap, width, height)
            .ok_or_else(|| Error::new(E_FAIL, "the shell's bitmap has no pixels"))?;
        // The shell usually hands out premultiplied pixels, but not always; a colour larger than alpha only
        // occurs in straight ones.
        let straight = |p: &u32| (0..3).any(|k| p >> (8 * k) & 0xFF > p >> 24);
        let format = if pixels.iter().all(|p| p >> 24 == 0) {
            // Some previews come without any alpha.
            GUID_WICPixelFormat32bppBGR
        } else if pixels.iter().any(straight) {
            GUID_WICPixelFormat32bppBGRA
        } else {
            GUID_WICPixelFormat32bppPBGRA
        };
        let bytes = std::slice::from_raw_parts(pixels.as_ptr().cast::<u8>(), pixels.len() * 4);
        let (width, height) = (width as u32, height as u32);
        wic.CreateBitmapFromMemory(width, height, &format, width * 4, bytes)?
            .cast()
    }
}

/// The picture scaled to fill a square as far as its shape allows.
fn fit(wic: &IWICImagingFactory, source: &IWICBitmapSource, size: i32) -> Result<Icon> {
    unsafe {
        let premultiplied = wic.CreateFormatConverter()?;
        premultiplied.Initialize(
            source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let (mut w, mut h) = (0, 0);
        source.GetSize(&mut w, &mut h)?;
        let scale = size as f32 / w.max(h).max(1) as f32;
        let fitted = |n: u32| ((n as f32 * scale).round() as u32).clamp(1, size as u32);
        let (w, h) = (fitted(w), fitted(h));
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&premultiplied, w, h, WICBitmapInterpolationModeFant)?;
        let mut pixels = vec![0u32; (size * size) as usize];
        let first = (size as u32 - h) / 2 * size as u32 + (size as u32 - w) / 2;
        let inside = &mut pixels[first as usize..];
        let bytes =
            std::slice::from_raw_parts_mut(inside.as_mut_ptr().cast::<u8>(), inside.len() * 4);
        scaler.CopyPixels(std::ptr::null(), size as u32 * 4, bytes)?;
        Ok(Icon { pixels, size })
    }
}

fn bitmap_pixels(bitmap: HBITMAP, width: i32, height: i32) -> Option<Vec<u32>> {
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u32; (width * height) as usize];
    let lines = unsafe {
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        lines
    };
    (lines == height).then_some(pixels)
}
