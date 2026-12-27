//! Quick Controls + Keep Awake ("Caffeine"), Mic Mute, Output Mute, Screen Snip & Lock PC.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::core::{w, BSTR, PCWSTR};
use windows::Win32::Foundation::{LPARAM, PROPERTYKEY, WIN32_ERROR, WPARAM};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eConsole, eRender, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize, CLSCTX_ALL, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, STGM_READ,
};
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows::Win32::System::Registry::{RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::Variant::{VariantClear, VARIANT, VT_BSTR, VT_I4, VT_LPWSTR, VT_UI1, VT_UI4};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WBEM_INFINITE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

use super::{Activity, CardSize, Cx, Indicator, Module, ModuleId, Peek, Slot, SystemEvent};
use crate::gfx::{Icon, TextStyle};
use crate::sys;
use crate::ui::{ButtonStyle, Ui};
use crate::util::{palette, truncate_chars, wide, Color, Rect};

const ID: ModuleId = "controls";
const SYNC_INTERVAL: Duration = Duration::from_millis(800);
const PERSONALIZE_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const PKEY_FRIENDLY_NAME: PROPERTYKEY =
    PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };

mod devices;
mod hardware;
pub struct Controls {
    devices: devices::Devices,
    keep_awake: bool,
    mic_muted: bool,
    out_muted: bool,
    vol_level: f32,
    mic_level: f32,
    brightness: Option<u8>,
    brightness_pending: bool,
    apps_light: bool,
    out_device: String,
    mic_device: String,
    last_sync: Option<Instant>,
}

impl Controls {
    pub fn new() -> Self {
        Self {
            devices: Default::default(),
            keep_awake: false,
            mic_muted: false,
            out_muted: false,
            vol_level: 0.7,
            mic_level: 1.0,
            brightness: None,
            brightness_pending: false,
            apps_light: false,
            out_device: String::new(),
            mic_device: String::new(),
            last_sync: None,
        }
    }

    fn set_awake(&mut self, on: bool) {
        self.keep_awake = on;
        unsafe {
            let flags = if on { ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED } else { ES_CONTINUOUS };
            SetThreadExecutionState(flags);
        }
        crate::log!("controls: keep_awake={on}");
    }

    fn sync_audio(&mut self) {
        if let Some((m, lvl, name)) = get_endpoint_state(true) {
            self.mic_muted = m;
            self.mic_level = lvl;
            self.mic_device = name;
        }
        if let Some((m, lvl, name)) = get_endpoint_state(false) {
            self.out_muted = m;
            self.vol_level = lvl;
            self.out_device = name;
        }
        self.apps_light = read_apps_light_theme();
        self.last_sync = Some(Instant::now());
    }

    // WMI may block on external monitors. Only query it when opening Controls.
    fn refresh_brightness(&mut self, cx: &Cx) {
        if self.brightness_pending {
            return;
        }
        let bus = cx.bus.clone();
        self.brightness_pending = crate::modules::background(move || {
            let level = unsafe {
                if CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() {
                    let value = get_wmi_brightness();
                    CoUninitialize();
                    value
                } else {
                    None
                }
            };
            bus.to_module(ID, level);
        });
    }

    fn sync_audio_throttled(&mut self) {
        let stale = self.last_sync.is_none_or(|t| t.elapsed() >= SYNC_INTERVAL);
        if stale {
            self.sync_audio();
        }
    }

    fn toggle_windows_theme(&mut self) {
        let next = !self.apps_light;
        self.apps_light = next;
        let _ = std::thread::Builder::new().name("set-win-theme".into()).spawn(move || {
            write_windows_theme(next);
        });
        crate::log!("controls: windows_light_theme={next}");
    }

    fn set_mic_mute(&mut self, mute: bool) {
        if set_endpoint_mute(true, mute) {
            self.mic_muted = mute;
        } else {
            self.sync_audio();
        }
        crate::log!("controls: mic_muted={}", self.mic_muted);
    }

