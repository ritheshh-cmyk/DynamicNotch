use super::*;
use std::os::windows::process::CommandExt;
use std::process::Command;
use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetLogicalDrives};

#[derive(Default)]
pub(super) struct Devices {
    pub open: bool,
    pub action: Option<usize>,
    pub status: String,
    disk: String,
    drives: u32,
    pending: Option<&'static str>,
    power: Option<(Instant, &'static str)>,
    minutes: u64,
    warned: bool,
}
fn online() -> &'static str {
    match NetworkInformation::GetInternetConnectionProfile().and_then(|p| p.GetNetworkConnectivityLevel()) {
        Ok(NetworkConnectivityLevel::InternetAccess) => "Online",
        Ok(NetworkConnectivityLevel::LocalAccess) => "Local network",
        Ok(NetworkConnectivityLevel::ConstrainedInternetAccess) => "Limited",
        _ => "Offline or unknown",
    }
}
fn thermal() -> String {
    unsafe {
        if CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED).is_err() {
            return "Sensor service unavailable".into();
        }
        if let Some(v) = hardware::sensors() {
            CoUninitialize();
            return v;
        }
        let value = (|| {
            let svc = connect_wmi()?;
            let q = svc
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from("SELECT CurrentTemperature FROM MSAcpi_ThermalZoneTemperature"),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None,
                )
                .ok()?;
            let mut objects = [None];
            let mut count = 0;
            q.Next(1800, &mut objects, &mut count).ok().ok()?;
            let mut v = VARIANT::default();
            objects[0].as_ref()?.Get(w!("CurrentTemperature"), 0, &mut v, None, None).ok()?;
            let i = &v.Anonymous.Anonymous;
            let temp = match i.vt {
                VT_I4 => Some(i.Anonymous.lVal as f32),
                VT_UI4 => Some(i.Anonymous.ulVal as f32),
                _ => None,
            };
            let _ = VariantClear(&mut v);
            temp.map(|n| n * 0.1 - 273.15).filter(|n| (-50.0..180.0).contains(n))
        })();
        windows::Win32::System::Com::CoUninitialize();
        value.map_or_else(
            || "No ACPI temperature sensor exposed by Windows.".into(),
            |v| format!("ACPI thermal zone  ·  {v:.1} °C"),
        )
    }
}
fn system_tool(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
        .join("System32")
        .join(name)
}
fn battery_report() -> String {
    let path = crate::util::app_dir().join("battery-report.html");
    if Command::new(system_tool("powercfg.exe"))
        .args(["/batteryreport", "/output"])
        .arg(&path)
        .creation_flags(0x08000000)
        .status()
        .is_ok_and(|s| s.success())
    {
        sys::shell_open(&path.to_string_lossy());
        "Battery capacity and charge history opened".into()
    } else {
        "Battery report unavailable on this PC.".into()
    }
}
impl Devices {
    pub fn init(&mut self) {
        self.drives = unsafe { GetLogicalDrives() };
        self.minutes = 30;
    }
    pub fn drives_changed(&mut self, cx: &mut Cx) {
        let next = unsafe { GetLogicalDrives() };
        if next == 0 {
            return;
        }
        let changed = next ^ self.drives;
        self.drives = next;
        for index in 0..26 {
            let bit = 1 << index;
            if changed & bit != 0 {
                let letter = (b'A' + index) as char;
                cx.fx.peek(
                    Peek::new(
                        Icon::Folder,
                        palette::TEAL,
                        if next & bit == 0 { "Drive removed" } else { "Drive connected" },
                        format!("{letter}:"),
                    )
                    .page(ID),
                );
            }
        }
    }
    pub fn refresh(&mut self, cx: &mut Cx) {
        let mut free = 0;
        let mut total = 0;
        let path = wide(&crate::util::app_dir().to_string_lossy());
        let net = online();
        self.status = hardware::capacity();
        self.disk =
            if unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), Some(&mut total), None) }.is_ok() {
                let low = free < 5 * 1024 * 1024 * 1024;
                if low && !self.warned {
                    cx.fx.peek(
                        Peek::new(
                            Icon::Folder,
                            palette::ORANGE,
                            "Low storage",
                            "Under 5 GiB available on the profile drive",
                        )
                        .page(ID),
                    );
                }
                self.warned = low;
                format!(
                    "{net}    ·    {} / {} GiB free{}",
                    free >> 30,
                    total >> 30,
                    if low { "    ·    Low storage" } else { "" }
                )
            } else {
                net.into()
            };
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.power.map(|p| p.0)
    }
    pub fn tick(&mut self, cx: &mut Cx) {
        if let Some((at, action)) = self.power {
            if cx.now < at {
                return;
            }
            self.power = None;
            let ok = if action == "Sleep" {
                unsafe { windows::Win32::System::Power::SetSuspendState(false, false, false) }
            } else {
                // Do not force applications to close.
                Command::new(system_tool("shutdown.exe"))
                    .args(["/s", "/t", "0"])
                    .creation_flags(0x08000000)
                    .spawn()
                    .is_ok()
            };
            self.status = if ok { "Power action requested" } else { "Power action unavailable" }.into();
        }
    }
    pub fn draw(&mut self, ui: &mut Ui, r: Rect) {
        let style = ButtonStyle::filled(Color::white(0.09)).fg(palette::TEXT);
        let line = |y, h| Rect::new(r.x, r.y + y, r.w, h);
        if ui.pill_button(Rect::new(r.x, r.y, 76.0, 25.0), "‹ Controls", None, style) {
            self.open = false;
            self.action = None;
            self.pending = None;
            ui.fx.layout_changed = true;
            return;
        }
        ui.p.text(
            &self.disk,
            Rect::new(r.x + 86.0, r.y, r.w - 86.0, 25.0),
            &TextStyle::new(11.5, if self.warned { palette::ORANGE } else { palette::TEXT }),
        );
        ui.p.text(
            &crate::modules::bluetooth::summary(),
            line(31.0, 38.0),
            &TextStyle::new(12.0, palette::TEXT_DIM).wrap(),
        );
        let w = (r.w + 6.0) / 3.0;
        if let Some(id) = self.action {
            let (names, info, url) = match id {
                0 => (
                    ["Wi-Fi on", "Wi-Fi off", "Settings"],
                    "Turning off Wi-Fi disconnects wireless internet.",
                    "ms-settings:network-wifi",
                ),
                1 => (
                    ["Bluetooth on", "Bluetooth off", "Settings"],
                    "Turning off Bluetooth disconnects wireless accessories.",
                    "ms-settings:bluetooth",
                ),
                _ => (
                    ["Start / stop", "Game Bar", "Captures"],
                    "Toggle Game Bar recording for the active application. Windows shows the recording indicator.",
                    "ms-settings:gaming-gamedvr",
                ),
            };
            ui.p.text(info, line(78., 55.), &TextStyle::new(13., palette::TEXT).wrap());
            for (i, name) in names.iter().enumerate() {
                if ui.pill_button(Rect::new(r.x + w * i as f32, r.y + 140., w - 6., 32.), name, None, style) {
                    if i == 2 {
                        sys::shell_open(url);
                    } else if id == 3 {
                        if i == 1 {
                            sys::shell_open("ms-gamebar:");
                        } else if std::env::var_os("DN_ISOLATED").is_none() {
                            ui.fx.collapse = true;
                            if !hardware::record() {
                                self.status = "Recording shortcut unavailable".into();
                            }
                        }
                    } else if std::env::var_os("DN_ISOLATED").is_none() {
                        self.status = if hardware::set_radio(id == 0, i == 0, ui.bus.clone()) {
                            "Waiting for Windows..."
                        } else {
                            "Use Windows Settings to change radio access."
                        }
                        .into();
                    }
                    self.action = None;
                    ui.fx.redraw = true;
                }
            }
            if ui.pill_button(line(194., 32.), "Back to devices", None, style) {
                self.action = None;
                ui.fx.redraw = true;
            }
            return;
        }
        for (i, (name, url)) in [
            ("Wi-Fi", "ms-settings:network-wifi"),
            ("Bluetooth", "ms-settings:bluetooth"),
            ("Storage", "ms-settings:storagesense"),
            ("Record", "ms-gamebar:"),
            ("Battery report", ""),
            ("Temperature", ""),
        ]
        .into_iter()
        .enumerate()
        {
            if ui.pill_button(
                Rect::new(r.x + w * (i % 3) as f32, r.y + 76.0 + 36.0 * (i / 3) as f32, w - 6.0, 30.0),
                name,
                None,
                style,
            ) {
                if matches!(i, 0 | 1 | 3) {
                    self.action = Some(i);
                    self.pending = None;
                    ui.fx.redraw = true;
                } else if !url.is_empty() {
                    sys::shell_open(url);
                } else {
                    let bus = ui.bus.clone();
                    let queued = crate::modules::background(move || {
                        bus.to_module(ID, if i == 4 { battery_report() } else { thermal() })
                    });
                    self.status = if queued { "Reading system data…" } else { "Busy. Try again." }.into();
                    ui.fx.redraw = true;
                }
            }
        }
        ui.p.text(&self.status, line(147.0, 31.0), &TextStyle::new(11.5, palette::TEXT_DIM));
        if let Some((t, name)) = self.power {
            let remaining = t.saturating_duration_since(ui.now).as_secs().div_ceil(60);
            if ui.pill_button(line(184.0, 34.0), &format!("Cancel {name} · {remaining} min left"), None, style) {
                self.power = None;
                ui.fx.redraw = true;
            }
        } else {
            for (i, name) in ["Sleep", "Shut down"].into_iter().enumerate() {
                let title = if self.pending == Some(name) { format!("Confirm {name}") } else { name.into() };
                if ui.pill_button(Rect::new(r.x + w * (i + 1) as f32, r.y + 184.0, w - 6.0, 34.0), &title, None, style)
                {
                    if self.pending == Some(name) {
                        self.power = Some((ui.now + Duration::from_secs(60 * self.minutes), name));
                        self.pending = None;
                    } else {
                        self.pending = Some(name);
                    }
                    ui.fx.redraw = true;
                }
            }
            if ui.pill_button(Rect::new(r.x, r.y + 184.0, w - 6.0, 34.0), &format!("{} min", self.minutes), None, style)
            {
                self.minutes = match self.minutes {
                    15 => 30,
                    30 => 60,
                    _ => 15,
                };
                self.pending = None;
                ui.fx.redraw = true;
            }
        }
        ui.p.text(
            "Scheduled actions require the app to stay open. Save your work before confirming.",
            line(222.0, 42.0),
            &TextStyle::new(11.5, palette::TEXT_DIM).wrap(),
        );
        let on = ui.cfg.general.quiet_hours;
        if ui.pill_button(
            line(269.0, 29.0),
            &format!(
                "Quiet hours  ·  {:02}:00 – {:02}:00  ·  {}",
                ui.cfg.general.quiet_start,
                ui.cfg.general.quiet_end,
                if on { "On" } else { "Off" }
            ),
            None,
            style,
        ) {
            ui.fx.save_config.push(("general".into(), "quiet_hours".into(), (!on).to_string()));
        }
    }
}
