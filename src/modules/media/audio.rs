//! Core Audio interfaces live on the UI apartment only while the panel is open.
use super::*;
use crate::modules::controls::read_device_name;
use windows::core::{IUnknown, Interface, GUID, HRESULT, PCWSTR};
use windows::Win32::{
    Media::Audio::*,
    System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL},
};

#[derive(Default)]
pub(super) struct Panel {
    tab: usize,
    offset: usize,
    devices: Vec<(String, String, bool)>,
    sessions: Vec<(String, ISimpleAudioVolume)>,
    bass: Option<IAudioBass>,
    treble: Option<IAudioTreble>,
    status: String,
}

unsafe fn id(dev: &IMMDevice) -> Option<String> {
    let p = dev.GetId().ok()?;
    let value = p.to_string().ok();
    CoTaskMemFree(Some(p.0.cast()));
    value
}

// IPolicyConfig is optional. Query the specific interface and retain the
// Windows Settings fallback on versions that do not implement it.
#[repr(C)]
struct PolicyVtable {
    base: windows::core::IUnknown_Vtbl,
    preceding: [usize; 10],
    set_default: unsafe extern "system" fn(*mut std::ffi::c_void, PCWSTR, ERole) -> HRESULT,
}
unsafe fn switch(key: &str) -> bool {
    let Ok(client): windows::core::Result<IUnknown> =
        CoCreateInstance(&GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9), None, CLSCTX_ALL)
    else {
        return false;
    };
    let mut raw = std::ptr::null_mut();
    if client.query(&GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8), &mut raw).is_err() || raw.is_null() {
        return false;
    }
    let policy = IUnknown::from_raw(raw);
    let table = &**(policy.as_raw() as *const *const PolicyVtable);
    let name = crate::util::wide(key);
    let set = |name: &[u16], role| (table.set_default)(policy.as_raw(), PCWSTR(name.as_ptr()), role).is_ok();
    let Ok(api): windows::core::Result<IMMDeviceEnumerator> = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
    else {
        return false;
    };
    let previous = api.GetDefaultAudioEndpoint(eRender, eConsole).ok().and_then(|d| id(&d));
    if !set(&name, eConsole) {
        return false;
    }
    if set(&name, eMultimedia) {
        return true;
    }
    if let Some(old) = previous {
        let _ = set(&crate::util::wide(&old), eConsole);
    }
    false
}

unsafe fn tone<T: Interface>(part: &IPart) -> Option<T> {
    let mut ptr = std::ptr::null_mut();
    part.Activate(CLSCTX_ALL.0, &T::IID, Some(&mut ptr)).ok()?;
    (!ptr.is_null()).then(|| T::from_raw(ptr))
}
fn quantize(value: f32, min: f32, max: f32, step: f32) -> Option<f32> {
    if ![min, max, value, step].into_iter().all(f32::is_finite) || !(min..=max).contains(&value) || step <= 0. {
        return None;
    }
    Some((min + ((value - min) / step).round() * step).clamp(min, max))
}

struct Levels {
    before: Vec<f32>,
    after: Vec<f32>,
}
unsafe fn levels(band: &IPerChannelDbLevel, v: f32) -> Option<Levels> {
    let channels = band.GetChannelCount().ok()?;
    if !(1..=64).contains(&channels) {
        return None;
    }
    let mut before = Vec::new();
    let mut after = Vec::new();
    for channel in 0..channels {
        let (mut lo, mut hi, mut step) = (0., 0., 0.);
        band.GetLevelRange(channel, &mut lo, &mut hi, &mut step).ok()?;
        before.push(band.GetLevel(channel).ok()?);
        after.push(quantize(v, lo, hi, step)?);
    }
    Some(Levels { before, after })
}

unsafe fn apply_preset(b: &IPerChannelDbLevel, t: &IPerChannelDbLevel, low: f32, high: f32) -> bool {
    let (Some(bass), Some(treble)) = (levels(b, low), levels(t, high)) else { return false };
    if b.SetLevelAllChannels(&bass.after, None).is_ok() {
        if t.SetLevelAllChannels(&treble.after, None).is_ok() {
            return true;
        }
        let _ = t.SetLevelAllChannels(&treble.before, None);
    }
    let _ = b.SetLevelAllChannels(&bass.before, None);
    false
}

