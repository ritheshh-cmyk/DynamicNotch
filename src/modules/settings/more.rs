//! Settings pages that perform work only on request.
use super::update::{version, Download, Package, Release};
use super::*;
use crate::{config, hotkeys, modules::Peek, sys, util::app_dir};
use std::{
    fs,
    time::{Duration, Instant},
};
use windows::Win32::System::{
    ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
    Threading::{GetCurrentProcess, GetProcessTimes},
};
const RELEASES: &str = "https://github.com/ritheshh-cmyk/DynamicNotch/releases/latest";
const PAGES: [&str; 8] =
    ["Performance", "Appearance", "Navigation", "Shortcuts", "Backup & reset", "Diagnostics", "Updates", "Welcome"];
#[derive(Default)]
pub(super) struct Extra {
    pub visible: bool,
    pub edit: Option<&'static str>,
    page: &'static str,
    text: String,
    status: String,
    confirming: &'static str,
    offset: usize,
    usage: String,
    last: Option<(Instant, u64)>,
    update: String,
    checking: bool,
    release: Option<Release>,
    package: Option<Package>,
    downloading: bool,
    next_check: Option<Instant>,
}
fn row(r: Rect, y: f32, h: f32) -> Rect {
    Rect::new(r.x, r.y + y, r.w, h)
}
fn cell(r: Rect, i: usize, n: usize) -> Rect {
    let step = (r.w + 6.0) / n as f32;
    Rect::new(r.x + i as f32 * step, r.y, step - 6.0, r.h)
}
fn label(ui: &mut Ui, r: Rect, text: &str) {
    ui.p.text(text, r, &TextStyle::new(12.0, palette::TEXT_DIM).wrap());
}
fn button(ui: &mut Ui, r: Rect, text: &str, on: bool) -> bool {
    ui.pill_button(r, text, None, choice_style(on, ui.accent))
}
fn toggle(ui: &mut Ui, r: Rect, title: &str, key: &str, on: bool) {
    if draw_toggle_row(ui, r, title, on) {
        ui.fx.save_config.push(("general".into(), key.into(), (!on).to_string()));
    }
}
fn options(ui: &mut Ui, r: Rect, key: &str, values: &[&str], active: &str) {
    for (i, name) in values.iter().enumerate() {
        if button(ui, cell(r, i, values.len()), name, *name == active) {
            ui.fx.save_config.push(("general".into(), key.into(), format!("{name:?}")));
            if key == "layout" {
                ui.fx.save_config.push(("general".into(), "favorites".into(), "[]".into()));
            }
        }
    }
}
fn valid_backup(raw: &str) -> bool {
    toml::from_str::<config::Config>(raw).is_ok()
        && toml::from_str::<toml::Value>(raw).is_ok_and(|v| {
            ["general", "appearance", "modules"].iter().all(|key| v.get(key).is_some_and(|v| v.is_table()))
        })
}
fn transfer(action: &str, folder: &std::path::Path) -> Result<&'static str, String> {
    let path = folder.join("config.toml");
    let copy = folder.join("settings-export.toml");
    let old = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    if action == "Export" {
        let cfg: config::Config = toml::from_str(&old).map_err(|_| "Invalid current configuration")?;
        let serialized = toml::to_string(&cfg).map_err(|e| e.to_string())?;
        fs::write(copy, serialized).map_err(|e| e.to_string())?;
        return Ok("Saved settings-export.toml in the settings folder.");
    }
    let raw = if action == "Import" {
        fs::read_to_string(copy).map_err(|_| "Place settings-export.toml in the settings folder first.")?
    } else {
        config::DEFAULT_TEMPLATE.to_owned()
    };
    if !valid_backup(&raw) {
        return Err("Invalid settings file. Nothing changed.".into());
    }
    fs::write(folder.join("settings-previous.toml"), old).map_err(|e| e.to_string())?;
    let tmp = folder.join("settings-new.tmp");
    fs::write(&tmp, raw).and_then(|_| fs::rename(&tmp, path)).map_err(|e| e.to_string())?;
    Ok("Saved. Prior settings are in settings-previous.toml.")
}
impl Extra {
    pub fn open(&mut self, page: &'static str) {
        self.offset = 0;
        self.page = page;
        self.confirming = "";
        self.status.clear();
        self.edit = None;
        self.last = None;
        self.usage.clear();
    }
    pub fn tick(&self, more: bool) -> Option<Instant> {
        let sample = if more && self.visible && matches!(self.page, "Performance" | "Module activity") {
            Some(self.last.map_or_else(Instant::now, |(t, _)| t + Duration::from_secs(2)))
        } else {
            None
        };
        sample.into_iter().chain(self.next_check).min()
    }
    pub fn check(&mut self, cx: &mut Cx, manual: bool) {
        let auto = cx.cfg.general.check_updates && !cx.cfg.general.ultra_light;
        if !auto {
            self.next_check = None;
        }
        if self.downloading || self.checking || (!manual && (!auto || self.next_check.is_some_and(|t| t > cx.now))) {
            return;
        }
        if auto {
            let day = Duration::from_secs(86400);
            let age = fs::metadata(app_dir().join("last-update-check"))
                .ok()
                .and_then(|m| m.modified().ok()?.elapsed().ok())
                .unwrap_or(day);
            if !manual && age < day {
                self.next_check = Some(cx.now + (day - age));
                return;
            }
            self.next_check = Some(cx.now + day);
        }
        let bus = cx.bus.clone();
        self.checking = crate::modules::background(move || {
            let result = Release::latest();
            if result.is_some() {
                let _ = fs::write(app_dir().join("last-update-check"), b"");
            }
            bus.to_module(ID, result);
        });
        self.update = if self.checking { "Checking GitHub…" } else { "Busy. Try again." }.into();
        cx.fx.redraw = true;
    }
    fn auto(g: &config::General) -> bool {
        g.install_updates && g.check_updates && !g.ultra_light
    }
    pub fn exit(&self, g: &config::General) {
        if Self::auto(g) {
            if let Some(package) = &self.package {
                package.install_on_exit();
            }
        }
    }
    fn download(&mut self, bus: &crate::bus::Bus) {
        if self.downloading || self.checking || self.package.is_some() {
            return;
        }
        let Some(release) = self.release.clone().filter(Release::downloadable) else {
            return;
        };
        let bus = bus.clone();
        self.downloading = crate::modules::background(move || bus.to_module(ID, release.download()));
        self.update = if self.downloading { "Downloading and verifying installer…" } else { "Busy. Try again." }.into();
    }
    pub fn message(&mut self, msg: Box<dyn std::any::Any + Send>, cx: &mut Cx) {
        let msg = match msg.downcast::<Download>() {
            Ok(result) => {
                self.downloading = false;
                match *result {
                    Ok(pkg) => {
                        self.package = Some(pkg);
                        self.update.clear();
                    }
                    Err(err) => self.update = err.into(),
                }
                cx.fx.redraw = true;
                return;
            }
            Err(msg) => msg,
        };
        let Ok(result) = msg.downcast::<Option<Release>>() else { return };
        self.checking = false;
        match *result {
            Some(release) if version(&release.tag) > version(env!("CARGO_PKG_VERSION")) => {
                if self.release.as_ref().is_none_or(|prev| prev.tag != release.tag) {
                    self.package = None;
                }
                cx.fx.peek(
                    Peek::new(
                        Icon::Download,
                        palette::TEAL,
                        format!("DynamicNotch {} available", release.tag),
                        "Settings → More → Updates",
                    )
                    .page(ID),
                );
                self.update = format!("Update available · {}", release.tag);
                self.release = Some(release);
                if Self::auto(&cx.cfg.general) {
                    self.download(cx.bus);
                }
            }
            Some(_) => {
                self.package = None;
                self.release = None;
                self.update = "You are up to date.".into();
            }
            None => self.update = "Unable to check GitHub. Try again later.".into(),
        }
        cx.fx.redraw = true;
    }
    pub fn sample(&mut self, cx: &mut Cx) {
        if self.next_check.is_some_and(|t| t <= cx.now) {
            self.check(cx, false);
        }
        if !self.visible || !matches!(self.page, "Performance" | "Module activity") {
            return;
        }
        unsafe {
            let proc = GetCurrentProcess();
            let mut mem = PROCESS_MEMORY_COUNTERS_EX {
                cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
                ..Default::default()
            };
            let mut times = [windows::Win32::Foundation::FILETIME::default(); 4];
            let [a, b, k, u] = &mut times;
            let mut cpu = "…".to_owned();
            if GetProcessTimes(proc, a, b, k, u).is_ok() {
                let ticks =
                    [k, u].iter().map(|v| ((v.dwHighDateTime as u64) << 32) + v.dwLowDateTime as u64).sum::<u64>();
                if let Some((t, prev)) = self.last {
                    let elapsed = cx.now.saturating_duration_since(t).as_secs_f64().max(0.001);
                    cpu = format!("{:.1}%", ticks.saturating_sub(prev) as f64 / 100000.0 / elapsed);
                }
                self.last = Some((cx.now, ticks));
            } else {
                self.last = Some((cx.now, 0));
            }
            if GetProcessMemoryInfo(proc, (&mut mem as *mut PROCESS_MEMORY_COUNTERS_EX).cast(), mem.cb).is_ok() {
                self.usage = format!(
                    "CPU {cpu} of one core   ·   RAM {} MiB   ·   Private {} MiB",
                    mem.WorkingSetSize >> 20,
                    mem.PrivateUsage >> 20
                );
            } else {
                self.usage = "Process counters unavailable".into();
            }
        }
    }
    pub fn key(&mut self, k: Key, cx: &mut Cx) {
        let Some(id) = self.edit else { return };
        match k {
            Key::Char(c) if c.is_ascii_graphic() && self.text.len() < 36 => self.text.push(c),
            Key::Backspace => {
                self.text.pop();
            }
            Key::Delete | Key::SelectAll => self.text.clear(),
            Key::Enter { .. } => {
                let parsed = hotkeys::parse(&self.text);
                if !self.text.is_empty() && (parsed.is_none() || !self.text.contains('+')) {
                    self.status = "Use a combination such as Ctrl+Alt+J".into();
                    return;
                }
                if parsed.is_some()
                    && bindings(&cx.cfg.hotkeys).iter().any(|(other, _, v)| *other != id && hotkeys::parse(v) == parsed)
                {
                    self.status = "Already assigned. Choose another shortcut.".into();
                    return;
                }
                cx.fx.save_config.push(("hotkeys".into(), id.into(), serde_json::to_string(&self.text).unwrap()));
                self.edit = None;
                cx.fx.keyboard_focus = Some(false);
                self.status = "Shortcut saved".into();
            }
            _ => {}
        }
    }
    fn smart_desktop(&mut self, ui: &mut Ui, r: Rect) {
        let g = &ui.cfg.general;
        let d = ui.desktop;
        let until = d.snoozed_until.filter(|&end| end > ui.now);
        let snoozed = until.is_some();
        let local = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let state = if d.hidden(g) {
            "Previews hidden".to_string()
        } else if let Some(end) = until {
            let secs = u64::from(local.wHour) * 3600
                + u64::from(local.wMinute) * 60
                + u64::from(local.wSecond)
                + end.duration_since(ui.now).as_secs()
                + 1;
            format!("Snoozed until {:02}:{:02}", (secs / 3600) % 24, (secs / 60) % 60)
        } else if d.capture_active && g.quiet_capture {
            "Mic or camera in use".into()
        } else if d.quiet(g, local.wHour, ui.now) {
            "Quiet hours active".into()
        } else {
            "Only affects the notch".into()
        };
        ui.p.text(
            &state,
            Rect::new(r.x + 201., r.y, r.w - 201., 26.),
            &TextStyle::new(11.5, palette::TEXT_DIM).right(),
        );
        ui.caption("SNOOZE ROUTINE ALERTS", row(r, 34., 18.));
        for (i, (title, minutes)) in
            [("15 min", 15), ("30 min", 30), ("1 hour", 60), ("Resume", 0)].into_iter().enumerate()
        {
            if button(ui, cell(row(r, 56., 29.), i, 4), title, minutes == 0 && snoozed) {
                ui.fx.snooze_minutes = Some(minutes);
            }
        }
        toggle(ui, row(r, 95., 31.), "Daily quiet hours", "quiet_hours", g.quiet_hours);
        for (i, (title, key, hour, other)) in
            [("From", "quiet_start", g.quiet_start, g.quiet_end), ("Until", "quiet_end", g.quiet_end, g.quiet_start)]
                .into_iter()
                .enumerate()
        {
            let group = cell(row(r, 132., 29.), i, 2);
            ui.p.text(&format!("{title}  {hour:02}:00"), group, &TextStyle::new(12., palette::TEXT).medium().center());
            for (x, label, delta) in [(group.x, "−", 23), (group.right() - 33., "+", 1)] {
                if button(ui, Rect::new(x, group.y, 33., 29.), label, false) {
                    let mut next = (hour + delta) % 24;
                    if next == other {
                        next = (next + delta) % 24;
                    }
                    ui.fx.save_config.push(("general".into(), key.into(), next.to_string()));
                }
            }
        }
        let available = !g.ultra_light && ui.cfg.modules.privacy;
        if available {
            toggle(ui, row(r, 171., 32.), "Quiet while mic or camera is in use", "quiet_capture", g.quiet_capture);
        } else {
            label(ui, row(r, 168., 39.), "Mic and camera rules need the Privacy module with Ultra-light off.");
        }
        if button(ui, row(r, 212., 32.), &format!("Private apps  ·  {}", g.private_apps.len()), d.app_private) {
            self.open("Private apps");
            ui.fx.redraw = true;
        }
        label(ui,row(r,251.,53.),"Snooze and quiet hours allow urgent alerts. Resume ends only the snooze. Private apps hide previews and floating windows while in front.");
    }

