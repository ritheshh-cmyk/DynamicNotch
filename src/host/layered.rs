//! Lightweight mode renders premultiplied pixels to a small, top-down DIB.
//! The render target and DC live for the lifetime of this backend, the bitmap
//! shrinks when the panel collapses. There is no D3D device or swap chain.
use windows::core::{Error, Result};
use windows::Win32::{
    Foundation::{COLORREF, HWND, POINT, RECT, SIZE},
    Graphics::{
        Direct2D::{
            Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
            *,
        },
        Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        Gdi::*,
    },
    UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA},
};

struct Buffer {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    size: SIZE,
}

impl Buffer {
    fn new(width: i32, height: i32) -> Result<Self> {
        unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let _ = DeleteObject(bitmap.into());
                return Err(Error::from_thread());
            }
            let old = SelectObject(dc, bitmap.into());
            if old.is_invalid() {
                let _ = DeleteDC(dc);
                let _ = DeleteObject(bitmap.into());
                return Err(Error::from_thread());
            }
            Ok(Self { dc, bitmap, old, size: SIZE { cx: width, cy: height } })
        }
    }
}
impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

pub struct Layered {
    hwnd: HWND,
    pub target: ID2D1DCRenderTarget,
    buffer: Buffer,
}
impl Layered {
    pub fn new(hwnd: HWND, factory: &ID2D1Factory1, w: i32, h: i32) -> Result<Self> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.,
            dpiY: 96.,
            ..Default::default()
        };
        unsafe {
            let target = factory.CreateDCRenderTarget(&props)?;
            let buffer = Buffer::new(w, h)?;
            target.BindDC(buffer.dc, &RECT { right: w, bottom: h, ..Default::default() })?;
            Ok(Self { hwnd, target, buffer })
        }
    }
    pub fn resize(&mut self, w: i32, h: i32) -> Result<()> {
        if self.buffer.size.cx != w || self.buffer.size.cy != h {
            let buffer = Buffer::new(w, h)?;
            unsafe {
                self.target.BindDC(buffer.dc, &RECT { right: w, bottom: h, ..Default::default() })?;
            }
            self.buffer = buffer;
        }
        Ok(())
    }
    pub fn present(&self) -> Result<()> {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            self.target.EndDraw(None, None)?;
            UpdateLayeredWindow(
                self.hwnd,
                None,
                None,
                Some(&self.buffer.size),
                Some(self.buffer.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        }
    }
}