impl Panel {
    pub fn open(tab: usize) -> Self {
        let mut p = Self { tab, ..Default::default() };
        if unsafe { p.scan() }.is_err() {
            p.status = "Audio device unavailable. Try Refresh.".into();
        }
        p
    }
    unsafe fn scan(&mut self) -> windows::core::Result<()> {
        let api: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let default = api.GetDefaultAudioEndpoint(eRender, eConsole);
        if self.tab == 0 {
            let active = default.ok().and_then(|d| id(&d));
            let devices = api.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            for i in 0..devices.GetCount()? {
                let Ok(d) = devices.Item(i) else { continue };
                if let Some(key) = id(&d) {
                    self.devices.push((read_device_name(&d), key.clone(), Some(&key) == active.as_ref()));
                }
            }
        } else if self.tab == 1 {
            let mgr: IAudioSessionManager2 = default?.Activate(CLSCTX_ALL, None)?;
            let items = mgr.GetSessionEnumerator()?;
            for i in 0..items.GetCount()? {
                let Ok(c) = items.GetSession(i) else { continue };
                if c.GetState().ok() == Some(AudioSessionStateExpired) {
                    continue;
                }
                let Ok(vol) = c.cast::<ISimpleAudioVolume>() else { continue };
                let pid = c.cast::<IAudioSessionControl2>().and_then(|v| v.GetProcessId()).unwrap_or(0);
                let label = crate::modules::apps::process_exe_name(pid).unwrap_or_else(|| {
                    if pid == 0 {
                        "System sounds".into()
                    } else {
                        format!("App {pid}")
                    }
                });
                self.sessions.push((label, vol));
            }
        } else {
            let path: IDeviceTopology = default?.Activate(CLSCTX_ALL, None)?;
            // Only follow the active render endpoint's signal path. Other
            // subunits on a shared adapter can belong to unrelated devices.
            let entry = path.GetConnector(0)?.GetConnectedTo()?.cast::<IPart>()?;
            let mut queue = std::collections::VecDeque::from([entry]);
            let mut seen = std::collections::HashSet::new();
            while let Some(part) = queue.pop_front() {
                if seen.len() >= 96 {
                    break;
                }
                if !seen.insert(part.GetLocalId()?) {
                    continue;
                }
                if self.bass.is_none() {
                    self.bass = tone(&part);
                }
                if self.treble.is_none() {
                    self.treble = tone(&part);
                }
                if self.bass.is_some() && self.treble.is_some() {
                    break;
                }
                if let Ok(parts) = part.EnumPartsIncoming() {
                    for i in 0..parts.GetCount()?.min(96) {
                        if queue.len() >= 96 {
                            break;
                        }
                        if let Ok(child) = parts.GetPart(i) {
                            queue.push_back(child);
                        }
                    }
                }
            }
        }
        Ok(())
    }
    pub fn draw(&mut self, ui: &mut Ui, r: Rect) -> bool {
        let style = ButtonStyle::filled(Color::white(0.1)).fg(palette::TEXT);
        let box_at = |i: usize, n: usize, y: f32| {
            let w = (r.w + 5.) / n as f32;
            Rect::new(r.x + w * i as f32, r.y + y, w - 5., 27.)
        };
        for (i, label) in ["Output", "Mixer", "EQ", "Refresh", "Player"].iter().enumerate() {
            if ui.pill_button(
                box_at(i, 5, 0.),
                label,
                None,
                if i == self.tab { ButtonStyle::filled(palette::TEAL.with_a(0.27)).fg(palette::TEXT) } else { style },
            ) {
                if i == 4 {
                    return true;
                }
                *self = Self::open(if i == 3 { self.tab } else { i });
                ui.fx.redraw = true;
                return false;
            }
        }
        let total = if self.tab == 0 { self.devices.len() } else { self.sessions.len() };
        if self.tab == 2 {
            let supported = self.bass.is_some() && self.treble.is_some();
            let msg = if supported {
                "Driver EQ presets adjust bass and treble on the active device."
            } else {
                "This driver does not expose both bass and treble. Check Windows sound enhancements."
            };
            ui.p.text(msg, Rect::new(r.x, r.y + 40., r.w, 50.), &TextStyle::new(13., palette::TEXT).wrap());
            if let (Some(b), Some(t)) = (&self.bass, &self.treble) {
                for (i, (name, low, high)) in
                    [("Flat", 0., 0.), ("Warm", 3., 0.), ("Voice", -3., 2.), ("Bright", 0., 3.)].into_iter().enumerate()
                {
                    if ui.pill_button(box_at(i, 4, 98.), name, None, style) {
                        self.status = if unsafe { apply_preset(b, t, low, high) } {
                            format!("{name} applied")
                        } else {
                            "Driver rejected one or more levels".into()
                        };
                        ui.fx.redraw = true;
                    }
                }
            }
        } else if total == 0 {
            ui.empty_state(
                Rect::new(r.x, r.y + 36., r.w, 90.),
                Icon::Music,
                if self.tab == 0 { "No active outputs" } else { "Play audio and refresh" },
            );
        }
        for i in self.offset..total.min(self.offset + 4) {
            let y = 34. + (i - self.offset) as f32 * 33.;
            let row = box_at(0, 1, y);
            if self.tab == 0 {
                let (name, key, selected) = &self.devices[i];
                let label = if *selected { format!("Playing on  {name}") } else { name.clone() };
                if ui.pill_button(row, &label, None, style) {
                    let ok = unsafe { switch(key) };
                    *self = Self::open(0);
                    if !ok {
                        self.status = "Use Windows to switch output.".into()
                    }
                    ui.fx.redraw = true;
                    return false;
                }
            } else {
                let (name, vol) = &self.sessions[i];
                let value = unsafe { vol.GetMasterVolume() }.unwrap_or_default();
                let muted = unsafe { vol.GetMute() }.unwrap_or_default().as_bool();
                let label = Rect::new(row.x, row.y, row.w * 0.37, row.h);
                ui.p.text(name, label, &TextStyle::new(12., palette::TEXT));
                let bar = Rect::new(label.right() + 6., row.y + 10., row.w * 0.63 - 89., 7.);
                ui.p.fill_rounded(bar, 3., Color::white(0.18));
                ui.p.fill_rounded(Rect::new(bar.x, bar.y, bar.w * value, bar.h), 3., palette::TEAL);
                if let Some(v) = ui.slider_fraction(bar) {
                    if unsafe { vol.SetMasterVolume(v, std::ptr::null()) }.is_err() {
                        self.status = "Refresh this session".into()
                    }
                    ui.fx.redraw = true;
                }
                if ui.pill_button(
                    Rect::new(row.right() - 74., row.y, 74., row.h),
                    if muted { "Unmute" } else { "Mute" },
                    None,
                    style,
                ) {
                    if unsafe { vol.SetMute(!muted, std::ptr::null()) }.is_err() {
                        self.status = "Refresh this session".into()
                    }
                    ui.fx.redraw = true;
                }
            }
        }
        if total > 4 && ui.pill_button(box_at(0, 4, 177.), "More", None, style) {
            self.offset = if self.offset + 4 >= total { 0 } else { self.offset + 4 };
            ui.fx.redraw = true;
        }
        let mut status = box_at(1, 4, 177.);
        status.w *= 2.;
        ui.p.text(&self.status, status, &TextStyle::new(11., palette::TEXT_DIM));
        if ui.pill_button(box_at(3, 4, 177.), "Windows", None, style) {
            crate::sys::shell_open(if self.tab == 1 { "ms-settings:apps-volume" } else { "ms-settings:sound" })
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn driver_levels_respect_channel_ranges_and_steps() {
        assert_eq!(quantize(-2.9, -6., 6., 0.5), Some(-3.));
        assert_eq!(quantize(3., -6., 2., 0.5), None);
        assert_eq!(quantize(0., -6., 6., 0.), None);
        assert_eq!(quantize(1., f32::NAN, 2., 1.), None);
    }
}