    fn private_apps(&mut self, ui: &mut Ui, r: Rect) {
        let d = ui.desktop;
        let apps = &ui.cfg.general.private_apps;
        let pages = apps.len().div_ceil(4).max(1);
        self.offset = self.offset.min(pages - 1);
        label(ui,row(r,32.,40.),"Switch to an app, then return here to add it. Rules match the program name. Pages you open or pin can still show content.");
        let current = d.app.as_deref().unwrap_or("No app detected");
        let name = Rect::new(r.x, r.y + 78., r.w - 121., 31.);
        ui.p.text(current, name, &TextStyle::new(13., palette::TEXT).semibold());
        let tag = if d.app_private {
            "Added"
        } else if apps.len() >= 32 {
            "List full"
        } else {
            "Add app"
        };
        let mut update = None;
        if d.app.is_some()
            && button(ui, Rect::new(r.right() - 113., name.y, 113., 31.), tag, d.app_private)
            && !d.app_private
            && apps.len() < 32
        {
            let mut next = apps.clone();
            next.insert(0, current.to_owned());
            update = Some(next);
            self.offset = 0;
        }
        if apps.is_empty() {
            label(
                ui,
                row(r, 131., 44.),
                "No automatic privacy rules. Manual Presentation mode is always available in Appearance.",
            );
        }
        for (i, app) in apps.iter().enumerate().skip(self.offset * 4).take(4) {
            let y = r.y + 119. + 36. * (i % 4) as f32;
            let color = if current.eq_ignore_ascii_case(app) { ui.accent } else { palette::TEXT_DIM };
            ui.p.text(app, Rect::new(r.x, y, r.w - 121., 30.), &TextStyle::new(12.5, color).medium());
            if button(ui, Rect::new(r.right() - 113., y, 113., 30.), "Remove", false) {
                let mut next = apps.clone();
                next.remove(i);
                update = Some(next);
            }
        }
        if pages > 1 {
            let nav = row(r, 269., 31.);
            if self.offset > 0 && button(ui, cell(nav, 0, 3), "Previous", false) {
                self.offset -= 1;
            }
            if self.offset + 1 < pages && button(ui, cell(nav, 2, 3), "Next", false) {
                self.offset += 1;
            }
            ui.p.text(
                &format!("{} / {pages}", self.offset + 1),
                cell(nav, 1, 3),
                &TextStyle::new(12., palette::TEXT_DIM).center(),
            );
        }
        if let Some(rows) = update {
            ui.fx.save_config.push(("general".into(), "private_apps".into(), serde_json::to_string(&rows).unwrap()));
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, r: Rect) {
        let g = &ui.cfg.general;
        if self.page.is_empty() {
            ui.caption("MORE SETTINGS", Rect::new(r.x, r.y, r.w - 160., 25.));
            if button(ui, Rect::new(r.right() - 150., r.y, 150., 26.), "Smart Desktop", false) {
                self.open("Smart Desktop");
                ui.fx.redraw = true;
            }
            for (i, title) in PAGES.into_iter().enumerate() {
                if button(ui, cell(row(r, 32.0 + 47.0 * (i / 2) as f32, 40.0), i % 2, 2), title, false) {
                    self.open(title);
                    ui.fx.redraw = true;
                }
            }
            toggle(ui, row(r, 230.0, 34.0), "Start with Windows", "start_with_windows", g.start_with_windows);
            for (i, page) in crate::widgets::PAGES.into_iter().enumerate() {
                if button(
                    ui,
                    cell(row(r, 271.0, 32.0), i, 3),
                    ["Music window", "Timer window", "Notes window"][i],
                    false,
                ) {
                    ui.fx.commands.push(("widget".into(), vec![page.into()]));
                }
            }
            return;
        }
        if button(ui, Rect::new(r.x, r.y, 64.0, 26.0), "‹ Back", false) {
            self.open(match self.page {
                "Module activity" => "Performance",
                "Private apps" => "Smart Desktop",
                _ => "",
            });
            ui.fx.keyboard_focus = Some(false);
            ui.fx.redraw = true;
            return;
        }
        ui.p.text(
            self.page,
            Rect::new(r.x + 76.0, r.y, r.w - 76.0, 26.0),
            &TextStyle::new(14.0, palette::TEXT).semibold(),
        );
        match self.page {
            "Smart Desktop" => self.smart_desktop(ui, r),
            "Private apps" => self.private_apps(ui, r),
            "Welcome" => {
                ui.p.text("Make the notch yours", row(r, 34.0, 38.0), &TextStyle::new(21.0, palette::TEXT).semibold());
                label(ui,row(r,76.0,46.0),"Hover to open. Use the pin to keep a page visible. Choose a layout now and change it later under More.");
                options(ui, row(r, 126.0, 30.0), "layout", &["Default", "Work", "Music", "Minimal"], &g.layout);
                toggle(ui, row(r, 168.0, 32.0), "Start with Windows", "start_with_windows", g.start_with_windows);
                toggle(ui, row(r, 207.0, 32.0), "Lightweight mode", "lightweight", g.lightweight);
                if button(ui, row(r, 258.0, 36.0), "Open Home", true) {
                    self.open("");
                    ui.fx.open_page = Some("home");
                }
            }
            "Performance" => {
                toggle(ui, row(r, 40.0, 34.0), "Ultra-light mode", "ultra_light", g.ultra_light);
                label(ui,row(r,78.0,54.0),"Keeps music, timers, notes, tools, battery and Settings. Other modules pause until you switch back.");
                toggle(ui, row(r, 138.0, 34.0), "Save power on low battery", "battery_saver", g.battery_saver);
                ui.caption("DYNAMICNOTCH  ·  LIVE USAGE", row(r, 190.0, 22.0));
                label(ui, row(r, 218.0, 42.0), &self.usage);
                if button(ui, row(r, 264., 34.), "View module activity", false) {
                    self.open("Module activity");
                    ui.fx.redraw = true;
                }
            }
            "Module activity" => {
                label(
                    ui,
                    row(r, 29., 37.),
                    "UI calls and total time since launch, excluding background threads. Updates every 2 seconds.",
                );
                for (i, cost) in ui.costs.iter().skip(self.offset).take(7).enumerate() {
                    let rr = row(r, 68. + 27. * i as f32, 25.);
                    let color = if cost.active.get() { palette::TEXT } else { palette::TEXT_FAINT };
                    ui.p.text(cost.id, cell(rr, 0, 3), &TextStyle::new(13., color).medium());
                    let state = if cost.active.get() { format!("{} calls", cost.calls.get()) } else { "Paused".into() };
                    ui.p.text(&state, cell(rr, 1, 3), &TextStyle::new(12., color));
                    ui.p.text(
                        &format!("{:.2} ms", cost.elapsed.get().as_secs_f64() * 1000.),
                        cell(rr, 2, 3),
                        &TextStyle::new(12., color),
                    );
                }
                let rr = row(r, 268., 32.);
                if button(ui, cell(rr, 0, 3), "Previous", false) {
                    self.offset = self.offset.saturating_sub(7);
                    ui.fx.redraw = true;
                }
                label(ui, cell(rr, 1, 3), &format!("  {} / {}", self.offset / 7 + 1, ui.costs.len().div_ceil(7)));
                if button(ui, cell(rr, 2, 3), "Next", false) {
                    if self.offset + 7 < ui.costs.len() {
                        self.offset += 7;
                    } else {
                        self.offset = 0;
                    }
                    ui.fx.redraw = true;
                }
            }
            "Appearance" => {
                options(ui, row(r, 39.0, 30.0), "shape", &["Notch", "Pill", "Square", "Slim"], &g.shape);
                toggle(ui, cell(row(r, 77., 32.), 0, 2), "Border", "border", g.border);
                let colors = ["", "#8452DB", "#0C978A", "#CE6143"];
                let n = colors.iter().position(|v| *v == g.gradient).unwrap_or(0);
                if button(
                    ui,
                    cell(row(r, 77., 32.), 1, 2),
                    ["Gradient off", "Violet fade", "Teal fade", "Amber fade"][n],
                    n != 0,
                ) {
                    ui.fx.save_config.push((
                        "general".into(),
                        "gradient".into(),
                        format!("{:?}", colors[(n + 1) % colors.len()]),
                    ));
                }
                toggle(ui, cell(row(r, 115., 32.), 0, 2), "Day / night", "auto_theme", g.auto_theme);
                toggle(ui, cell(row(r, 115., 32.), 1, 2), "Wallpaper", "wallpaper", g.wallpaper);
                toggle(
                    ui,
                    row(r, 153.0, 32.0),
                    "Scroll for volume, Shift + scroll for activities",
                    "gestures",
                    g.gestures,
                );
                toggle(ui, row(r, 273.0, 31.0), "Presentation mode - hide previews", "presentation", g.presentation);
                let ap = &ui.cfg.appearance;
                if let Some(v) = super::draw_slider_row(
                    ui,
                    row(r, 192.0, 30.0),
                    if ap.material() != crate::config::Material::Liquid && (ui.cfg.general.lightweight || !ap.blur) {
                        "Opacity (needs blur)"
                    } else {
                        "Opacity"
                    },
                    ap.expanded_opacity,
                    0.2,
                    1.0,
                ) {
                    ui.fx.save_config.push(("appearance".into(), "expanded_opacity".into(), v));
                }
                for (i, color) in ["auto", "#72C5FF", "#E99AFF", "#7CDBBF", "#FFBA70"].into_iter().enumerate() {
                    let rr = cell(row(r, 234.0, 32.0), i, 5);
                    if ui.pill_button(
                        rr,
                        if i == 0 {
                            "Auto"
                        } else if ap.accent == color {
                            "✓"
                        } else {
                            ""
                        },
                        None,
                        ButtonStyle::filled(Color::parse(color).unwrap_or(palette::CARD)).fg(if i == 0 {
                            palette::TEXT
                        } else {
                            Color::black(1.0)
                        }),
                    ) {
                        ui.fx.save_config.push(("appearance".into(), "accent".into(), format!("{color:?}")));
                    }
                }
            }
            "Navigation" => {
                options(
                    ui,
                    row(r, 40.0, 29.0),
                    "layout",
                    &["Default", "Work", "Code", "Music", "Gaming", "Minimal"],
                    &g.layout,
                );
                label(ui,row(r,76.0,39.0),"Select up to six shortcuts in order. Choose a preset to reset. Narrow layouts show the first four.");
                let mut ids = g.favorites.clone();
                for (i, id) in [
                    "media",
                    "timer",
                    "notes",
                    "clipboard",
                    "ai",
                    "controls",
                    "agents",
                    "shelf",
                    "tools",
                    "apps",
                    "network",
                    "ports",
                    "downloads",
                    "voice",
                    "notifications",
                ]
                .iter()
                .enumerate()
                {
                    let pos = ids.iter().position(|k| k == id);
                    let label = pos.map_or_else(|| id.to_string(), |n| format!("{}  {id}", n + 1));
                    if button(ui, cell(row(r, 120.0 + (i / 3) as f32 * 34.0, 29.0), i % 3, 3), &label, pos.is_some()) {
                        if let Some(n) = pos {
                            ids.remove(n);
                        } else if ids.len() < 6 {
                            ids.push(id.to_string());
                        }
                        ui.fx.save_config.push((
                            "general".into(),
                            "favorites".into(),
                            serde_json::to_string(&ids).unwrap(),
                        ));
                    }
                }
            }
            "Shortcuts" => {
                label(
                    ui,
                    row(r, 30.0, 40.0),
                    "Choose an action and type Ctrl+Alt+J. Enter saves. An empty shortcut disables it.",
                );
                for (i, (id, name, value)) in bindings(&ui.cfg.hotkeys).into_iter().enumerate() {
                    let editing = self.edit == Some(id);
                    let val = if editing { &self.text } else { value };
                    let text = format!("{name}   {}", if val.is_empty() { "—" } else { val });
                    if button(ui, cell(row(r, 76.0 + (i / 2) as f32 * 38.0, 33.0), i % 2, 2), &text, editing) {
                        self.edit = Some(id);
                        self.text.clear();
                        self.status.clear();
                        ui.fx.keyboard_focus = Some(true);
                        ui.fx.redraw = true;
                    }
                }
                if button(ui, cell(row(r, 228.0, 33.0), 1, 2), "Cancel editing", false) {
                    self.edit = None;
                    ui.fx.keyboard_focus = Some(false);
                    ui.fx.redraw = true;
                }
            }
            "Backup & reset" => {
                label(ui,row(r,31.0,63.0),"Export writes settings-export.toml. To restore, put that file in the settings folder and choose Import. Only import files you trust.");
                for (i, name) in ["Export", "Import", "Reset defaults", "Open folder"].iter().enumerate() {
                    if button(
                        ui,
                        row(r, 98.0 + i as f32 * 42.0, 34.0),
                        if self.confirming == *name { "Click again to confirm" } else { name },
                        false,
                    ) {
                        if *name == "Open folder" {
                            sys::shell_open(&app_dir().to_string_lossy());
                        } else if self.confirming == *name {
                            let res = transfer(name, &app_dir());
                            ui.fx.reload = res.is_ok() && *name != "Export";
                            self.status = res.map(String::from).unwrap_or_else(|e| e);
                            self.confirming = "";
                        } else {
                            self.confirming = name;
                        }
                        ui.fx.redraw = true;
                    }
                }
            }
            "Diagnostics" => {
                if self.status.is_empty() {
                    self.status = match config::load() {
                        config::LoadResult::Ok(_) => "Configuration parsed successfully".into(),
                        _ => "Invalid configuration. Review the log.".into(),
                    };
                }
                label(
                    ui,
                    row(r, 33.0, 42.0),
                    &format!(
                        "{} display(s)  ·  Screen {}  ·  Startup {}",
                        ui.display.1,
                        ui.display.0,
                        if sys::is_autostart() { "on" } else { "off" }
                    ),
                );
                for (i, name) in
                    ["Reload configuration", "Open log", "Open settings file", "Windows storage"].iter().enumerate()
                {
                    if button(ui, row(r, 79.0 + i as f32 * 45.0, 36.0), name, false) {
                        match i {
                            0 => {
                                self.status.clear();
                                ui.fx.reload = true;
                                ui.fx.redraw = true;
                            }
                            1 => sys::shell_open(&app_dir().join("notch.log").to_string_lossy()),
                            2 => sys::shell_open(&config::config_path().to_string_lossy()),
                            _ => sys::shell_open("ms-settings:storagesense"),
                        }
                    }
                }
            }
            "Updates" => {
                label(
                    ui,
                    row(r, 32., 48.),
                    &format!(
                        "Version {}  ·  {}    /    Daily GitHub checks pause in Ultra-light.",
                        env!("CARGO_PKG_VERSION"),
                        std::env::consts::ARCH
                    ),
                );
                if draw_toggle_row(ui, row(r, 84., 31.), "Automatic checks", g.check_updates) {
                    if g.check_updates && g.install_updates {
                        ui.fx.save_config.push(("general".into(), "install_updates".into(), "false".into()));
                    }
                    ui.fx.save_config.push(("general".into(), "check_updates".into(), (!g.check_updates).to_string()));
                }
                if draw_toggle_row(
                    ui,
                    row(r, 121., 31.),
                    "Download and install signed updates on exit",
                    g.install_updates,
                ) {
                    if !g.install_updates {
                        ui.fx.save_config.push(("general".into(), "check_updates".into(), "true".into()));
                    }
                    ui.fx.save_config.push((
                        "general".into(),
                        "install_updates".into(),
                        (!g.install_updates).to_string(),
                    ));
                }
                let rr = row(r, 161., 33.);
                if button(ui, cell(rr, 0, 2), "Check now", false) {
                    ui.fx.commands.push(("check-release".into(), vec![]));
                }
                if button(ui, cell(rr, 1, 2), "Open releases", false) {
                    sys::shell_open(RELEASES);
                }
                if let Some(pkg) = &self.package {
                    if button(ui, row(r, 202., 33.), "Show download folder", true) {
                        if let Some(folder) = pkg.path.parent() {
                            sys::shell_open(&folder.to_string_lossy());
                        }
                    }
                    label(
                        ui,
                        row(r, 240., 62.),
                        if pkg.trusted && Self::auto(g) {
                            "Signature verified. Setup will run when you quit from the tray."
                        } else {
                            "Hash verified. Manual installation required. Check the publisher before running."
                        },
                    );
                } else {
                    if self.release.as_ref().is_some_and(Release::downloadable)
                        && !self.downloading
                        && button(ui, row(r, 202., 33.), "Download and verify", true)
                    {
                        self.download(ui.bus);
                        ui.fx.redraw = true;
                    }
                    label(
                        ui,
                        row(r, 240., 62.),
                        if self.update.is_empty() {
                            "Automatic installation requires a trusted signature from the same publisher."
                        } else {
                            &self.update
                        },
                    );
                }
            }
            _ => {}
        }
        if !self.status.is_empty() {
            label(ui, row(r, 268.0, 42.0), &self.status);
        }
    }
}
fn bindings(h: &config::Hotkeys) -> [(&'static str, &'static str, &str); 9] {
    [
        ("toggle", "Open", &h.toggle),
        ("pin", "Pin", &h.pin),
        ("timer", "Timer", &h.timer),
        ("notes", "Notes", &h.notes),
        ("ai", "AI", &h.ai),
        ("selection", "Selection", &h.selection),
        ("clipboard", "Clips", &h.clipboard),
        ("dictate", "Voice", &h.dictate),
        ("play_pause", "Music", &h.play_pause),
    ]
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_versions() {
        assert!(version("v1.10.2") > version("1.2.9"));
        assert!(version("v1.2.3-beta").is_none());
    }
    #[test]
    fn backup_round_trip_preserves_previous_settings() {
        let dir = std::env::temp_dir().join(format!("notch-backup-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("config.toml");
        let old = config::DEFAULT_TEMPLATE.replace("lightweight = false", "lightweight = true");
        fs::write(&path, &old).unwrap();
        transfer("Export", &dir).unwrap();
        transfer("Reset defaults", &dir).unwrap();
        assert_eq!(fs::read_to_string(dir.join("settings-previous.toml")).unwrap(), old);
        transfer("Import", &dir).unwrap();
        let restored = fs::read_to_string(&path).unwrap();
        assert!(toml::from_str::<config::Config>(&restored).unwrap().general.lightweight);
        fs::write(dir.join("settings-export.toml"), "invalid").unwrap();
        assert!(transfer("Import", &dir).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), restored);
        for name in ["config.toml", "settings-export.toml", "settings-previous.toml"] {
            fs::remove_file(dir.join(name)).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn backups() {
        assert!(valid_backup(config::DEFAULT_TEMPLATE));
        assert!(!valid_backup("name='wrong'"));
        assert!(!valid_backup("[general]\nlightweight='x'"));
    }
}
