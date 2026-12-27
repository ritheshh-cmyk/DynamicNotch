//! A small WinRT effect graph, avoiding Win2D and desktop screenshots.
use windows::{
    core::{implement, Interface, Result, GUID, HSTRING, PCWSTR},
    Foundation::{IPropertyValue, PropertyValue},
    Graphics::Effects::*,
    Win32::{
        Foundation::{E_INVALIDARG, E_NOTIMPL},
        Graphics::Direct2D::{CLSID_D2D1GaussianBlur, CLSID_D2D1Saturation},
        System::WinRT::Graphics::Direct2D::*,
    },
    UI::Composition::*,
};

#[derive(Clone, Copy)]
pub(super) enum FilterKind {
    Blur(f32),
    Rim,
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Filter(IGraphicsEffectSource, FilterKind);
impl IGraphicsEffectSource_Impl for Filter_Impl {}
impl IGraphicsEffect_Impl for Filter_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::from(match self.1 {
            FilterKind::Blur(_) => "Frost",
            FilterKind::Rim => "Rim",
        }))
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}
impl IGraphicsEffectD2D1Interop_Impl for Filter_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(match self.1 {
            FilterKind::Blur(_) => CLSID_D2D1GaussianBlur,
            FilterKind::Rim => CLSID_D2D1Saturation,
        })
    }
    fn GetNamedPropertyMapping(&self, _: &PCWSTR, _: *mut u32, _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(match self.1 {
            FilterKind::Blur(_) => 3,
            FilterKind::Rim => 1,
        })
    }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        match (self.1, index) {
            (FilterKind::Rim, 0) => PropertyValue::CreateSingle(1.75)?.cast(),
            (FilterKind::Blur(sigma), 0) => PropertyValue::CreateSingle(sigma)?.cast(),
            (FilterKind::Blur(_), 1) => PropertyValue::CreateUInt32(0)?.cast(), // speed
            (FilterKind::Blur(_), 2) => PropertyValue::CreateUInt32(1)?.cast(), // clamp at window edges
            _ => Err(E_INVALIDARG.into()),
        }
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.0.clone())
        } else {
            Err(E_INVALIDARG.into())
        }
    }
}

pub(super) fn brush(
    c: &Compositor,
    source: &CompositionBackdropBrush,
    kind: FilterKind,
) -> Result<CompositionEffectBrush> {
    let name = HSTRING::from("Desktop");
    let effect: IGraphicsEffect = Filter(CompositionEffectSourceParameter::Create(&name)?.cast()?, kind).into();
    let factory = c.CreateEffectFactory(&effect)?;
    let brush = factory.CreateBrush()?;
    brush.SetSourceParameter(&name, source)?;
    Ok(brush)
}

use super::v2;
use crate::util::Rect;

// Windows forbids transforming a HostBackdropBrush. Expose a clearer, more
// saturated band around an inset blurred center using two native clips.
// Both sample the live desktop and require no readback or animation loop.
pub(super) struct Rim {
    pub visual: SpriteVisual,
    clip: CompositionRoundedRectangleGeometry,
    bounds: Option<(Rect, f32)>,
}

impl Rim {
    pub fn new(c: &Compositor, source: &CompositionBackdropBrush) -> Result<Self> {
        let visual = c.CreateSpriteVisual()?;
        visual.SetRelativeSizeAdjustment(v2(1., 1.))?;
        let clip = c.CreateRoundedRectangleGeometry()?;
        visual.SetClip(&c.CreateGeometricClipWithGeometry(&clip)?)?;
        if brush(c, source, FilterKind::Rim).and_then(|b| visual.SetBrush(&b)).is_err() {
            visual.SetBrush(source)?;
        }
        Ok(Self { visual, clip, bounds: None })
    }
    pub fn update(&mut self, shape: Rect, radius: f32, opacity: f32) -> Result<()> {
        if self.bounds != Some((shape, radius)) {
            self.clip.SetOffset(v2(shape.x, shape.y))?;
            self.clip.SetSize(v2(shape.w, shape.h))?;
            self.clip.SetCornerRadius(v2(radius, radius))?;
            self.bounds = Some((shape, radius));
        }
        self.visual.SetOpacity(opacity)
    }
}