    fn set_out_mute(&mut self, mute: bool) {
        if set_endpoint_mute(false, mute) {
            self.out_muted = mute;
        } else {
            self.sync_audio();
        }
        crate::log!("controls: out_muted={}", self.out_muted);
    }

    fn set_out_volume(&mut self, level: f32) {
        let lvl = level.clamp(0.0, 1.0);
        if set_endpoint_level(false, lvl) {
            self.vol_level = lvl;
            if lvl > 0.01 && self.out_muted {
                let _ = set_endpoint_mute(false, false);
                self.out_muted = false;
            }
        }
    }

    fn set_mic_volume(&mut self, level: f32) {
        let lvl = level.clamp(0.0, 1.0);
        if set_endpoint_level(true, lvl) {
            self.mic_level = lvl;
            if lvl > 0.01 && self.mic_muted {
                let _ = set_endpoint_mute(true, false);
                self.mic_muted = false;
            }
        }
    }

    fn set_screen_brightness(&mut self, pct: u8) {
        let clamped = pct.min(100);
        self.brightness = Some(clamped);
        let _ = std::thread::Builder::new().name("set-brightness".into()).spawn(move || {
            set_wmi_brightness(clamped);
        });
    }
}

fn get_endpoint_state(capture: bool) -> Option<(bool, f32, String)> {
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let flow = if capture { eCapture } else { eRender };
        let device = enumerator.GetDefaultAudioEndpoint(flow, eConsole).ok()?;
        let name = read_device_name(&device);
        let vol: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None).ok()?;
        let muted = vol.GetMute().ok()?.as_bool();
        let level = vol.GetMasterVolumeLevelScalar().unwrap_or(0.0).clamp(0.0, 1.0);
        Some((muted, level, name))
    }
}

pub(crate) unsafe fn read_device_name(dev: &IMMDevice) -> String {
    let Ok(store) = dev.OpenPropertyStore(STGM_READ) else { return String::new() };
    let Ok(mut pv) = store.GetValue(&PKEY_FRIENDLY_NAME) else { return String::new() };
    let inner = &pv.Anonymous.Anonymous;
    let name =
        if inner.vt == VT_LPWSTR { inner.Anonymous.pwszVal.to_string().unwrap_or_default() } else { String::new() };
    let _ = PropVariantClear(&mut pv);
    name.replace("(R)", "").replace("(TM)", "").replace("  ", " ")
}

fn set_endpoint_mute(capture: bool, mute: bool) -> bool {
    unsafe {
        let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return false;
        };
        let flow = if capture { eCapture } else { eRender };
        let Ok(device) = enumerator.GetDefaultAudioEndpoint(flow, eConsole) else {
            return false;
        };
        let Ok(vol) = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) else {
            return false;
        };
        vol.SetMute(mute, std::ptr::null()).is_ok()
    }
}

fn set_endpoint_level(capture: bool, level: f32) -> bool {
    unsafe {
        let Ok(enumerator) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else {
            return false;
        };
        let flow = if capture { eCapture } else { eRender };
        let Ok(device) = enumerator.GetDefaultAudioEndpoint(flow, eConsole) else {
            return false;
        };
        let Ok(vol) = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) else {
            return false;
        };
        vol.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null()).is_ok()
    }
}

unsafe fn connect_wmi() -> Option<IWbemServices> {
    connect_namespace(r"ROOT\WMI")
}
unsafe fn connect_namespace(namespace: &str) -> Option<IWbemServices> {
    let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
    let empty = BSTR::new();
    let svc = locator.ConnectServer(&BSTR::from(namespace), &empty, &empty, &empty, 0, &empty, None).ok()?;
    CoSetProxyBlanket(
        &svc,
        10,
        0,
        PCWSTR::null(),
        RPC_C_AUTHN_LEVEL_CALL,
        RPC_C_IMP_LEVEL_IMPERSONATE,
        None,
        EOAC_NONE,
    )
    .ok()?;
    Some(svc)
}

