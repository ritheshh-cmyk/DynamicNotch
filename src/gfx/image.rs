//! CPU-side images (premultiplied BGRA) + WIC decoding.
//!
//! Decoding happens on worker threads; the UI thread lazily uploads the
//! pixels to a D2D bitmap the first time an image is drawn.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use windows::core::Result;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

use crate::util::Color;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct ImageData {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA, tightly packed.
    pub pixels: Arc<Vec<u8>>,
    /// Dominant vivid color, used to tint UI accents (e.g. visualizer bars).
    pub accent: Option<Color>,
    pub dominant: Option<Color>,
}

impl std::fmt::Debug for ImageData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ImageData#{}({}x{})", self.id, self.width, self.height)
    }
}

impl ImageData {
    pub fn from_pbgra(width: u32, height: u32, pixels: Vec<u8>) -> Self {
        let (dominant, accent) = palette(&pixels);
        Self { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), width, height, pixels: Arc::new(pixels), dominant, accent }
    }
}

/// Decode any WIC-supported image (PNG, JPEG, BMP, GIF, WebP with codec...)
/// and downscale so the longest side is at most `max_side`.
/// COM must be initialised on the calling thread.
pub fn decode(bytes: &[u8], max_side: u32) -> Option<ImageData> {
    unsafe { decode_inner(bytes, max_side).ok() }
}

unsafe fn decode_inner(bytes: &[u8], max_side: u32) -> Result<ImageData> {
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
    let stream = wic.CreateStream()?;
    stream.InitializeFromMemory(bytes)?;
    let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
    let frame = decoder.GetFrame(0)?;
    let source: IWICBitmapSource = windows::core::Interface::cast(&frame)?;
    from_source(&wic, &source, max_side)
}

pub unsafe fn from_source(wic: &IWICImagingFactory, source: &IWICBitmapSource, max_side: u32) -> Result<ImageData> {
    let (mut w, mut h) = (0u32, 0u32);
    source.GetSize(&mut w, &mut h)?;
    if w == 0 || h == 0 {
        return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL));
    }
    let k = (max_side as f32 / w.max(h) as f32).min(1.0);
    let nw = ((w as f32 * k).round() as u32).max(1);
    let nh = ((h as f32 * k).round() as u32).max(1);
    let scaled: IWICBitmapSource = if nw != w || nh != h {
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(source, nw, nh, WICBitmapInterpolationModeHighQualityCubic)?;
        windows::core::Interface::cast(&scaler)?
    } else {
        source.clone()
    };
    let conv = wic.CreateFormatConverter()?;
    conv.Initialize(
        &scaled,
        &GUID_WICPixelFormat32bppPBGRA,
        WICBitmapDitherTypeNone,
        None,
        0.0,
        WICBitmapPaletteTypeCustom,
    )?;
    let mut buf = vec![0u8; (nw * nh * 4) as usize];
    conv.CopyPixels(std::ptr::null(), nw * 4, &mut buf)?;
    Ok(ImageData::from_pbgra(nw, nh, buf))
}

/// One bounded pass over the decoded bitmap. Keep population and chroma
/// separate so the glass can follow a dark cover with a bright motif.
fn palette(px: &[u8]) -> (Option<Color>, Option<Color>) {
    let mut bins = [[0u32; 4]; 512];
    let step = (px.len() / 4).div_ceil(4096).max(1);
    for p in px.as_chunks::<4>().0.iter().step_by(step) {
        if p[3] < 128 {
            continue;
        }
        let channel = |i: usize| (p[i] as u32 * 255 / p[3] as u32).min(255);
        let (r, g, b) = (channel(2), channel(1), channel(0));
        let bin = &mut bins[((r >> 5) * 64 + (g >> 5) * 8 + (b >> 5)) as usize];
        bin[0] += 1;
        bin[1] += r;
        bin[2] += g;
        bin[3] += b;
    }
    let mut count = 0;
    let mut best = 0.;
    let (mut base, mut accent) = (None, None);
    for [n, r, g, b] in bins {
        if n == 0 {
            continue;
        }
        let scale = 1. / (255. * n as f32);
        let c = Color::rgba(r as f32 * scale, g as f32 * scale, b as f32 * scale, 1.);
        if n > count {
            base = Some(c);
            count = n;
        }
        let hi = c.r.max(c.g).max(c.b);
        let chroma = hi - c.r.min(c.g).min(c.b);
        let score = chroma * hi * (n as f32).powf(0.22);
        if chroma > 0.09 && score > best {
            best = score;
            accent = Some(c.brighten_for_dark());
        }
    }
    (base, accent.or(base.map(|_| Color::white(0.92))))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separates_background_from_small_vivid_detail() {
        let mut pixels = [16, 60, 18, 255].repeat(80);
        pixels.extend([22, 240, 200, 255].repeat(20));
        let (base, accent) = palette(&pixels);
        assert!(base.unwrap().r < 0.1 && accent.unwrap().r > 0.75);
        assert!(palette(&[0, 0, 0, 0]).0.is_none());
        assert!(palette(&[22, 22, 22, 255]).1.unwrap().g > 0.9);
    }
}
