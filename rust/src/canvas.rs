//! Pixels drawn on the CPU, handed to the compositor once. Everything after that (moving, scaling, blending)
//! is done by DWM without this process drawing again.

use windows::Foundation::{AsyncStatus, Size};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::SizeInt32;
use windows::UI::Composition::*;
use windows::Win32::Foundation::{HMODULE, POINT};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::System::WinRT::Composition::*;
use windows::core::*;

#[derive(Clone)]
pub struct Canvas {
    compositor: Compositor,
    device: CompositionGraphicsDevice,
    d3d: ID3D11Device,
    context: ID3D11DeviceContext,
}

pub struct Picture {
    pub brush: CompositionBrush,
    surface: ICompositionDrawingSurfaceInterop,
}

impl Canvas {
    /// `hardware` uses the graphics driver, else Windows' software device (WARP). Only uploads go through it.
    pub fn new(compositor: &Compositor, hardware: bool) -> Result<Self> {
        let kind = if hardware {
            D3D_DRIVER_TYPE_HARDWARE
        } else {
            D3D_DRIVER_TYPE_WARP
        };
        let (mut device, mut context) = (None, None);
        unsafe {
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED;
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        let d3d: ID3D11Device = device.ok_or_else(Error::from_win32)?;
        let device = unsafe {
            compositor
                .cast::<ICompositorInterop>()?
                .CreateGraphicsDevice(&d3d)?
        };
        Ok(Self {
            compositor: compositor.clone(),
            device,
            d3d,
            context: context.ok_or_else(Error::from_win32)?,
        })
    }

    pub fn picture(&self, width: i32, height: i32) -> Result<Picture> {
        let size = Size {
            Width: width as f32,
            Height: height as f32,
        };
        let surface = self.device.CreateDrawingSurface(
            size,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        let brush = self.compositor.CreateSurfaceBrushWithSurface(&surface)?;
        brush.SetStretch(CompositionStretch::Fill)?;
        Ok(Picture {
            brush: brush.cast()?,
            surface: surface.cast()?,
        })
    }

    pub fn upload(&self, picture: &Picture, width: i32, pixels: &[u32]) -> Result<()> {
        let height = pixels.len() as i32 / width;
        unsafe {
            // The surface may live inside a shared texture, at an offset that changes with every draw.
            let mut at = POINT::default();
            let texture: ID3D11Texture2D = picture.surface.BeginDraw(None, &mut at)?;
            let area = D3D11_BOX {
                left: at.x as u32,
                top: at.y as u32,
                front: 0,
                right: (at.x + width) as u32,
                bottom: (at.y + height) as u32,
                back: 1,
            };
            self.context.UpdateSubresource(
                &texture,
                0,
                Some(&area),
                pixels.as_ptr().cast(),
                width as u32 * 4,
                0,
            );
            picture.surface.EndDraw()
        }
    }
    /// The pixels DWM makes of `visual`. `pump` runs this thread's messages, which the answer needs.
    pub fn capture(
        &self,
        visual: &ContainerVisual,
        width: i32,
        height: i32,
        pump: impl Fn(),
    ) -> Result<Vec<u32>> {
        let size = SizeInt32 {
            Width: width,
            Height: height,
        };
        let work = self.device.CaptureAsync(
            visual,
            size,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
            1.0,
        )?;
        while work.Status()? == AsyncStatus::Started {
            pump();
        }
        let surface: ICompositionDrawingSurfaceInterop2 = work.GetResults()?.cast()?;
        let shape = D3D11_TEXTURE2D_DESC {
            Width: width as u32,
            Height: height as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        unsafe {
            let mut texture = None;
            self.d3d.CreateTexture2D(&shape, None, Some(&mut texture))?;
            let texture = texture.ok_or_else(Error::from_win32)?;
            surface.CopySurface(&texture, 0, 0, None)?;
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&texture, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let pixels = (0..height as usize)
                .flat_map(|y| {
                    let row = map
                        .pData
                        .cast::<u8>()
                        .add(y * map.RowPitch as usize)
                        .cast::<u32>();
                    std::slice::from_raw_parts(row, width as usize)
                })
                .copied()
                .collect();
            self.context.Unmap(&texture, 0);
            Ok(pixels)
        }
    }
}