fn get_wmi_brightness() -> Option<u8> {
    unsafe {
        let svc = connect_wmi()?;
        let enumerator = svc
            .ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from("SELECT CurrentBrightness FROM WmiMonitorBrightness"),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
            .ok()?;
        let mut objs: [Option<IWbemClassObject>; 1] = [None];
        let mut n = 0u32;
        enumerator.Next(WBEM_INFINITE, &mut objs, &mut n).ok().ok()?;
        let obj = objs[0].take()?;
        let mut v = VARIANT::default();
        obj.Get(w!("CurrentBrightness"), 0, &mut v, None, None).ok()?;
        let inner = &v.Anonymous.Anonymous;
        let out = match inner.vt {
            VT_UI1 => Some(inner.Anonymous.bVal),
            VT_I4 => Some(inner.Anonymous.lVal.clamp(0, 100) as u8),
            VT_UI4 => Some(inner.Anonymous.ulVal.min(100) as u8),
            _ => None,
        };
        let _ = VariantClear(&mut v);
        out
    }
}

fn read_apps_light_theme() -> bool {
    unsafe {
        let mut val = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let ok = RegGetValueW(
            HKEY_CURRENT_USER,
            PERSONALIZE_KEY,
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        ) == WIN32_ERROR(0);
        ok && val != 0
    }
}

fn write_windows_theme(light: bool) {
    let val: u32 = u32::from(light);
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PERSONALIZE_KEY,
            w!("AppsUseLightTheme"),
            REG_DWORD.0,
            Some(&val as *const u32 as *const _),
            4,
        );
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PERSONALIZE_KEY,
            w!("SystemUsesLightTheme"),
            REG_DWORD.0,
            Some(&val as *const u32 as *const _),
            4,
        );
        let msg = wide("ImmersiveColorSet");
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(msg.as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            250,
            None,
        );
    }
}

fn set_wmi_brightness(pct: u8) {
    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        struct ComGuard(bool);
        impl Drop for ComGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe { CoUninitialize() };
                }
            }
        }
        let _guard = ComGuard(com_ok);

        let Some(svc) = connect_wmi() else { return };
        let Ok(enumerator) = svc.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT * FROM WmiMonitorBrightnessMethods"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        ) else {
            return;
        };
        let mut objs: [Option<IWbemClassObject>; 1] = [None];
        let mut n = 0u32;
        if enumerator.Next(WBEM_INFINITE, &mut objs, &mut n).is_err() {
            return;
        }
        let Some(inst) = objs[0].take() else { return };
        let mut path_v = VARIANT::default();
        if inst.Get(w!("__PATH"), 0, &mut path_v, None, None).is_err() {
            return;
        }
        let path_bstr = if path_v.Anonymous.Anonymous.vt == VT_BSTR {
            (*path_v.Anonymous.Anonymous.Anonymous.bstrVal).clone()
        } else {
            let _ = VariantClear(&mut path_v);
            return;
        };
        let _ = VariantClear(&mut path_v);

        let mut cls: Option<IWbemClassObject> = None;
        if svc
            .GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), Default::default(), None, Some(&mut cls), None)
            .is_err()
        {
            return;
        }
        let Some(cls) = cls else { return };
        let mut in_cls: Option<IWbemClassObject> = None;
        if cls.GetMethod(w!("WmiSetBrightness"), 0, &mut in_cls, std::ptr::null_mut()).is_err() {
            return;
        }
        let Some(in_cls) = in_cls else { return };
        let Ok(in_params) = in_cls.SpawnInstance(0) else { return };

        let mut v_timeout = VARIANT::default();
        (*v_timeout.Anonymous.Anonymous).vt = VT_UI4;
        (*v_timeout.Anonymous.Anonymous).Anonymous.ulVal = 0;
        let _ = in_params.Put(w!("Timeout"), 0, &v_timeout, 0);

        let mut v_bright = VARIANT::default();
        (*v_bright.Anonymous.Anonymous).vt = VT_UI1;
        (*v_bright.Anonymous.Anonymous).Anonymous.bVal = pct.min(100);
        let _ = in_params.Put(w!("Brightness"), 0, &v_bright, 0);

        let _ = svc.ExecMethod(
            &path_bstr,
            &BSTR::from("WmiSetBrightness"),
            Default::default(),
            None,
            &in_params,
            None,
            None,
        );
        let _ = std::ptr::null::<c_void>();
    }
}

