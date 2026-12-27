use super::*;
use windows::Devices::Radios::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

pub fn capacity() -> String {
    let report = || -> Option<String> {
        let r = windows::Devices::Power::Battery::AggregateBattery().ok()?.GetReport().ok()?;
        let design = r.DesignCapacityInMilliwattHours().ok()?.Value().ok()?;
        let full = r.FullChargeCapacityInMilliwattHours().ok()?.Value().ok()?;
        if full <= 0 || design <= 0 {
            return None;
        }
        Some(format!(
            "Battery health {:.0}%   ·   {:.1} of {:.1} Wh",
            100. * full as f64 / design as f64,
            full as f64 / 1000.,
            design as f64 / 1000.
        ))
    };
    report().unwrap_or_else(|| "No battery capacity data available".into())
}

pub fn record() -> bool {
    let key = |code, up| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                ..Default::default()
            },
        },
    };
    let keys = [
        key(VK_LWIN, false),
        key(VK_MENU, false),
        key(VK_R, false),
        key(VK_R, true),
        key(VK_MENU, true),
        key(VK_LWIN, true),
    ];
    unsafe { SendInput(&keys, std::mem::size_of::<INPUT>() as i32) == 6 }
}

pub fn set_radio(wifi: bool, on: bool, bus: crate::bus::Bus) -> bool {
    // Access prompts must originate on the foreground UI thread.
    let Ok(access) = Radio::RequestAccessAsync() else { return false };
    crate::modules::background(move || {
        let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
        let apply = || -> Option<String> {
            if access.join().ok()? != RadioAccessStatus::Allowed {
                return None;
            }
            let kind = if wifi { RadioKind::WiFi } else { RadioKind::Bluetooth };
            let radios = Radio::GetRadiosAsync().ok()?.join().ok()?;
            let target = if on { RadioState::On } else { RadioState::Off };
            for radio in radios {
                if radio.Kind().ok()? != kind {
                    continue;
                }
                if radio.State().ok()? != target
                    && radio.SetStateAsync(target).ok()?.join().ok()? != RadioAccessStatus::Allowed
                {
                    return None;
                }
                return Some(format!(
                    "{} switched {}",
                    if wifi { "Wi-Fi" } else { "Bluetooth" },
                    if on { "on" } else { "off" }
                ));
            }
            None
        };
        let response =
            apply().unwrap_or_else(|| "Radio unavailable or permission denied. Use Windows Settings.".into());
        if initialized {
            unsafe { CoUninitialize() }
        }
        bus.to_module(ID, response);
    })
}

// Optional local sensor providers. No bundled kernel driver or polling service.
pub unsafe fn sensors() -> Option<String> {
    use windows::Win32::System::Variant::{VT_R4, VT_R8};
    for ns in [r"ROOT\LibreHardwareMonitor", r"ROOT\OpenHardwareMonitor"] {
        let Some(svc) = connect_namespace(ns) else { continue };
        let Ok(rows) = svc.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT Identifier, Value FROM Sensor WHERE SensorType='Temperature'"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        ) else {
            continue;
        };
        let mut readings: [Option<f32>; 2] = [None, None];
        for _ in 0..96 {
            let mut objects = [None];
            let mut count = 0;
            if rows.Next(400, &mut objects, &mut count).is_err() || count == 0 {
                break;
            }
            let Some(obj) = objects[0].take() else { break };
            let mut key = VARIANT::default();
            let mut val = VARIANT::default();
            if obj.Get(w!("Identifier"), 0, &mut key, None, None).is_ok()
                && obj.Get(w!("Value"), 0, &mut val, None, None).is_ok()
            {
                let k = &key.Anonymous.Anonymous;
                let v = &val.Anonymous.Anonymous;
                let temp = match v.vt {
                    VT_R4 => v.Anonymous.fltVal,
                    VT_R8 => v.Anonymous.dblVal as f32,
                    _ => f32::NAN,
                };
                if k.vt == VT_BSTR && (-30.0..=140.).contains(&temp) {
                    let id = k.Anonymous.bstrVal.to_string().to_ascii_lowercase();
                    for (i, label) in ["cpu", "gpu"].iter().enumerate() {
                        if id.contains(label) {
                            readings[i] = Some(readings[i].unwrap_or(temp).max(temp));
                        }
                    }
                }
            }
            let _ = VariantClear(&mut key);
            let _ = VariantClear(&mut val);
        }
        if readings.iter().any(Option::is_some) {
            let show = |v: Option<f32>| v.map_or_else(|| "unavailable".into(), |n| format!("{n:.0} °C"));
            return Some(format!("Hottest sensors   ·   CPU {}   ·   GPU {}", show(readings[0]), show(readings[1])));
        }
    }
    None
}