impl Module for Controls {
    fn id(&self) -> ModuleId {
        ID
    }
    fn title(&self) -> &str {
        "Controls"
    }
    fn icon(&self) -> Icon {
        Icon::Bolt
    }

    fn start(&mut self, cx: &mut Cx) {
        self.devices.init();
        if cx.cfg.controls.keep_awake_default {
            self.set_awake(true);
        }
    }

    fn stop(&mut self) {
        self.devices = Default::default();
        self.brightness_pending = false;
        if self.keep_awake {
            self.set_awake(false);
        }
    }

    fn on_message(&mut self, msg: Box<dyn std::any::Any + Send>, cx: &mut Cx) {
        if let Some(text) = msg.downcast_ref::<String>() {
            self.devices.status = text.clone();
            cx.fx.redraw = true;
            return;
        }
        if let Ok(level) = msg.downcast::<Option<u8>>() {
            self.brightness_pending = false;
            self.brightness = *level;
            cx.fx.redraw = true;
        }
    }

    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {
        match ev {
            SystemEvent::DrivesChanged => self.devices.drives_changed(cx),
            SystemEvent::Command { verb, .. } if matches!(verb.as_str(), "louder" | "quieter") => {
                self.sync_audio_throttled();
                self.set_out_volume(self.vol_level + if verb == "louder" { 0.02 } else { -0.02 });
                cx.fx.redraw = true;
            }
            SystemEvent::Page(None) => {
                self.devices.action = None;
            }
            SystemEvent::Page(Some(ID)) => {
                self.devices.refresh(cx);
                self.sync_audio_throttled();
                self.refresh_brightness(cx);
            }
            SystemEvent::Command { verb, args } if verb == "controls" || verb == "caffeine" || verb == "awake" => {
                let sub = if verb == "controls" {
                    args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default()
                } else {
                    "awake".to_string()
                };
                let arg = if verb == "controls" {
                    args.get(1).map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "toggle".into())
                } else {
                    args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "toggle".into())
                };
                match sub.as_str() {
                    "awake" | "caffeine" => {
                        let next = match arg.as_str() {
                            "on" | "1" | "true" => true,
                            "off" | "0" | "false" => false,
                            _ => !self.keep_awake,
                        };
                        self.set_awake(next);
                        cx.fx.peek(
                            Peek::new(
                                Icon::Bolt,
                                if next { palette::ORANGE } else { palette::TEXT_DIM },
                                if next { "Keep Awake enabled" } else { "Keep Awake disabled" },
                                if next { "Screen and PC will stay awake" } else { "Normal sleep timer restored" },
                            )
                            .key("controls-awake")
                            .duration_ms(2200)
                            .page(ID),
                        );
                    }
                    "mic" => {
                        self.sync_audio();
                        let next = match arg.as_str() {
                            "on" | "mute" | "1" | "true" => true,
                            "off" | "unmute" | "0" | "false" => false,
                            _ => !self.mic_muted,
                        };
                        self.set_mic_mute(next);
                        cx.fx.peek(
                            Peek::new(
                                Icon::Mic,
                                if self.mic_muted { palette::RED } else { palette::GREEN },
                                if self.mic_muted { "Microphone muted" } else { "Microphone unmuted" },
                                "Default recording device",
                            )
                            .key("controls-mic")
                            .duration_ms(2000)
                            .page(ID),
                        );
                    }
                    "mute" | "audio" | "output" | "volume" => {
                        self.sync_audio();
                        let next = match arg.as_str() {
                            "on" | "mute" | "1" | "true" => true,
                            "off" | "unmute" | "0" | "false" => false,
                            _ => !self.out_muted,
                        };
                        self.set_out_mute(next);
                    }
                    "snip" | "screenshot" => {
                        cx.fx.collapse = true;
                        sys::shell_open("ms-screenclip:");
                    }
                    "lock" => {
                        cx.fx.collapse = true;
                        unsafe {
                            let _ = LockWorkStation();
                        }
                    }
                    _ => {}
                }
                cx.fx.redraw = true;
            }
            _ => {}
        }
    }

    fn activity(&self) -> Option<Activity> {
        if self.keep_awake {
            Some(Activity {
                priority: 15,
                left: Slot::Icon(Icon::Bolt, palette::ORANGE),
                right: Slot::Text("Awake".into(), palette::ORANGE),
                wing: 1.5,
                page: Some(ID),
            })
        } else {
            None
        }
    }

    fn indicators(&self, out: &mut Vec<Indicator>) {
        if self.keep_awake {
            out.push(Indicator {
                color: palette::ORANGE,
                icon: Some(Icon::Bolt),
                label: Some("Keep Awake".into()),
                battery: None,
                dot: true,
            });
        }
        if self.mic_muted {
            out.push(Indicator {
                color: palette::RED,
                icon: Some(Icon::Mic),
                label: Some("Mic Muted".into()),
                battery: None,
                dot: true,
            });
        }
    }

    fn card(&self) -> Option<CardSize> {
        (self.keep_awake || self.mic_muted).then_some(CardSize::Small)
    }

    fn draw_card(&mut self, ui: &mut Ui, r: Rect) {
        if ui.card(r, true) {
            ui.fx.open_page = Some(ID);
        }
        let inner = r.inset_xy(12.0, 0.0);
        let (icon, color, label) = if self.keep_awake {
            (Icon::Bolt, palette::ORANGE, "Keep Awake ON")
        } else {
            (Icon::Mic, palette::RED, "Mic Muted")
        };
        ui.p.icon(icon, Rect::new(inner.x, r.cy() - 9.0, 18.0, 18.0), color);
        ui.p.text(
            label,
            Rect::new(inner.x + 26.0, r.y, inner.w - 26.0, r.h),
            &TextStyle::new(12.5, palette::TEXT).medium(),
        );
    }

    fn has_page(&self) -> bool {
        true
    }

    fn next_tick(&self) -> Option<Instant> {
        self.devices.deadline()
    }
    fn on_tick(&mut self, cx: &mut Cx) {
        self.devices.tick(cx);
    }
    fn page_height(&self, _w: f32) -> f32 {
        if self.devices.open {
            302.0
        } else {
            182.0
        }
    }

    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {
        if self.devices.open {
            self.devices.draw(ui, r);
            return;
        }
        self.sync_audio_throttled();
        let (head, body) = r.split_top(20.0, 6.0);
        let dev_hint = if self.out_device.is_empty() {
            "QUICK CONTROLS".to_string()
        } else {
            format!("QUICK CONTROLS  ·  {}", truncate_chars(&self.out_device, 36).to_uppercase())
        };
        ui.caption(&dev_hint, Rect::new(head.x, head.y, head.w - 92.0, head.h));
        if ui.pill_button(
            Rect::new(head.right() - 86.0, head.y - 2.0, 86.0, 23.0),
            "Devices",
            None,
            ButtonStyle::filled(palette::TEAL.with_a(0.18)).fg(palette::TEAL),
        ) {
            self.devices.open = true;
            ui.fx.layout_changed = true;
        }

        let gap = 10.0;
        let row1_h = 56.0;
        let cw = (body.w - 2.0 * gap) / 3.0;
        let y1 = body.y;

        // 1. Keep Awake tile (left)
        let r_awake = Rect::new(body.x, y1, cw, row1_h);
        draw_toggle_tile(
            ui,
            r_awake,
            Icon::Bolt,
            "Keep Awake",
            if self.keep_awake { "Active" } else { "Off" },
            self.keep_awake,
            palette::ORANGE,
        );
        if ui.clicked(r_awake) {
            let next = !self.keep_awake;
            self.set_awake(next);
        }

        // 2. Mic Mute tile (center)
        let r_mic = Rect::new(body.x + cw + gap, y1, cw, row1_h);
        draw_toggle_tile(
            ui,
            r_mic,
            Icon::Mic,
            "Microphone",
            &if self.mic_muted { "Muted".into() } else { format!("Live · {:.0}%", self.mic_level * 100.0) },
            self.mic_muted,
            palette::RED,
        );
        if ui.clicked(r_mic) {
            let next = !self.mic_muted;
            self.set_mic_mute(next);
        }

        // 3. Output Audio Mute tile (right)
        let r_out = Rect::new(body.x + 2.0 * (cw + gap), y1, cw, row1_h);
        draw_toggle_tile(
            ui,
            r_out,
            if self.out_muted { Icon::Mute } else { Icon::Volume },
            if cw < 155.0 { "Output" } else { "Speaker Output" },
            &if self.out_muted { "Muted".into() } else { format!("Active · {:.0}%", self.vol_level * 100.0) },
            self.out_muted,
            palette::BLUE,
        );
        if ui.clicked(r_out) {
            let next = !self.out_muted;
            self.set_out_mute(next);
        }

        // Sliders row: Master Speaker Volume & Display Brightness / Mic Gain
        let y_sl1 = y1 + row1_h + 8.0;
        let r_vol_sl = Rect::new(body.x, y_sl1, body.w, 26.0);
        if let Some(new_vol) = draw_control_slider(
            ui,
            r_vol_sl,
            if self.out_muted { Icon::Mute } else { Icon::Volume },
            "Volume",
            if self.out_muted { 0.0 } else { self.vol_level },
            palette::BLUE,
        ) {
            self.set_out_volume(new_vol);
        }

        let y_sl2 = y_sl1 + 30.0;
        let r_br_sl = Rect::new(body.x, y_sl2, body.w, 26.0);
        if self.brightness_pending {
            ui.p.text(
                "Checking display brightness...",
                r_br_sl.inset_xy(12.0, 0.0),
                &TextStyle::new(12.0, palette::TEXT_DIM),
            );
        } else if let Some(b) = self.brightness {
            if let Some(new_b) =
                draw_control_slider(ui, r_br_sl, Icon::Brightness, "Brightness", b as f32 / 100.0, palette::YELLOW)
            {
                // The slider previews locally while dragging. Issue one WMI write on release.
                if ui.input.click.is_some() {
                    self.set_screen_brightness((new_b * 100.0).round() as u8);
                }
            }
        } else if let Some(new_mic) = draw_control_slider(
            ui,
            r_br_sl,
            Icon::Mic,
            "Mic Gain",
            if self.mic_muted { 0.0 } else { self.mic_level },
            palette::GREEN,
        ) {
            self.set_mic_volume(new_mic);
        }

        // Bottom actions row: Screen Snip, Light/Dark Mode, Task Manager, Lock PC
        let y2 = y_sl2 + 34.0;
        let btn_gap = 8.0;
        let btn_w = (body.w - 3.0 * btn_gap) / 4.0;
        let r_snip = Rect::new(body.x, y2, btn_w, 28.0);
        let r_theme = Rect::new(r_snip.right() + btn_gap, y2, btn_w, 28.0);
        let r_task = Rect::new(r_theme.right() + btn_gap, y2, btn_w, 28.0);
        let r_lock = Rect::new(r_task.right() + btn_gap, y2, btn_w, 28.0);

        if ui.pill_button(
            r_snip,
            if btn_w < 110.0 { "Snip" } else { "Screen Snip" },
            Some(Icon::Camera),
            ButtonStyle::filled(Color::white(0.09)).fg(palette::TEXT),
        ) {
            ui.fx.collapse = true;
            sys::shell_open("ms-screenclip:");
        }

        let theme_lbl = match (self.apps_light, btn_w < 110.0) {
            (true, true) => "Dark",
            (false, true) => "Light",
            (true, false) => "Dark Mode",
            _ => "Light Mode",
        };
        if ui.pill_button(
            r_theme,
            theme_lbl,
            Some(Icon::Brightness),
            ButtonStyle::filled(if self.apps_light {
                palette::ORANGE.with_a(0.18)
            } else {
                palette::BLUE.with_a(0.18)
            })
            .fg(if self.apps_light { palette::ORANGE } else { palette::BLUE }),
        ) {
            self.toggle_windows_theme();
        }

        if ui.pill_button(
            r_task,
            "Task Mgr",
            Some(Icon::Pulse),
            ButtonStyle::filled(Color::white(0.09)).fg(palette::TEXT),
        ) {
            ui.fx.collapse = true;
            sys::shell_open("taskmgr.exe");
        }

        if ui.pill_button(
            r_lock,
            "Lock PC",
            Some(Icon::Keyboard),
            ButtonStyle::filled(Color::white(0.09)).fg(palette::TEXT_DIM),
        ) {
            ui.fx.collapse = true;
            unsafe {
                let _ = LockWorkStation();
            }
        }
    }
}

fn draw_control_slider(ui: &mut Ui, row: Rect, icon: Icon, label: &str, frac: f32, color: Color) -> Option<f32> {
    let track = Rect::new(row.x + 118.0, row.cy() - 3.5, (row.w - 176.0).max(60.0), 7.0);
    let hit = Rect::new(track.x, row.y, track.w, row.h);
    let update = ui.slider_fraction(hit);
    let frac = update.unwrap_or(frac).clamp(0.0, 1.0);
    ui.p.fill_rounded(row, 9.0, palette::CARD);
    ui.p.icon(icon, Rect::new(row.x + 10.0, row.cy() - 8.0, 16.0, 16.0), color);
    ui.p.text(label, Rect::new(row.x + 32.0, row.y, 82.0, row.h), &TextStyle::new(12.0, palette::TEXT).medium());
    let pct_txt = format!("{:.0}%", frac * 100.0);
    ui.p.text(
        &pct_txt,
        Rect::new(row.right() - 48.0, row.y, 38.0, row.h),
        &TextStyle::new(11.5, palette::TEXT_DIM).mono().right(),
    );
    ui.progress(track, frac, color);
    update
}

fn draw_toggle_tile(ui: &mut Ui, r: Rect, icon: Icon, title: &str, sub: &str, active: bool, accent: Color) {
    let hover = ui.hovered(r);
    if hover {
        ui.hot = true;
    }
    let bg = if active {
        accent.with_a(if hover { 0.28 } else { 0.22 })
    } else if hover {
        palette::CARD_HOVER
    } else {
        palette::CARD
    };
    ui.p.fill_rounded(r, 14.0, bg);
    if active {
        ui.p.stroke_rounded(r.inset(0.5), 14.0, 1.0, accent.with_a(0.55));
    }
    let ic_r = Rect::new(r.x + 8.0, r.cy() - 10.0, 20.0, 20.0);
    ui.p.icon(icon, ic_r, if active { accent } else { palette::TEXT_DIM });
    let tx = ic_r.right() + 6.0;
    let tw = (r.right() - tx - 8.0).max(10.0);
    ui.p.text(title, Rect::new(tx, r.y + 12.0, tw, 18.0), &TextStyle::new(12.5, palette::TEXT).semibold());
    ui.p.text(
        sub,
        Rect::new(tx, r.y + 30.0, tw, 16.0),
        &TextStyle::new(11.5, if active { accent } else { palette::TEXT_FAINT }),
    );
}
