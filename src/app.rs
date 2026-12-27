//! The notch shell: owns the window, renderer, modules and the state
//! machine (idle → peek → expanded), turns state into spring targets and
//! draws a frame whenever something moves.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, DATE_LONGDATE, TIME_NOSECONDS};
use windows::Win32::Graphics::Gdi::{
    CreateRectRgn, EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, SetWindowRgn, HDC,
    HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows::Win32::System::Power::RegisterPowerSettingNotification;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::SystemServices::{GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{
    SHQueryUserNotificationState, NIN_SELECT, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
};
const NIN_KEYSELECT: u32 = NIN_SELECT | 0x1;
const WM_MOUSELEAVE: u32 = 0x02A3;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::anim::{lerp, Spring};
use crate::bus::{Bus, Msg};
use crate::config::{self, Config, GlassQuality, LoadResult, Material};
use crate::gfx::{self, icons, Gfx, Icon, Painter, Res, TextStyle};
use crate::host::Host;
use crate::hotkeys::{self, Action};
use crate::modules::{
    self, Activity, CardSize, Cx, Effects, Indicator, Key, Module, ModuleId, Peek, Slot, SystemEvent, Trailing,
};
use crate::pacer::Pacer;
use crate::sys::dragdrop::{self, DropEvent};
use crate::tray::{self, MenuState, Tray};
use crate::ui::{ButtonStyle, Input, Ui};
use crate::util::{palette, Color, Rect, SendHwnd};
use crate::window::{WM_APP_BUS, WM_APP_DRAG, WM_APP_FOREGROUND, WM_APP_FRAME, WM_APP_TRAY};
use crate::{ipc, log, sys};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK,
    RIDEV_REMOVE, RID_INPUT, RIM_TYPEKEYBOARD,
};

const HEADER_H: f32 = 50.0;
const PAD: f32 = 20.0;
const BOTTOM_PAD: f32 = 18.0;
const MARGIN: f32 = 48.0;
const WIN_H: f32 = 520.0;
const HOME: ModuleId = "home";
const TIMER_WAKE: usize = 1;
const HOME_HEIGHT: f32 = 144.0;
/// With four tiles in the right column the home page grows a little.
const HOME_HEIGHT_TALL: f32 = 176.0;
const HOME_TILES: usize = 4;
/// Quiet time before GPU caches are released.
// Preserve timers, downloads, clipboard history and ongoing AI / voice work
// across hide. Watchers that only drive visible UI can sleep until restore.
const PAUSABLE: &[ModuleId] = &["apps", "ports", "weather", "osd", "agents", "bluetooth", "privacy"];
const TRIM_DELAY: Duration = Duration::from_secs(3);

static NOTCH_HWND: AtomicIsize = AtomicIsize::new(0);
/// A peek would be visible right now (not hidden, not expanded).
static PEEKS_SHOWN: AtomicBool = AtomicBool::new(false);

/// Whether a peek pushed now would actually be seen. Changes are also
/// broadcast as `SystemEvent::PeeksShown`.
pub fn peeks_shown() -> bool {
    PEEKS_SHOWN.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Idle,
    Peek,
    Expanded,
}

struct ActivePeek {
    peek: Peek,
    until: Instant,
}

struct Anim {
    w: Spring,
    h: Spring,
    r: Spring,
    ear: Spring,
    glass: Spring,
    compact: Spring,
    peek: Spring,
    exp: Spring,
    page_entry: Spring,
    backdrop: Spring,
    shown: Spring,
    growing: bool,
    /// Secondary live-activity bubble (0 hidden .. 1 fully out).
    sec: Spring,
}

impl Anim {
    fn new(w: f32, h: f32) -> Self {
        Self {
            w: Spring::new(w * 0.6, 0.45, 0.85),
            h: Spring::new(0.0, 0.45, 0.85),
            r: Spring::new(10.0, 0.45, 0.9),
            ear: Spring::new(6.0, 0.4, 1.0),
            glass: Spring::unit(0.0, 0.3, 1.0),
            compact: Spring::unit(0.0, 0.18, 1.0),
            peek: Spring::unit(0.0, 0.2, 1.0),
            exp: Spring::unit(0.0, 0.22, 1.0),
            page_entry: Spring::unit(1., 0.19, 1.),
            backdrop: Spring::unit(0., 0.27, 1.),
            shown: Spring::unit(0.0, 0.32, 1.),
            growing: true,
            sec: Spring::unit(0.0, 0.45, 0.8),
        }
        .with_h(h)
    }
    fn with_h(mut self, _h: f32) -> Self {
        self.h.snap(0.0);
        self
    }
    // Reveal from the anchored edge. Moving the rim up while drawing a
    // full-height silhouette at y=0 leaves a second bottom edge.
    fn bounds(&self, win_w: f32, win_h: f32, top: f32) -> Rect {
        let margin = if top > 0. { 0. } else { self.ear.value.max(0.) };
        let w = self.w.value.max(0.).min((win_w - 2. * margin).max(0.));
        let h = self.h.value.clamp(0., (win_h - top).max(0.)) * self.shown.value.clamp(0., 1.);
        Rect::new((win_w - w) * 0.5, top, w, h)
    }

    fn target_shape(&mut self, t: &Targets, speed: f32, bounce: f32) {
        // Keep one response through overshoot. Changing damping as the spring
        // crosses its destination used to produce a second kick on the way back.
        if t.w != self.w.target || t.h != self.h.target {
            self.growing = t.w > self.w.value + 0.5 || t.h > self.h.value + 0.5;
        }
        let (resp, damp) =
            if self.growing { (0.40 / speed, 1.0 - 0.32 * bounce) } else { (0.30 / speed, 1.0 - 0.09 * bounce) };
        for s in [&mut self.w, &mut self.h, &mut self.r] {
            s.set_params(resp, damp);
        }
        self.w.set_target(t.w);
        self.h.set_target(t.h);
        self.r.set_target(t.r);
        self.ear.set_target(t.ear);
        self.glass.set_target(t.glass);
        self.shown.set_params(0.32 / speed, 1.0);
        self.shown.set_target(if t.shown { 1.0 } else { 0.0 });
    }

    fn step(&mut self, dt: f32) -> bool {
        let mut m = false;
        for s in [
            &mut self.w,
            &mut self.h,
            &mut self.r,
            &mut self.ear,
            &mut self.glass,
            &mut self.compact,
            &mut self.peek,
            &mut self.exp,
            &mut self.page_entry,
            &mut self.backdrop,
            &mut self.shown,
            &mut self.sec,
        ] {
            m |= s.step(dt);
        }
        m
    }
}

struct Targets {
    w: f32,
    h: f32,
    r: f32,
    ear: f32,
    glass: f32,
    compact: bool,
    peek: bool,
    exp: bool,
    shown: bool,
    sec: bool,
}

pub struct App {
    hwnd: HWND,
    cfg: Config,
    gfx: Gfx,
    res: Res,
    host: Host,
    pacer: Pacer,
    bus: Bus,
    rx: Receiver<Msg>,
    modules: Vec<Box<dyn Module>>,
    costs: Vec<crate::ui::ModuleCost>,
    started: Vec<bool>,
    /// Tick deadline each module asked for when the wake timer was last armed.
    /// `next_tick()` is relative to "now", so it must be cached to ever come due.
    tick_at: Vec<Option<Instant>>,
    wake_at: Option<Instant>,

    monitor: HMONITOR,
    display: (usize, usize),
    scale: f32,
    win_w: f32,
    win_h: f32,
    win_px: (i32, i32, i32, i32),
    detached: bool,
    drag_anchor: Option<(i32, i32)>,

    mode: Mode,
    wallpaper: Option<Color>,
    widgets: Vec<crate::widgets::Widget>,
    pinned: bool,
    page: ModuleId,
    peek: Option<ActivePeek>,
    fading_peek: Option<Peek>,
    peek_queue: VecDeque<Peek>,

    hovering: bool,
    hover_since: Option<Instant>,
    leave_since: Option<Instant>,
    /// Opened by click/hotkey/CLI: auto-close if the mouse never comes by.
    auto_close: Option<Instant>,
    tracking: bool,
    input: Input,
    keyboard: bool,
    high_surrogate: Option<u16>,

    anim: Anim,
    last_frame: Instant,
    dirty: bool,
    /// When to release GPU caches (set when a frame burst ends).
    trim_at: Option<Instant>,
    region: Option<(i32, i32, i32, i32)>,
    region_anim: Option<Rect>,
    fs_hidden: bool,
    user_hidden: bool,
    saving: bool,
    on_battery: bool,
    light: gfx::GlassLight,
    preview: Option<modules::GlassPreview>,
    gpu_failed: bool,
    activity_index: usize,
    shown_once: bool,

    tray: Option<Tray>,
    hotkeys: Vec<hotkeys::Registered>,
    msg_taskbar_created: u32,
    accent: Color,
    hooks: Vec<HWINEVENTHOOK>,
    loc_hook: Option<HWINEVENTHOOK>,
    loc_pid: u32,
    activity: Option<Activity>,
    secondary: Option<Activity>,
    indicators: Vec<Indicator>,
    clock_min: u16,
    /// Virtual key of the dictation hotkey (its release ends push-to-talk).
    dictate_vk: u16,
    /// Watched keys currently held (raw input repeats are dropped).
    raw_down: Vec<u16>,
    listening: (bool, bool),
    /// Files are being dragged over the notch (keeps it open).
    drag_hover: bool,
    /// Files to drag out once the window proc is outside the app borrow.
    pending_drag: Option<Vec<String>>,
    /// Frame statistics for the DN_DEBUG log.
    /// Frames in the current burst: (start, spring, animate, dirty).
    stats: (Option<Instant>, u32, u32, u32),
    debug: bool,
    focus_mode: bool,
    desktop: crate::desktop::Desktop,
}

fn render_backend(hwnd: HWND, software: bool) -> Result<(Gfx, Res, Host)> {
    let gfx = Gfx::new(software)?;
    gfx.set_budget(software);
    let host = Host::new(hwnd, &gfx, 64, 64)?;
    let res = Res::new(host.resource_target(&gfx)?)?;
    Ok((gfx, res, host))
}

impl App {
    pub fn new(hwnd: HWND, cfg: Config) -> Result<Box<App>> {
        let software = cfg.start_in_software();
        let (gfx, res, host) = render_backend(hwnd, software).or_else(|e| {
            if software {
                return Err(e);
            }
            log!("GPU unavailable, using Lite: {e}");
            crate::window::renderer_style(hwnd, true);
            render_backend(hwnd, true)
        })?;
        let gpu_failed = !software && gfx.gpu.is_none();
        gfx.set_budget(
            cfg.general.lightweight
                || (cfg.appearance.material() == Material::Liquid && cfg.glass_quality() == GlassQuality::Adaptive),
        );
        let shwnd = SendHwnd::new(hwnd);
        let pacer = Pacer::new(shwnd);
        let (bus, rx) = Bus::new(shwnd);
        let modules = modules::all();
        let n = modules.len();
        NOTCH_HWND.store(hwnd.0 as isize, Ordering::Release);
        let anim = Anim::new(cfg.appearance.notch_width, cfg.appearance.notch_height);
        let focus_mode = cfg.modules.timer && cfg.timer.focus_suppress_peeks;
        Ok(Box::new(App {
            hwnd,
            gfx,
            res,
            host,
            pacer,
            bus,
            rx,
            costs: modules.iter().map(|m| crate::ui::ModuleCost::new(m.id())).collect(),
            modules,
            started: vec![false; n],
            tick_at: vec![None; n],
            wake_at: None,
            monitor: HMONITOR::default(),
            display: (1, 1),
            scale: 1.0,
            win_w: 0.0,
            win_h: 0.0,
            win_px: (0, 0, 0, 0),
            detached: false,
            drag_anchor: None,
            mode: Mode::Idle,
            wallpaper: None,
            widgets: Vec::new(),
            pinned: false,
            page: HOME,
            peek: None,
            fading_peek: None,
            peek_queue: VecDeque::new(),
            hovering: false,
            hover_since: None,
            leave_since: None,
            auto_close: None,
            tracking: false,
            input: Input::default(),
            keyboard: false,
            high_surrogate: None,
            anim,
            last_frame: Instant::now(),
            dirty: true,
            trim_at: None,
            region: None,
            region_anim: None,
            fs_hidden: false,
            user_hidden: false,
            saving: modules::battery::saving(),
            on_battery: modules::battery::on_battery(),
            light: Default::default(),
            preview: None,
            gpu_failed,
            activity_index: 0,
            shown_once: false,
            tray: None,
            hotkeys: Vec::new(),
            msg_taskbar_created: unsafe { RegisterWindowMessageW(windows::core::w!("TaskbarCreated")) },
            accent: Color::white(0.92),
            hooks: Vec::new(),
            loc_hook: None,
            loc_pid: 0,
            activity: None,
            secondary: None,
            indicators: Vec::new(),
            clock_min: 99,
            dictate_vk: 0,
            raw_down: Vec::new(),
            listening: (false, false),
            drag_hover: false,
            pending_drag: None,
            stats: (None, 0, 0, 0),
            debug: std::env::var_os("DN_DEBUG").is_some(),
            focus_mode,
            desktop: Default::default(),
            cfg,
        }))
    }

    /// Second-stage init once the app is reachable from the window proc.
    pub fn start(&mut self, restore_pin: bool) {
        self.refresh_wallpaper();
        self.place();
        self.tray = Some(Tray::new(self.hwnd));
        self.register_hotkeys();
        unsafe {
            let h = HANDLE(self.hwnd.0);
            let _ = RegisterPowerSettingNotification(h, &GUID_ACDC_POWER_SOURCE, DEVICE_NOTIFY_WINDOW_HANDLE);
            let _ =
                RegisterPowerSettingNotification(h, &GUID_BATTERY_PERCENTAGE_REMAINING, DEVICE_NOTIFY_WINDOW_HANDLE);
            let fg = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(win_event_cb),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if !fg.is_invalid() {
                self.hooks.push(fg);
            }
        }
        dragdrop::register_target(self.hwnd, |ev| crate::window::with_app(|a| a.on_drop_event(ev)).unwrap_or(false));
        sys::watch_config(self.bus.clone());
        if self.cfg.general.start_with_windows != sys::is_autostart() {
            sys::set_autostart(self.cfg.general.start_with_windows);
        }
        self.sync_modules();
        self.on_foreground_changed();
        if restore_pin {
            if let Ok(saved) = std::fs::read_to_string(crate::util::app_dir().join("pinned-page")) {
                let page = leak_page(saved.trim());
                self.pinned = true;
                self.expand_with_focus(Some(if self.page_available(page) { page } else { HOME }), false);
                log!("restored pin: {}", self.page);
            }
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.request_frame();
        log!("started: scale={} monitor={:?}", self.scale, self.win_px);
    }

    pub fn shutdown(&mut self) {
        for (i, m) in self.modules.iter_mut().enumerate() {
            if self.started[i] {
                m.stop();
                self.started[i] = false;
            }
        }
        for h in self.hooks.drain(..) {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
        if let Some(h) = self.loc_hook.take() {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
        hotkeys::unregister_all(self.hwnd);
        dragdrop::revoke_target(self.hwnd);
        self.tray = None;
        self.pacer.stop();
    }

    // -----------------------------------------------------------------------
    // Message handling
    // -----------------------------------------------------------------------

    pub fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APP_FRAME => {
                self.pacer.frame_consumed();
                if self.dirty || self.pacer.is_active() {
                    self.frame();
                }
                Some(LRESULT(0))
            }
            WM_APP_BUS => {
                self.drain_bus();
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == TIMER_WAKE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_WAKE);
                }
                self.wake_at = None;
                self.on_wake();
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                if let Some((x, y)) = self.drag_anchor {
                    unsafe {
                        let mut pt = POINT::default();
                        let mut mi =
                            MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                        if GetCursorPos(&mut pt).is_ok() && GetMonitorInfoW(self.monitor, &mut mi).as_bool() {
                            let w = mi.rcWork;
                            let left = (pt.x - x).clamp(w.left, (w.right - self.win_px.2).max(w.left));
                            let top = (pt.y - y).clamp(w.top, (w.bottom - self.win_px.3).max(w.top));
                            if SetWindowPos(
                                self.hwnd,
                                None,
                                left,
                                top,
                                0,
                                0,
                                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSIZE,
                            )
                            .is_ok()
                            {
                                self.win_px.0 = left;
                                self.win_px.1 = top;
                            }
                        }
                    }
                    return Some(LRESULT(0));
                }
                let (x, y) = self.lp_to_logical(lp);
                self.on_mouse_move(x, y);
                Some(LRESULT(0))
            }
            WM_MOUSELEAVE => {
                self.tracking = false;
                let mut pt = POINT::default();
                let still_inside = unsafe {
                    GetCursorPos(&mut pt).is_ok()
                        && windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt).as_bool()
                        && self.hover_zone().contains(pt.x as f32 / self.scale, pt.y as f32 / self.scale)
                };
                if !still_inside && self.input.down.is_none() {
                    self.set_hover(false);
                    self.input.mouse = None;
                    self.request_frame();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let p = self.lp_to_logical(lp);
                let inside = self.hover_zone().contains(p.0, p.1) && !self.fs_hidden;
                self.set_hover(inside);
                self.input.mouse = if inside { Some(p) } else { None };
                if inside && self.pinned && self.mode == Mode::Expanded && unsafe { GetKeyState(VK_MENU.0 as i32) } < 0
                {
                    self.input.down = None;
                    self.drag_anchor = Some(((p.0 * self.scale).round() as i32, (p.1 * self.scale).round() as i32));
                    self.detached = true;
                    unsafe {
                        let _ = SetCapture(self.hwnd);
                    }
                    self.request_frame();
                    return Some(LRESULT(0));
                }
                let resizing = self.mode == Mode::Expanded
                    && (self.anim.exp.value < 0.97
                        || (self.body_rect().h - self.targets().h).abs() > 2.0
                        || (self.anim.w.value - self.cfg.appearance.expanded_width).abs() > 2.0);
                if resizing {
                    self.input.down = None;
                    return Some(LRESULT(0));
                }
                self.input.down = Some(p);
                // Keep the press and release together when a slider drag crosses
                // the window edge. The shelf runs its own OLE drag loop.
                if inside && self.mode == Mode::Expanded && self.page != "shelf" {
                    unsafe {
                        let _ = SetCapture(self.hwnd);
                    }
                }
                self.request_frame();
                Some(LRESULT(0))
            }
            WM_CAPTURECHANGED => {
                self.drag_anchor = None;
                if self.input.down.take().is_some() {
                    self.request_frame();
                    self.schedule_wake();
                }
                None
            }
            WM_LBUTTONUP => {
                if self.drag_anchor.take().is_some() {
                    unsafe {
                        if GetCapture() == self.hwnd {
                            let _ = ReleaseCapture();
                        }
                    }
                    return Some(LRESULT(0));
                }
                unsafe {
                    if GetCapture() == self.hwnd {
                        let _ = ReleaseCapture();
                    }
                }
                let p = self.lp_to_logical(lp);
                let inside = self.hover_zone().contains(p.0, p.1) && !self.fs_hidden;
                self.set_hover(inside);
                self.input.mouse = if inside { Some(p) } else { None };
                self.on_click(p);
                if self.input.click.is_some() {
                    self.frame();
                }
                if !inside {
                    self.set_hover(false);
                } else {
                    let mut pt = POINT::default();
                    let cursor_inside = unsafe {
                        GetCursorPos(&mut pt).is_ok()
                            && windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt).as_bool()
                            && self.hover_zone().contains(pt.x as f32 / self.scale, pt.y as f32 / self.scale)
                    };
                    if !cursor_inside {
                        self.hovering = false;
                        self.hover_since = None;
                        self.leave_since = None;
                        self.auto_close = Some(Instant::now() + Duration::from_secs(8));
                    }
                }
                Some(LRESULT(0))
            }
            WM_MBUTTONUP if self.cfg.general.gestures && self.mode == Mode::Idle => {
                self.broadcast(SystemEvent::Command { verb: "playpause".into(), args: vec![] });
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16;
                if self.mode == Mode::Idle && self.cfg.general.gestures {
                    if unsafe { GetKeyState(VK_SHIFT.0 as i32) } >= 0 && self.page_available("controls") {
                        self.broadcast(SystemEvent::Command {
                            verb: if delta > 0 { "louder" } else { "quieter" }.into(),
                            args: vec![],
                        });
                    } else if self.secondary.is_some() {
                        self.activity_index += 1;
                    } else if self.activity.as_ref().is_some_and(|a| a.page == Some("media")) {
                        self.broadcast(SystemEvent::Command {
                            verb: if delta > 0 { "next" } else { "prev" }.into(),
                            args: vec![],
                        });
                    }
                } else {
                    self.input.wheel += delta as f32 / 120.0;
                }
                self.request_frame();
                Some(LRESULT(0))
            }
            WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_HOTKEY => {
                let id = wp.0 as i32;
                if let Some(h) = self.hotkeys.iter().find(|h| h.id == id) {
                    let a = h.action;
                    self.on_hotkey(a);
                } else if let Some(a) = hotkeys::action_for_id(id) {
                    self.on_hotkey(a);
                } else {
                    self.broadcast(SystemEvent::Hotkey(id));
                }
                Some(LRESULT(0))
            }
            WM_APP_TRAY => {
                let ev = (lp.0 as u32) & 0xFFFF;
                if ev == NIN_SELECT || ev == NIN_KEYSELECT || ev == WM_LBUTTONUP {
                    self.toggle();
                }
                Some(LRESULT(0))
            }
            WM_APP_FOREGROUND => {
                self.on_foreground_changed();
                Some(LRESULT(0))
            }
            WM_INPUT => {
                self.on_raw_input(lp);
                None // DefWindowProc must still see WM_INPUT
            }
            WM_CLIPBOARDUPDATE => {
                self.broadcast(SystemEvent::ClipboardChanged);
                Some(LRESULT(0))
            }
            WM_DEVICECHANGE if matches!(wp.0, 0x8000 | 0x8004 | 7) => {
                self.broadcast(SystemEvent::DrivesChanged);
                None
            }
            WM_POWERBROADCAST => {
                if matches!(wp.0, 7 | 18) {
                    // PBT_APMRESUMESUSPEND / PBT_APMRESUMEAUTOMATIC
                    self.last_frame = Instant::now();
                    self.place();
                }
                self.saving = modules::battery::saving();
                self.on_battery = modules::battery::on_battery();
                self.broadcast(SystemEvent::PowerChanged);
                self.request_frame();
                Some(LRESULT(1))
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                self.input.down = None;
                self.input.mouse = None;
                self.place();
                Some(LRESULT(0))
            }
            WM_SETTINGCHANGE => {
                if wp.0 as u32 == SPI_SETDESKWALLPAPER.0 {
                    self.refresh_wallpaper();
                }
                if wp.0 as u32 == SPI_SETWORKAREA.0 {
                    self.place();
                }
                if let Some(t) = self.tray.as_mut() {
                    t.refresh_icon();
                }
                None
            }
            WM_COPYDATA => {
                if let Some(args) = ipc::decode(lp) {
                    self.on_ipc(args);
                }
                Some(LRESULT(1))
            }
            WM_ACTIVATE => {
                let state = (wp.0 & 0xFFFF) as u32;
                if state == WA_INACTIVE && self.keyboard {
                    self.set_keyboard(false);
                    if self.can_auto_close() {
                        self.collapse();
                    }
                }
                None
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                if self.keyboard {
                    if wp.0 == VK_TAB.0 as usize && unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0 {
                        let reverse = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                        let pages: Vec<_> = [HOME, "all"]
                            .into_iter()
                            .chain(PAGE_GROUPS.iter().flat_map(|(_, _, ids)| ids.iter().copied()))
                            .chain(["settings"])
                            .filter(|&p| self.page_available(p))
                            .collect();
                        let i = pages.iter().position(|&id| id == self.page).unwrap_or(0);
                        let delta = if reverse { pages.len() - 1 } else { 1 };
                        self.expand(Some(pages[(i + delta) % pages.len()]));
                        self.set_keyboard(true);
                        return Some(LRESULT(0));
                    }
                    if let Some(k) = translate_key(wp.0 as u32) {
                        self.on_key(k);
                        return Some(LRESULT(0));
                    }
                }
                None
            }
            WM_CHAR => {
                if self.keyboard {
                    let u = wp.0 as u16;
                    let ch = if (0xD800..0xDC00).contains(&u) {
                        self.high_surrogate = Some(u);
                        None
                    } else if (0xDC00..0xE000).contains(&u) {
                        self.high_surrogate.take().and_then(|hi| char::decode_utf16([hi, u]).next()?.ok())
                    } else {
                        char::from_u32(u as u32)
                    };
                    if let Some(c) = ch {
                        if !c.is_control() {
                            self.on_key(Key::Char(c));
                        }
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_CLOSE => {
                self.quit();
                Some(LRESULT(0))
            }
            WM_DESTROY => {
                self.shutdown();
                unsafe { PostQuitMessage(0) };
                Some(LRESULT(0))
            }
            _ if msg == self.msg_taskbar_created && msg != 0 => {
                if let Some(t) = self.tray.as_mut() {
                    t.readd();
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }

    fn on_raw_input(&mut self, lp: LPARAM) {
        let mut ri = RAWINPUT::default();
        let mut size = std::mem::size_of::<RAWINPUT>() as u32;
        let n = unsafe {
            GetRawInputData(
                HRAWINPUT(lp.0 as *mut _),
                RID_INPUT,
                Some(&mut ri as *mut _ as *mut _),
                &mut size,
                std::mem::size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if n == u32::MAX || ri.header.dwType != RIM_TYPEKEYBOARD.0 {
            return;
        }
        let kb = unsafe { ri.data.keyboard };
        let vk = kb.VKey;
        let watched = [VK_CAPITAL.0, VK_NUMLOCK.0, VK_SCROLL.0].contains(&vk) || (vk != 0 && vk == self.dictate_vk);
        if !watched {
            return;
        }
        let down = kb.Flags as u32 & RI_KEY_BREAK == 0;
        if down {
            if self.raw_down.contains(&vk) {
                return; // auto-repeat
            }
            self.raw_down.push(vk);
        } else {
            // A registered hotkey's key-down never reaches raw input, its key-up does.
            self.raw_down.retain(|&k| k != vk);
        }
        self.broadcast(SystemEvent::RawKey { vk, down });
    }

    /// OLE drop target callbacks (files dragged onto the notch).
    pub fn on_drop_event(&mut self, ev: DropEvent) -> bool {
        if !self.module_index("shelf").is_some_and(|i| self.started[i]) {
            return false;
        }
        match ev {
            DropEvent::Enter => {
                self.drag_hover = true;
                self.user_hidden = false;
                if self.mode != Mode::Expanded || self.page != "shelf" {
                    self.expand(Some("shelf"));
                }
                self.broadcast(SystemEvent::DragHover(true));
            }
            DropEvent::Leave => {
                self.drag_hover = false;
                self.leave_since = Some(Instant::now());
                self.broadcast(SystemEvent::DragHover(false));
            }
            DropEvent::Drop(files) => {
                self.drag_hover = false;
                // the cursor is on the notch but sends no moves until it does
                self.leave_since = None;
                self.auto_close = Some(Instant::now() + Duration::from_secs(4));
                self.broadcast(SystemEvent::DragHover(false));
                self.broadcast(SystemEvent::Dropped(files));
            }
        }
        self.request_frame();
        self.schedule_wake();
        true
    }

    /// Files to drag out (see `WM_APP_DRAG` in window.rs). The button-up ends
    /// up in the drag loop, so the press is forgotten here.
    pub fn take_drag(&mut self) -> Option<Vec<String>> {
        self.input.down = None;
        self.pending_drag.take()
    }

    pub fn drag_finished(&mut self) {
        // The drag loop held the mouse capture, so WM_MOUSELEAVE may never
        // have arrived; resync hover from the real cursor position.
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt);
        }
        let (x, y) = (pt.x as f32 / self.scale, pt.y as f32 / self.scale);
        if !self.hover_zone().contains(x, y) {
            self.tracking = false;
            self.input.mouse = None;
            self.set_hover(false);
        }
        self.broadcast(SystemEvent::DragOutDone);
        self.request_frame();
    }

    fn lp_to_logical(&self, lp: LPARAM) -> (f32, f32) {
        let x = (lp.0 & 0xFFFF) as u16 as i16 as f32;
        let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
        (x / self.scale, y / self.scale)
    }

    fn drain_bus(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Module(id, payload) => {
                    if let Some(i) = self.modules.iter().position(|m| m.id() == id) {
                        if self.started[i] {
                            let mut fx = Effects::default();
                            {
                                let mut cx = Cx {
                                    bus: &self.bus,
                                    cfg: &self.cfg,
                                    fx: &mut fx,
                                    hwnd: SendHwnd::new(self.hwnd),
                                    now: Instant::now(),
                                };
                                if self.cfg.general.wallpaper && payload.is::<Color>() {
                                    self.wallpaper = payload.downcast_ref::<Color>().copied();
                                    cx.fx.redraw = true;
                                } else {
                                    self.costs[i].measure(|| self.modules[i].on_message(payload, &mut cx));
                                }
                            }
                            self.apply_effects(fx);
                        }
                    }
                }
                Msg::ConfigFileChanged => self.reload_config(),
            }
        }
        self.schedule_wake();
    }

    fn broadcast(&mut self, ev: SystemEvent) {
        let mut fx = Effects::default();
        {
            let now = Instant::now();
            let hwnd = SendHwnd::new(self.hwnd);
            for (i, m) in self.modules.iter_mut().enumerate() {
                if self.started[i] {
                    let mut cx = Cx { bus: &self.bus, cfg: &self.cfg, fx: &mut fx, hwnd, now };
                    self.costs[i].measure(|| m.on_system(&ev, &mut cx));
                }
            }
        }
        self.apply_effects(fx);
        self.schedule_wake();
    }

    fn apply_effects(&mut self, fx: Effects) {
        let saved_config = !fx.save_config.is_empty();
        config::set_values(&fx.save_config);
        if saved_config || fx.reload {
            self.reload_config();
        }
        if let Some(minutes) = fx.snooze_minutes {
            self.desktop.snooze(minutes, Instant::now());
            self.filter_previews();
            self.request_frame();
        }
        if let Some(active) = fx.capture_active {
            self.desktop.capture_active = active;
            self.filter_previews();
        }
        if let Some(f) = fx.focus_mode {
            let next = f && self.cfg.modules.timer;
            if next != self.focus_mode {
                self.focus_mode = next;
                self.filter_previews();
                self.broadcast(SystemEvent::Command {
                    verb: "focus-state".into(),
                    args: vec![if next { "on" } else { "off" }.into()],
                });
            }
        }
        for (verb, args) in fx.commands {
            if verb == "widget" {
                self.on_ipc(vec![verb, args.first().cloned().unwrap_or_default()]);
            } else if verb == "ai" {
                self.on_hotkey(Action::Ai);
            } else {
                self.broadcast(SystemEvent::Command { verb, args });
            }
        }
        for p in fx.peeks {
            self.push_peek(p);
        }
        if let Some(page) = fx.open_page {
            self.expand(Some(page));
        }
        if fx.expand && self.mode != Mode::Expanded {
            self.expand(None);
        }
        if fx.toggle_pin {
            self.set_pinned(!self.pinned);
        }
        if fx.collapse {
            self.collapse();
        }
        if let Some(k) = fx.keyboard_focus {
            self.set_keyboard(k);
        }
        if let Some(files) = fx.drag_files {
            if !files.is_empty() && self.pending_drag.is_none() {
                self.pending_drag = Some(files);
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_APP_DRAG, WPARAM(0), LPARAM(0));
                }
            }
        }
        if fx.redraw || fx.animate || fx.layout_changed {
            self.request_frame();
        }
    }

    // -----------------------------------------------------------------------
    // Modules
    // -----------------------------------------------------------------------

    fn sync_listeners(&mut self) {
        let enabled = !self.cfg.general.ultra_light && !crate::window::isolated();
        let clipboard = enabled && self.cfg.modules.clipboard;
        let raw = enabled && (self.cfg.modules.locks || self.dictate_vk != 0);
        unsafe {
            if clipboard != self.listening.0 {
                let result = if clipboard {
                    AddClipboardFormatListener(self.hwnd)
                } else {
                    RemoveClipboardFormatListener(self.hwnd)
                };
                if result.is_ok() {
                    self.listening.0 = clipboard;
                }
            }
            if raw != self.listening.1 {
                let rid = RAWINPUTDEVICE {
                    usUsagePage: 1,
                    usUsage: 6,
                    dwFlags: if raw { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
                    hwndTarget: if raw { self.hwnd } else { HWND::default() },
                };
                if RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32).is_ok() {
                    self.raw_down.clear();
                    self.listening.1 = raw;
                }
            }
        }
    }

    fn sync_modules(&mut self) {
        self.sync_listeners();
        let hwnd = SendHwnd::new(self.hwnd);
        let mut fx = Effects::default();
        for (i, m) in self.modules.iter_mut().enumerate() {
            let want = self.cfg.modules.is_enabled(m.id())
                && (!self.cfg.general.ultra_light || config::essential(m.id()))
                && (!(self.user_hidden || self.fs_hidden) || !PAUSABLE.contains(&m.id()));
            self.costs[i].active.set(want);
            if want && !self.started[i] {
                let mut cx = Cx { bus: &self.bus, cfg: &self.cfg, fx: &mut fx, hwnd, now: Instant::now() };
                self.costs[i].measure(|| m.start(&mut cx));
                self.started[i] = true;
            } else if !want && self.started[i] {
                m.stop();
                self.started[i] = false;
            }
        }
        if !self.module_index("privacy").is_some_and(|i| self.started[i]) {
            self.desktop.capture_active = false;
        }
        if !self.cfg.modules.timer {
            self.focus_mode = false;
        }
        if !self.fs_hidden && !self.page_available(self.page) {
            self.page = HOME;
            if self.pinned {
                self.save_pin();
            }
            self.set_keyboard(false);
        }
        if self.mode == Mode::Expanded {
            self.broadcast(SystemEvent::Page((!self.fs_hidden).then_some(self.page)));
        }
        self.apply_effects(fx);
        self.request_frame();
    }

    fn page_available(&self, page: ModuleId) -> bool {
        matches!(page, HOME | "all")
            || self.modules.iter().enumerate().any(|(i, m)| self.started[i] && m.id() == page && m.has_page())
    }

    fn module_index(&self, id: ModuleId) -> Option<usize> {
        self.modules.iter().position(|m| m.id() == id)
    }

    fn refresh_activity(&mut self) {
        let mut acts: Vec<Activity> = Vec::new();
        self.indicators.clear();
        if self.desktop.hidden(&self.cfg.general) {
            self.activity = None;
            self.secondary = None;
            self.accent = Color::parse(&self.cfg.appearance.accent).unwrap_or(Color::white(0.92));
            return;
        }
        for (i, m) in self.modules.iter().enumerate() {
            if !self.started[i] {
                continue;
            }
            if let Some(a) = m.activity() {
                acts.push(a);
            }
            m.indicators(&mut self.indicators);
        }
        // stable sort: equal priorities keep module order
        acts.sort_by_key(|a| std::cmp::Reverse(a.priority));
        if !acts.is_empty() {
            self.activity_index %= acts.len();
            acts.rotate_left(self.activity_index);
        } else {
            self.activity_index = 0;
        }
        let mut it = acts.into_iter();
        self.activity = it.next();
        self.secondary = it.next();
        // accent from album art if configured
        self.accent = match self.wallpaper.or_else(|| Color::parse(&self.cfg.appearance.accent)) {
            Some(c) => c,
            None => self
                .module_index("media")
                .filter(|&i| self.started[i])
                .and_then(|i| self.modules[i].activity())
                .and_then(|a| match a.left {
                    Slot::Image { current, .. } => current.accent,
                    _ => None,
                })
                .unwrap_or(Color::white(0.92)),
        };
    }

    fn on_wake(&mut self) {
        let now = Instant::now();
        if self.desktop.snoozed_until.is_some_and(|end| now >= end) {
            self.desktop.snoozed_until = None;
            if self.page == "settings" && self.mode == Mode::Expanded {
                self.request_frame();
            }
        }
        // module ticks
        let mut fx = Effects::default();
        {
            let hwnd = SendHwnd::new(self.hwnd);
            for (i, m) in self.modules.iter_mut().enumerate() {
                if self.started[i] && self.tick_at[i].is_some_and(|t| t <= now) {
                    self.tick_at[i] = None;
                    let mut cx = Cx { bus: &self.bus, cfg: &self.cfg, fx: &mut fx, hwnd, now };
                    self.costs[i].measure(|| m.on_tick(&mut cx));
                    fx.redraw = true;
                }
            }
        }
        self.apply_effects(fx);
        self.process_timeouts(now);
        if self.trim_at.is_some_and(|t| t <= now + Duration::from_millis(2)) {
            self.trim_at = None;
            self.res.trim_idle(self.mode != Mode::Expanded || self.fs_hidden);
            self.host.reset_dc(&self.gfx);
            self.gfx.trim();
            self.sync_renderer(true);
        }
        if self.mode == Mode::Expanded && self.page == HOME && !self.fs_hidden {
            let st = unsafe { GetLocalTime() };
            if st.wMinute != self.clock_min {
                self.request_frame();
            }
        }
        self.schedule_wake();
    }

    /// Arm a single Win32 timer for the earliest pending deadline.
    fn schedule_wake(&mut self) {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        let mut consider = |t: Instant| {
            next = Some(next.map_or(t, |n: Instant| n.min(t)));
        };
        for (i, m) in self.modules.iter().enumerate() {
            // Keep a scheduled relative deadline across repaints until it fires.
            self.tick_at[i] =
                if self.started[i] { m.next_tick().map(|t| self.tick_at[i].map_or(t, |old| old.min(t))) } else { None };
            if let Some(t) = self.tick_at[i] {
                consider(t);
            }
        }
        let g = &self.cfg.general;
        if self.mode != Mode::Expanded && self.hovering && g.expand_on_hover && !self.user_hidden {
            if let Some(h) = self.hover_since {
                consider(h + Duration::from_millis(g.hover_delay_ms as u64));
            }
        }
        if self.can_auto_close() {
            if let Some(l) = self.leave_since {
                consider(l + Duration::from_millis(g.collapse_delay_ms as u64));
            }
            if let Some(t) = self.auto_close {
                consider(t);
            }
        }
        if let Some(p) = &self.peek {
            if !(self.hovering && self.mode == Mode::Peek) {
                consider(p.until);
            }
        }
        if let Some(end) = self.desktop.snoozed_until {
            consider(end);
        }
        if let Some(t) = self.trim_at {
            consider(t);
        }
        if self.mode == Mode::Expanded && self.page == HOME && !self.fs_hidden {
            consider(now + Duration::from_secs(15));
        }
        if next == self.wake_at {
            return;
        }
        self.wake_at = next;
        unsafe {
            match next {
                Some(t) => {
                    let ms = t.saturating_duration_since(now).as_millis().clamp(1, 0x7FFF_FFFF) as u32;
                    SetTimer(Some(self.hwnd), TIMER_WAKE, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(self.hwnd), TIMER_WAKE);
                }
            }
        }
    }

    fn process_timeouts(&mut self, now: Instant) {
        let g = &self.cfg.general;
        if self.mode != Mode::Expanded && self.hovering && g.expand_on_hover && !self.user_hidden {
            if let Some(h) = self.hover_since {
                if now >= h + Duration::from_millis(g.hover_delay_ms as u64) {
                    self.hover_since = None;
                    let page = self.peek.as_ref().and_then(|p| p.peek.page);
                    self.expand_with_focus(page, false);
                }
            }
        }
        if self.can_auto_close() {
            let leave = self.leave_since.map(|l| l + Duration::from_millis(self.cfg.general.collapse_delay_ms as u64));
            if leave.into_iter().chain(self.auto_close).any(|t| now >= t) {
                self.collapse();
            }
        }
        if let Some(p) = &self.peek {
            if now >= p.until && !(self.hovering && self.mode == Mode::Peek) {
                self.next_peek();
            }
        }
    }

    // -----------------------------------------------------------------------
    // State transitions
    // -----------------------------------------------------------------------

    fn expand(&mut self, page: Option<ModuleId>) {
        self.expand_with_focus(page, true);
    }

    fn expand_with_focus(&mut self, page: Option<ModuleId>, focus: bool) {
        if !self.user_hidden
            && !self.fs_hidden
            && !self.cfg.general.ultra_light
            && PAUSABLE
                .iter()
                .any(|id| self.cfg.modules.is_enabled(id) && self.module_index(id).is_some_and(|i| !self.started[i]))
        {
            self.sync_modules();
        }
        let target = page.filter(|p| self.page_available(p)).unwrap_or_else(|| {
            if self.mode == Mode::Expanded {
                self.page
            } else if !self.cfg.general.smart_expand {
                HOME
            } else {
                self.activity.as_ref().and_then(|a| a.page).filter(|p| self.page_available(p)).unwrap_or(HOME)
            }
        });
        if target == "settings" && (self.mode != Mode::Expanded || self.page != target) {
            self.refresh_desktop(true);
        }
        let was = self.mode;
        let changed = was != Mode::Expanded || self.page != target;
        if was == Mode::Expanded && changed && !self.cfg.appearance.reduced_motion {
            self.anim.page_entry.snap(0.);
        }
        self.page = target;
        self.mode = Mode::Expanded;
        self.fading_peek = self.peek.take().map(|p| p.peek);
        self.leave_since = None;
        self.auto_close = if self.hovering { None } else { Some(Instant::now() + Duration::from_secs(8)) };
        let wants_kb = self.module_index(target).is_some_and(|i| self.modules[i].wants_keyboard());
        self.set_keyboard(focus && wants_kb);
        if changed {
            self.res.clear_layouts();
            self.input.down = None;
            if self.pinned {
                self.save_pin();
            }
        }
        if was != Mode::Expanded {
            self.broadcast(SystemEvent::Expanded(true));
        }
        if changed {
            self.broadcast(SystemEvent::Page((!self.fs_hidden).then_some(target)));
        }
        self.request_frame();
        self.schedule_wake();
    }

    fn can_auto_close(&self) -> bool {
        self.mode == Mode::Expanded
            && !self.pinned
            && !self.hovering
            && !self.keyboard
            && !self.drag_hover
            && self.input.down.is_none()
    }

    fn save_pin(&self) {
        let path = crate::util::app_dir().join("pinned-page");
        let result = if self.pinned { std::fs::write(path, self.page) } else { std::fs::remove_file(path) };
        if let Err(e) = result {
            if e.kind() != std::io::ErrorKind::NotFound {
                log!("pin state: {e}");
            }
        }
    }

    fn set_pinned(&mut self, pinned: bool) {
        if self.pinned == pinned {
            return;
        }
        self.pinned = pinned;
        if !pinned && self.detached {
            self.place();
        }
        self.save_pin();
        self.leave_since = None;
        self.auto_close = (!pinned && !self.hovering).then(|| Instant::now() + Duration::from_secs(8));
        self.request_frame();
        self.schedule_wake();
    }

    fn collapse(&mut self) {
        if self.mode != Mode::Expanded {
            return;
        }
        self.mode = Mode::Idle;
        self.res.clear_layouts();
        self.set_pinned(false);
        self.leave_since = None;
        self.auto_close = None;
        self.hover_since = None;
        if self.keyboard {
            self.set_keyboard(false);
        }
        self.broadcast(SystemEvent::Page(None));
        self.broadcast(SystemEvent::Expanded(false));
        self.next_peek();
        self.request_frame();
        self.schedule_wake();
    }

    fn toggle(&mut self) {
        if self.mode == Mode::Expanded {
            self.collapse();
        } else {
            if self.user_hidden {
                self.user_hidden = false;
            }
            self.expand(None);
        }
    }

    fn refresh_desktop(&mut self, settings: bool) {
        // Reuse the foreground hook. Only resolve filenames while choosing
        // rules or matching a configured list. Never inspect window titles.
        let name = if settings || !self.cfg.general.private_apps.is_empty() {
            crate::modules::apps::process_exe_name(self.loc_pid)
        } else {
            None
        };
        let private = self.desktop.app_private;
        self.desktop.update_app(name, &self.cfg.general);
        if private != self.desktop.app_private || settings {
            self.filter_previews();
            self.request_frame();
        }
    }

    fn filter_previews(&mut self) {
        let hour = unsafe { GetLocalTime() }.wHour;
        let now = Instant::now();
        let allow = |p: &Peek| self.desktop.permits(&self.cfg.general, self.focus_mode, p.urgent, hour, now);
        self.peek_queue.retain(&allow);
        if self.fading_peek.as_ref().is_some_and(|p| !allow(p)) {
            self.fading_peek = None;
        }
        if self.peek.as_ref().is_some_and(|p| !allow(&p.peek)) {
            self.peek = None;
            if self.mode == Mode::Peek {
                self.next_peek();
            }
        }
    }

    fn push_peek(&mut self, p: Peek) {
        if self.user_hidden
            || self.fs_hidden
            || !self.desktop.permits(
                &self.cfg.general,
                self.focus_mode,
                p.urgent,
                unsafe { GetLocalTime() }.wHour,
                Instant::now(),
            )
        {
            return;
        }
        if self.mode == Mode::Expanded {
            return; // the user is already looking at the notch
        }
        if let (Some(k), Some(cur)) = (p.key, self.peek.as_mut()) {
            if cur.peek.key == Some(k) {
                cur.until = Instant::now() + p.duration;
                cur.peek = p;
                self.request_frame();
                self.schedule_wake();
                return;
            }
        }
        if let Some(k) = p.key {
            self.peek_queue.retain(|q| q.key != Some(k));
        }
        if p.instant {
            if let Some(cur) = self.peek.take() {
                self.peek_queue.push_front(cur.peek);
                self.peek_queue.truncate(4);
            }
        }
        if self.peek.is_some() {
            if self.peek_queue.len() >= 4 {
                self.peek_queue.pop_front();
            }
            self.peek_queue.push_back(p);
        } else {
            self.peek = Some(ActivePeek { until: Instant::now() + p.duration, peek: p });
            self.mode = Mode::Peek;
        }
        self.request_frame();
        self.schedule_wake();
    }

    fn next_peek(&mut self) {
        if self.mode == Mode::Expanded {
            return;
        }
        if !self.peek_queue.is_empty() {
            let hour = unsafe { GetLocalTime() }.wHour;
            let now = Instant::now();
            self.peek_queue.retain(|p| self.desktop.permits(&self.cfg.general, self.focus_mode, p.urgent, hour, now));
        }
        match self.peek_queue.pop_front() {
            Some(p) => {
                self.peek = Some(ActivePeek { until: Instant::now() + p.duration, peek: p });
                self.mode = Mode::Peek;
            }
            None => {
                self.fading_peek = self.peek.take().map(|p| p.peek);
                self.mode = Mode::Idle;
            }
        }
        self.request_frame();
    }

    fn set_hover(&mut self, on: bool) {
        if on == self.hovering {
            return;
        }
        self.hovering = on;
        let now = Instant::now();
        if on {
            self.hover_since = Some(now);
            self.leave_since = None;
            self.auto_close = None;
        } else {
            self.hover_since = None;
            self.leave_since = Some(now);
        }
        self.request_frame();
        self.schedule_wake();
    }

    fn set_keyboard(&mut self, on: bool) {
        if on == self.keyboard {
            return;
        }
        self.keyboard = on;
        self.high_surrogate = None;
        unsafe {
            let ex = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            if on {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex & !(WS_EX_NOACTIVATE.0 as isize));
                if !SetForegroundWindow(self.hwnd).as_bool() || GetForegroundWindow() != self.hwnd {
                    // Unlock foreground rights with a harmless synthetic key press.
                    let inputs = [key_input(VK_MENU, false), key_input(VK_MENU, true)];
                    SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
                    let _ = SetForegroundWindow(self.hwnd);
                }
                let _ = SetFocus(Some(self.hwnd));
            } else {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as isize);
            }
        }
        self.request_frame();
    }

    fn quit(&mut self) {
        self.broadcast(SystemEvent::Exiting);
        self.shutdown();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            // WM_DESTROY arrives while the app is still borrowed (re-entrant),
            // so its handler never runs; end the message loop here.
            PostQuitMessage(0);
        }
    }

    // -----------------------------------------------------------------------
    // Input
    // -----------------------------------------------------------------------

    fn top_offset(&self) -> f32 {
        if self.detached {
            return 8.0;
        }
        if self.cfg.appearance.floating {
            self.cfg.appearance.top_offset.clamp(0.0, 48.0)
        } else {
            0.0
        }
    }

    fn body_rect(&self) -> Rect {
        self.anim.bounds(self.win_w, self.win_h, self.top_offset())
    }

    fn target_body_rect(&self) -> Rect {
        let t = self.targets();
        let y_off = self.top_offset();
        Rect::new(self.win_w * 0.5 - t.w * 0.5, y_off, t.w, t.h)
    }

    /// The secondary activity bubble slides out from under the right edge.
    fn bubble_rect(&self) -> Rect {
        let s = self.cfg.appearance.notch_height;
        let b = self.body_rect();
        let k = self.anim.sec.value;
        let y_off = self.top_offset();
        Rect::new(b.right() - s + (s + 8.0) * k, b.y.min(y_off), s, s)
    }

    fn hover_zone(&self) -> Rect {
        let b = self.body_rect().union(&self.target_body_rect());
        let y_off = self.top_offset();
        let strip_w = self.cfg.appearance.notch_width;
        let strip = Rect::new(self.win_w * 0.5 - strip_w * 0.5, y_off, strip_w, 5.0);
        let b = Rect::new(b.x, y_off, b.w, (b.bottom() - y_off).max(0.0));
        let z = b.union(&strip);
        if self.anim.sec.value > 0.5 {
            z.union(&self.bubble_rect())
        } else {
            z
        }
    }

    fn on_mouse_move(&mut self, x: f32, y: f32) {
        let inside = self.hover_zone().contains(x, y) && !self.fs_hidden;
        if inside && !self.tracking {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut tme);
            }
            self.tracking = true;
        }
        self.set_hover(inside);
        let before = self.input.mouse;
        self.input.mouse = if inside { Some((x, y)) } else { None };
        // Premium can also track the pointer along the compact rim.
        if before != self.input.mouse
            && (self.mode != Mode::Idle
                || (self.cfg.appearance.material() == Material::Liquid
                    && self.glass_quality() == GlassQuality::Premium
                    && self.cfg.appearance.pointer_light
                    && !self.cfg.appearance.reduced_motion))
        {
            self.request_frame();
        }
    }

    fn on_click(&mut self, p: (f32, f32)) {
        let down = self.input.down.take();
        let inside = self.body_rect().union(&self.target_body_rect()).contains(p.0, p.1);
        match self.mode {
            Mode::Expanded => {
                if !inside {
                    if !self.pinned {
                        self.collapse();
                    }
                    return;
                }
                if let Some(d) = down {
                    self.input.click = Some((d, p));
                }
            }
            Mode::Peek => match self.peek.as_ref().and_then(|a| a.peek.focus) {
                Some(h) => {
                    sys::activate_window(h);
                    self.peek = None;
                    self.next_peek();
                }
                None => {
                    let page = self.peek.as_ref().and_then(|a| a.peek.page);
                    self.expand(page);
                }
            },
            Mode::Idle => {
                if self.anim.sec.value > 0.5 && self.bubble_rect().contains(p.0, p.1) {
                    let page = self.secondary.as_ref().and_then(|a| a.page);
                    self.expand(page);
                } else if inside || self.hover_zone().contains(p.0, p.1) {
                    self.user_hidden = false;
                    self.expand(None);
                }
            }
        }
        self.request_frame();
    }

    fn on_key(&mut self, k: Key) {
        if k == Key::Escape {
            self.set_keyboard(false);
            self.collapse();
            return;
        }
        let Some(i) = self.module_index(self.page) else { return };
        if !self.started[i] || !self.modules[i].wants_keyboard() {
            return;
        }
        let mut fx = Effects::default();
        {
            let mut cx =
                Cx { bus: &self.bus, cfg: &self.cfg, fx: &mut fx, hwnd: SendHwnd::new(self.hwnd), now: Instant::now() };
            self.costs[i].measure(|| self.modules[i].on_key(k, &mut cx));
        }
        fx.redraw = true;
        self.apply_effects(fx);
        self.schedule_wake();
    }

    fn on_hotkey(&mut self, a: Action) {
        match a {
            Action::Selection => {
                if self.page_available("ai") {
                    self.broadcast(SystemEvent::Command { verb: "selection-draft".into(), args: vec![] });
                }
            }
            Action::Pin => {
                self.user_hidden = false;
                if self.mode != Mode::Expanded {
                    self.expand(None);
                }
                self.set_pinned(!self.pinned);
            }
            Action::Toggle => {
                self.toggle();
                if self.mode == Mode::Expanded {
                    self.set_keyboard(true);
                }
            }
            Action::Ai => {
                if self.mode == Mode::Expanded && self.page == "ai" {
                    self.collapse();
                } else {
                    self.user_hidden = false;
                    self.expand(Some("ai"));
                    if self.page == "ai" {
                        self.set_keyboard(true);
                    }
                }
            }
            Action::Timer => self.expand(Some("timer")),
            Action::Clipboard => self.expand(Some("clipboard")),
            Action::PlayPause => self.broadcast(SystemEvent::Command { verb: "playpause".into(), args: vec![] }),
            Action::Dictate => {
                self.broadcast(SystemEvent::Command { verb: "dictate".into(), args: vec!["hotkey".into()] })
            }
            Action::Notes => {
                if self.mode == Mode::Expanded && self.page == "notes" {
                    self.collapse();
                } else {
                    self.user_hidden = false;
                    self.expand(Some("notes"));
                    if self.page == "notes" {
                        self.set_keyboard(true);
                    }
                }
            }
        }
    }

    pub fn widget_input(&mut self, hwnd: HWND, msg: u32, lp: LPARAM) -> Option<LRESULT> {
        let result = self.widgets.iter_mut().find(|w| w.matches(hwnd))?.mouse(msg, lp);
        if result.is_some() && msg != WM_NCHITTEST {
            self.request_frame();
        }
        result
    }
    pub fn close_widget(&mut self, hwnd: HWND) {
        self.widgets.retain(|w| !w.matches(hwnd));
        self.request_frame();
    }
    fn update_widgets(&mut self, now: Instant) -> Effects {
        let mut fx = Effects::default();
        let visible = !(self.fs_hidden || self.user_hidden || self.desktop.hidden(&self.cfg.general));
        let quality = self.glass_quality();
        let ap = &self.cfg.appearance;
        let low = self.cfg.general.lightweight
            || ap.reduced_motion
            || !self.cfg.media.visualizer
            || (self.cfg.general.battery_saver && self.saving);
        if let Some(i) = self.module_index("media") {
            let compact =
                visible && self.mode == Mode::Idle && self.activity.as_ref().is_some_and(|a| a.page == Some("media"));
            self.modules[i].music_window(visible && self.widgets.iter().any(|w| w.page == "media"), low, compact);
        }
        self.widgets.retain_mut(|w| {
            let Some((module, _)) =
                self.modules.iter_mut().zip(&self.started).find(|(m, active)| **active && m.id() == w.page)
            else {
                return false;
            };
            if w.page == "media" && visible {
                let skin = module.player_skin(now, ap.reduced_motion).unwrap_or_default();
                let blur = if ap.material() == Material::Liquid {
                    quality != GlassQuality::Lite
                } else {
                    ap.blur && !self.cfg.general.lightweight && !(self.cfg.general.battery_saver && self.saving)
                };
                let result = w.paint(&self.gfx, skin, blur, ap, |p, input, r| {
                    let mut ui = Ui {
                        desktop: &self.desktop,
                        p,
                        input,
                        fx: &mut fx,
                        glass_status: "",
                        glass_effects: (false, false),
                        cfg: &self.cfg,
                        bus: &self.bus,
                        costs: &self.costs,
                        now,
                        accent: skin.accent,
                        hot: false,
                        interactive: true,
                        display: self.display,
                        keyboard: false,
                    };
                    module.draw_widget(&mut ui, r);
                });
                match result {
                    Ok(moving) => fx.animate |= moving,
                    Err(e) => {
                        log!("widget unavailable: {e}");
                        return false;
                    }
                }
            }
            w.update(if visible && w.page != "media" { module.widget_text() } else { String::new() }, visible);
            true
        });
        fx
    }
    pub fn on_ipc(&mut self, args: Vec<String>) {
        let Some(verb) = args.first().map(|s| s.to_ascii_lowercase()) else {
            self.expand(None);
            return;
        };
        let rest: Vec<String> = args[1..].to_vec();
        if matches!(verb.as_str(), "pin" | "expand" | "open" | "show") {
            log!("ipc: {verb} {rest:?}");
        } else {
            log!("ipc: {verb}");
        }
        match verb.as_str() {
            "widget" => {
                if let Some(i) = crate::widgets::PAGES.iter().position(|p| rest.first().is_some_and(|s| s == p)) {
                    let page = crate::widgets::PAGES[i];
                    if let Some(pos) = self.widgets.iter().position(|w| w.page == page) {
                        self.widgets.remove(pos);
                    } else if self.page_available(page) {
                        match crate::widgets::Widget::open(i, self.scale, self.gfx.gpu.is_none()) {
                            Ok(w) => self.widgets.push(w),
                            Err(e) => log!("widget unavailable: {e}"),
                        }
                    }
                    self.request_frame();
                }
            }
            "welcome" => {
                self.expand(Some("settings"));
                self.broadcast(SystemEvent::Command { verb: "welcome".into(), args: vec![] });
                self.auto_close = None;
            }
            "toggle" => self.toggle(),
            "unpin" => {
                if self.pinned {
                    self.set_pinned(false)
                } else {
                    self.save_pin()
                }
            }
            "pin" | "expand" | "show" | "open" => {
                self.user_hidden = false;
                self.expand(rest.first().map(|p| leak_page(p)));
                if verb == "pin" {
                    self.set_pinned(true);
                }
            }
            "collapse" | "close" => self.collapse(),
            "ai" => self.on_hotkey(Action::Ai),
            "reload" => self.reload_config(),
            "notify" => {
                // Scriptable banner: dynamic-notch notify "Title" "Body"
                let title = rest.first().cloned().unwrap_or_else(|| "Notification".into());
                let body = rest.get(1..).map(|a| a.join(" ")).unwrap_or_default();
                self.push_peek(Peek::new(Icon::Bell, palette::BLUE, title.clone(), body.clone()).duration_ms(4500));
                if self.cfg.modules.notifications {
                    self.broadcast(SystemEvent::Command {
                        verb: "notifications".into(),
                        args: vec!["record".into(), "CLI".into(), title, body],
                    });
                }
            }
            "claude" => {
                self.push_peek(claude_peek(&rest));
                if self.cfg.modules.agents {
                    self.broadcast(SystemEvent::Command { verb: "claude-event".into(), args: rest.clone() });
                }
                if self.cfg.modules.notifications {
                    let ev_kind = rest.first().map(|s| s.trim().to_ascii_lowercase()).unwrap_or_default();
                    let proj = rest.get(1).map(|s| s.trim()).unwrap_or("");
                    let msg = rest.get(2).map(|s| s.trim()).unwrap_or("");
                    let hwnd = rest.get(3).and_then(|s| s.trim().parse::<isize>().ok()).unwrap_or(0);
                    let title = if matches!(ev_kind.as_str(), "notification" | "attention" | "permission") {
                        "Claude needs you"
                    } else {
                        "Claude finished"
                    };
                    let body = match (proj.is_empty(), msg.is_empty()) {
                        (false, false) => format!("{proj} · {msg}"),
                        _ => format!("{proj}{msg}"),
                    };
                    self.broadcast(SystemEvent::Command {
                        verb: "notifications".into(),
                        args: vec!["record".into(), "Claude".into(), title.into(), format!("hwnd:{hwnd}"), body],
                    });
                }
            }
            "agent" => {
                self.broadcast(SystemEvent::Command { verb: "agent".into(), args: rest.clone() });
                if self.cfg.modules.notifications {
                    let src = rest.first().cloned().unwrap_or_else(|| "Agent".into());
                    let title = rest
                        .get(2)
                        .cloned()
                        .unwrap_or_else(|| rest.get(1).cloned().unwrap_or_else(|| "Agent update".into()));
                    let detail = rest.get(3..).map(|s| s.join(" ")).unwrap_or_default();
                    self.broadcast(SystemEvent::Command {
                        verb: "notifications".into(),
                        args: vec!["record".into(), src, title, detail],
                    });
                }
            }
            "quit" | "exit" => self.quit(),
            _ => self.broadcast(SystemEvent::Command { verb, args: rest }),
        }
    }

    // -----------------------------------------------------------------------
    // Tray menu
    // -----------------------------------------------------------------------

    pub fn menu_state(&self) -> MenuState {
        MenuState {
            expanded: self.mode == Mode::Expanded,
            user_hidden: self.user_hidden,
            modules: self
                .modules
                .iter()
                .map(|m| (m.title().to_string(), self.cfg.modules.is_enabled(m.id())))
                .collect(),
            monitor_count: monitors().len(),
            monitor: self.cfg.general.monitor.clone(),
            autostart: self.cfg.general.start_with_windows,
            material: self.cfg.appearance.material(),
            hover: self.cfg.general.expand_on_hover,
            hide_fullscreen: self.cfg.general.hide_in_fullscreen,
        }
    }

    pub fn on_menu(&mut self, cmd: u32) {
        let b = |v: bool| if v { "true".to_string() } else { "false".to_string() };
        match cmd {
            tray::CMD_TOGGLE => self.toggle(),
            tray::CMD_AI => self.on_hotkey(Action::Ai),
            tray::CMD_TIMER => self.expand(Some("timer")),
            tray::CMD_HIDE => {
                self.user_hidden = !self.user_hidden;
                if self.user_hidden {
                    self.collapse();
                    self.peek = None;
                    self.peek_queue.clear();
                    self.mode = Mode::Idle;
                }
                self.sync_modules();
            }
            tray::CMD_MON_PRIMARY => config::set_value("general", "monitor", "\"primary\""),
            tray::CMD_MON_ACTIVE => config::set_value("general", "monitor", "\"active\""),
            c if (tray::CMD_MON_BASE..tray::CMD_MON_BASE + 16).contains(&c) => {
                config::set_value("general", "monitor", &format!("\"{}\"", c - tray::CMD_MON_BASE + 1))
            }
            c if (tray::CMD_MODULE_BASE..tray::CMD_MODULE_BASE + 32).contains(&c) => {
                let i = (c - tray::CMD_MODULE_BASE) as usize;
                if let Some(m) = self.modules.get(i) {
                    let id = m.id();
                    let on = !self.cfg.modules.is_enabled(id);
                    config::set_value("modules", id, &b(on));
                }
            }
            tray::CMD_AUTOSTART => {
                config::set_value("general", "start_with_windows", &b(!self.cfg.general.start_with_windows))
            }
            id if (tray::CMD_SURFACE..tray::CMD_SURFACE + config::Material::OPTIONS.len() as u32).contains(&id) => {
                let material = config::Material::OPTIONS[(id - tray::CMD_SURFACE) as usize].0;
                config::set_values(&self.cfg.appearance.material_changes(material));
                self.reload_config();
            }
            tray::CMD_HOVER => config::set_value("general", "expand_on_hover", &b(!self.cfg.general.expand_on_hover)),
            tray::CMD_FULLSCREEN => {
                config::set_value("general", "hide_in_fullscreen", &b(!self.cfg.general.hide_in_fullscreen))
            }
            tray::CMD_EDIT_CONFIG => {
                let path = config::config_path();
                if !path.exists() {
                    let _ = std::fs::write(&path, config::DEFAULT_TEMPLATE);
                }
                sys::shell_open(&path.to_string_lossy());
            }
            tray::CMD_OPEN_FOLDER => sys::shell_open(&crate::util::app_dir().to_string_lossy()),
            tray::CMD_RELOAD => self.reload_config(),
            tray::CMD_QUIT => self.quit(),
            _ => {}
        }
    }

    fn refresh_wallpaper(&mut self) {
        self.wallpaper = None;
        if !self.cfg.general.wallpaper {
            return;
        }
        let bus = self.bus.clone();
        modules::background(move || {
            use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
            let Ok(base) = std::env::var("APPDATA") else { return };
            let path = std::path::Path::new(&base).join(r"Microsoft\Windows\Themes\TranscodedWallpaper");
            if !std::fs::metadata(&path).is_ok_and(|m| m.len() <= 16 * 1024 * 1024) {
                return;
            }
            let Ok(data) = std::fs::read(path) else { return };
            unsafe {
                if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
                    return;
                }
                let accent = gfx::image::decode(&data, 64).and_then(|v| v.accent);
                CoUninitialize();
                if let Some(color) = accent {
                    bus.to_module("settings", color);
                }
            }
        });
    }
    fn reload_config(&mut self) {
        match config::load() {
            LoadResult::Ok(c) => {
                let autostart_changed = c.general.start_with_windows != self.cfg.general.start_with_windows;
                let change = c.general.wallpaper != self.cfg.general.wallpaper;
                self.cfg = c;
                if change {
                    self.refresh_wallpaper();
                }
                self.refresh_desktop(self.page == "settings" && self.mode == Mode::Expanded);
                self.filter_previews();
                self.gpu_failed = false;
                self.preview = None;
                self.sync_renderer(false);
                if autostart_changed {
                    sys::set_autostart(self.cfg.general.start_with_windows);
                }
                self.register_hotkeys();
                self.sync_modules();
                self.place();
                self.broadcast(SystemEvent::ConfigReloaded);
                log!("config reloaded");
            }
            LoadResult::Invalid(e) => {
                log!("config error: {e}");
                let msg = crate::util::one_line(&e);
                self.push_peek(
                    Peek::new(Icon::Settings, palette::ORANGE, "Settings file has an error", msg)
                        .duration_ms(6000)
                        .key("config")
                        .urgent(),
                );
            }
        }
    }

    fn register_hotkeys(&mut self) {
        if crate::window::isolated() {
            return;
        }
        let mut keys = self.cfg.hotkeys.clone();
        let enabled = |id| self.cfg.modules.is_enabled(id) && (!self.cfg.general.ultra_light || config::essential(id));
        if !enabled("ai") {
            keys.ai.clear();
            keys.selection.clear();
        }
        if !enabled("voice") {
            keys.dictate.clear();
        }
        if !enabled("notes") {
            keys.notes.clear();
        }
        if !enabled("clipboard") {
            keys.clipboard.clear();
        }
        if !enabled("timer") {
            keys.timer.clear();
        }
        if !enabled("media") {
            keys.play_pause.clear();
        }
        let (ok, errors) = hotkeys::register_all(self.hwnd, &keys);
        self.hotkeys = ok;
        self.dictate_vk = hotkeys::parse(&keys.dictate).map_or(0, |(_, vk)| vk as u16);
        if !errors.is_empty() {
            log!("hotkey problems: {errors:?}");
            self.push_peek(
                Peek::new(Icon::Settings, palette::ORANGE, "Hotkey unavailable", errors.join(", "))
                    .duration_ms(5000)
                    .key("hotkeys")
                    .urgent(),
            );
        }
    }

    // -----------------------------------------------------------------------
    // Placement (multi-monitor + per-monitor DPI)
    // -----------------------------------------------------------------------

    fn place(&mut self) {
        if self.drag_anchor.take().is_some() {
            unsafe {
                if GetCapture() == self.hwnd {
                    let _ = ReleaseCapture();
                }
            }
        }
        self.detached = false;
        let mon = self.pick_monitor();
        unsafe {
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if !GetMonitorInfoW(mon, &mut mi).as_bool() {
                return;
            }
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let requested = dx as f32 / 96.0 * self.cfg.appearance.scale;
            let win_w = self.cfg.appearance.expanded_width + 2.0 * MARGIN;
            let win_h = WIN_H;
            let work = mi.rcWork;
            let width = (work.right - work.left).max(1);
            let height = (work.bottom - work.top).max(1);
            let scale = requested.min(width as f32 / win_w).min(height as f32 / win_h);
            let wpx = (win_w * scale).ceil() as i32;
            let hpx = (win_h * scale).ceil() as i32;
            let m = mi.rcMonitor;
            let top = if mi.rcWork.top > m.top { mi.rcWork.top } else { m.top };
            let screens = monitors();
            let index = screens.iter().position(|&h| h == mon).unwrap_or(0) + 1;
            self.display = (index, screens.len().max(1));
            let offset = self.cfg.general.monitor_offsets.get(&index.to_string()).copied().unwrap_or_default();
            let x = (work.left + (width - wpx) / 2 + (offset.clamp(-10000.0, 10000.0) * scale).round() as i32)
                .clamp(work.left, (work.right - wpx).max(work.left));
            let geom = (x, top, wpx, hpx);
            self.monitor = mon;
            if geom != self.win_px || (scale - self.scale).abs() > 0.001 {
                self.scale = scale;
                self.win_w = win_w;
                self.win_h = win_h;
                self.win_px = geom;
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, top, wpx, hpx, SWP_NOACTIVATE);
                self.region = None;
                self.region_anim = None;
            }
        }
        self.check_fullscreen();
        self.request_frame();
    }

    fn pick_monitor(&self) -> HMONITOR {
        let primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
        match self.cfg.general.monitor.trim() {
            "active" => unsafe {
                let fg = GetForegroundWindow();
                if fg.is_invalid() || fg == self.hwnd {
                    if self.monitor.is_invalid() {
                        primary
                    } else {
                        self.monitor
                    }
                } else {
                    MonitorFromWindow(fg, MONITOR_DEFAULTTOPRIMARY)
                }
            },
            s => match s.parse::<usize>() {
                Ok(n) if n >= 1 => monitors().get(n - 1).copied().unwrap_or(primary),
                _ => primary,
            },
        }
    }

    fn on_foreground_changed(&mut self) {
        unsafe {
            let fg = GetForegroundWindow();
            // Re-hook location changes for the foreground process only, so a
            // window becoming fullscreen (F11, videos) is noticed without
            // listening to every window in the system.
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            if pid != self.loc_pid && pid != std::process::id() {
                if let Some(h) = self.loc_hook.take() {
                    let _ = UnhookWinEvent(h);
                }
                let h = SetWinEventHook(
                    EVENT_OBJECT_LOCATIONCHANGE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    None,
                    Some(win_event_cb),
                    pid,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                if !h.is_invalid() {
                    self.loc_hook = Some(h);
                }
                self.loc_pid = pid;
                self.refresh_desktop(self.page == "settings" && self.mode == Mode::Expanded);
            }
        }
        if self.cfg.general.monitor == "active" {
            let m = self.pick_monitor();
            if m != self.monitor {
                self.place();
                return;
            }
        }
        self.check_fullscreen();
        if !self.fs_hidden {
            unsafe {
                let _ =
                    SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }

    fn check_fullscreen(&mut self) {
        let hide = self.cfg.general.hide_in_fullscreen && unsafe { is_fullscreen_on(self.monitor, self.hwnd) };
        if hide != self.fs_hidden {
            self.fs_hidden = hide;
            self.sync_modules();
            if !self.pinned && hide {
                self.collapse();
            }
            log!("fullscreen hidden = {hide}");
            self.request_frame();
        }
    }

    // -----------------------------------------------------------------------
    // Frame
    // -----------------------------------------------------------------------

    fn request_frame(&mut self) {
        // Time spent asleep is not part of the new animation.
        if !self.pacer.is_active() {
            self.last_frame = Instant::now();
        }
        self.dirty = true;
        self.pacer.start();
    }

    // Keep the page's natural layout throughout collapse, including the last
    // few frames that paint it after the target has switched back to idle.
    fn expanded_height(&self) -> f32 {
        let content_w = self.cfg.appearance.expanded_width - 2.0 * PAD;
        let content_h = if self.page == "all" {
            218.0
        } else if self.page == HOME {
            let tiles = (0..self.modules.len())
                .filter(|&i| self.started[i] && self.modules[i].card() == Some(CardSize::Small))
                .count();
            if tiles >= HOME_TILES {
                HOME_HEIGHT_TALL
            } else {
                HOME_HEIGHT
            }
        } else {
            self.module_index(self.page)
                .map(|i| self.modules[i].page_height(content_w))
                .unwrap_or(HOME_HEIGHT)
                .clamp(60.0, WIN_H - MARGIN - HEADER_H - BOTTOM_PAD)
        };
        HEADER_H + content_h + BOTTOM_PAD
    }

    fn targets(&self) -> Targets {
        let ap = &self.cfg.appearance;
        let base_w = ap.notch_width;
        let base_h = ap.notch_height;
        let mut t = Targets {
            w: base_w,
            h: base_h,
            r: (base_h * 0.36).min(13.0),
            ear: (base_h * 0.22).clamp(4.0, 8.0),
            glass: 0.0,
            compact: false,
            peek: false,
            exp: false,
            shown: !(self.user_hidden || self.fs_hidden),
            sec: false,
        };
        match self.mode {
            Mode::Expanded => {
                t.w = ap.expanded_width;
                t.h = self.expanded_height();
                t.r = 34.0;
                t.ear = 12.0;
                t.glass = 1.0;
                t.exp = true;
            }
            Mode::Peek => {
                t.w = (base_w + 150.0).max(360.0).min(ap.expanded_width);
                t.h = base_h + 46.0;
                t.r = 26.0;
                t.ear = 10.0;
                t.glass = 0.55;
                t.peek = true;
            }
            Mode::Idle => {
                if let Some(a) = &self.activity {
                    t.w = base_w + 2.0 * a.wing * base_h;
                    t.compact = true;
                    // Keep fully opaque compact islands free of backdrop resources.
                    if ap.collapsed_opacity < 1. && matches!(a.right, Slot::Bars { .. }) {
                        t.glass = 1.;
                    }
                    t.sec = self.secondary.is_some() && t.shown;
                } else {
                    match self.cfg.general.idle_style.as_str() {
                        "pill" if !self.hovering => {
                            t.w = base_w * 0.55;
                            t.h = 7.0;
                            t.r = 3.5;
                            t.ear = 3.0;
                        }
                        "hidden" if !self.hovering => t.shown = false,
                        _ => {}
                    }
                }
                if self.hovering && !self.user_hidden {
                    t.w += 14.0;
                    t.h += 4.0;
                    t.r += 1.5;
                }
            }
        }
        match self.cfg.general.shape.as_str() {
            "Pill" => {
                t.r = (t.h.min(t.w) * 0.5).min(36.0);
                t.ear = 0.0;
            }
            "Square" => {
                t.r = 8.0;
                t.ear = 0.0;
            }
            "Slim" if self.mode == Mode::Idle && !t.compact && !self.hovering => {
                t.h = 6.0;
                t.r = 3.0;
                t.ear = 0.0;
            }
            _ => {}
        }
        if self.top_offset() > 0.0 {
            t.ear = 0.0;
        }
        t
    }

    fn retarget(&mut self) {
        let t = self.targets();
        let ap = &self.cfg.appearance;
        let speed = ap.animation_speed;
        let bounce = ap.bounce;
        let a = &mut self.anim;
        a.target_shape(&t, speed, bounce);
        a.sec.set_params(0.45 / speed, 1.0 - 0.6 * bounce);
        a.sec.set_target(if t.sec { 1.0 } else { 0.0 });
        let fade = |s: &mut Spring, on: bool, delay: f32| {
            if on {
                s.set_params(0.24 / speed, 1.0);
                s.set_target_delayed(1.0, delay / speed);
            } else {
                s.set_params(0.12 / speed, 1.0);
                s.set_target(0.0);
            }
        };
        fade(&mut a.compact, t.compact, 0.05);
        fade(&mut a.peek, t.peek, 0.08);
        fade(&mut a.exp, t.exp, 0.09);
        // Keep the native effect attached across a banner → page handoff.
        // The two content fades deliberately have different start times.
        a.backdrop.set_params(0.27 / speed, 1.);
        a.backdrop.set_target(if t.exp || t.peek { 1. } else { 0. });
        a.page_entry.set_params(0.19 / speed, 1.);
        a.page_entry.set_target(1.);
        // No invisible entrance animation on a hidden startup. Once fully
        // concealed, finish the remaining geometry and opacity springs too.
        if ap.reduced_motion || (!t.shown && a.shown.value == 0.) {
            for s in [&mut a.w, &mut a.h, &mut a.r, &mut a.ear, &mut a.glass, &mut a.shown, &mut a.sec] {
                s.snap(s.target);
            }
            a.compact.snap(u8::from(t.compact) as f32);
            a.peek.snap(u8::from(t.peek) as f32);
            a.exp.snap(u8::from(t.exp) as f32);
            a.backdrop.snap(a.backdrop.target);
            a.page_entry.snap(1.);
        }
    }

    fn frame(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().min(1.0 / 20.0);
        self.last_frame = now;
        self.dirty = false;
        self.trim_at = None;
        let shown = !(self.user_hidden || self.fs_hidden || self.desktop.hidden(&self.cfg.general))
            && self.mode != Mode::Expanded;
        if PEEKS_SHOWN.swap(shown, Ordering::Relaxed) != shown {
            self.broadcast(SystemEvent::PeeksShown(shown));
        }
        self.process_timeouts(now);
        self.refresh_activity();
        // Retain a warm device across rapid reversals. Only a fully hidden
        // Adaptive island can release it, after the normal idle trim delay.
        if self.gfx.gpu.is_none() && !self.gpu_failed && !self.cfg.software_renderer() && !self.can_park() {
            self.sync_renderer(false);
        }
        let widget_fx = self.update_widgets(now);
        let widget_moving = widget_fx.animate;
        self.apply_effects(widget_fx);
        self.retarget();
        let moving = self.anim.step(dt);
        if self.anim.peek.value <= 0.003
            || self.peek.is_some()
            || self.fs_hidden
            || self.user_hidden
            || self.desktop.hidden(&self.cfg.general)
        {
            self.fading_peek = None;
        }
        let liquid = self.cfg.appearance.material() == Material::Liquid;
        let economy = self.cfg.general.lightweight
            || (self.cfg.general.battery_saver && self.saving)
            || (liquid && (self.glass_quality() != GlassQuality::Premium || self.on_battery));
        let interaction = liquid
            && self.mode == Mode::Expanded
            && self.input.mouse.is_some()
            && !self.cfg.appearance.reduced_motion
            && self.glass_quality() != GlassQuality::Lite;
        self.pacer.limit(if economy && !moving && !interaction {
            30
        } else if economy {
            60
        } else {
            120
        });
        let hidden = (self.fs_hidden || self.user_hidden) && self.anim.shown.value <= 0.001;
        // Keep the full window geometry for hit testing but only allocate
        // the visible rows of each swap-chain buffer once collapsed.
        let (width, height) = if hidden {
            (1, 1)
        } else if !moving && self.mode == Mode::Idle && self.anim.shown.value == 0. {
            // Keep only the activation strip and its offset when parked.
            (self.win_px.2, ((self.top_offset() + 5.) * self.scale).ceil() as i32)
        } else if self.mode != Mode::Expanded && self.anim.exp.value < 0.001 && self.body_rect().bottom() <= 128. {
            (self.win_px.2, ((132. * self.scale).ceil() as i32).min(self.win_px.3))
        } else {
            (self.win_px.2, self.win_px.3)
        };
        if let Err(e) = self.host.resize(width.max(1), height.max(1)) {
            log!("surface resize failed: {e}");
        }
        let fx = if hidden {
            self.host.set_backdrop(Rect::default(), 0., 0., false, crate::host::Backdrop::Frosted, Default::default());
            self.host.visualizer(None);
            Effects::default()
        } else {
            self.render(now)
        };
        let stats_visible = fx.stats_visible && !self.fs_hidden && self.mode == Mode::Expanded && self.page == HOME;
        if let Some(i) = self.module_index("stats") {
            if self.started[i] {
                self.modules[i].set_card_visible(stats_visible, &self.bus, self.cfg.general.lightweight);
            }
        }
        if self.preview != fx.glass_preview {
            self.preview = fx.glass_preview;
            self.request_frame();
        }
        let animate = fx.animate || widget_moving;
        self.apply_effects(fx);
        self.update_region(!moving);
        self.input.click = None;
        self.input.right_click = None;
        self.input.wheel = 0.0;
        if self.debug {
            let st = &mut self.stats;
            st.0.get_or_insert(now);
            if moving {
                st.1 += 1;
            } else if animate {
                st.2 += 1;
            } else if self.dirty {
                st.3 += 1;
            }
        }
        if !moving && !animate && !self.dirty {
            if let (true, Some(t0)) = (self.debug, self.stats.0) {
                let (_, a, b, c) = self.stats;
                log!(
                    "burst: {} frames in {} ms (spring {a}, animate {b}, dirty {c}) mode {:?}",
                    a + b + c + 1,
                    t0.elapsed().as_millis(),
                    self.mode
                );
                self.stats = (None, 0, 0, 0);
            }
            self.pacer.stop();
            // Release GPU scratch memory once nothing has been drawn for a
            // while. Doing it after every burst would rebuild the glyph and
            // image caches on each once-a-second update (stats, timer, media).
            self.trim_at = Some(now + TRIM_DELAY);
        }
        if !self.shown_once {
            self.shown_once = true;
        }
        self.schedule_wake();
    }

    fn update_region(&mut self, settled: bool) {
        let y_off = self.top_offset();
        let floating = y_off > 0.0;
        let ear = if floating { 0.0 } else { self.anim.ear.target.max(self.anim.ear.value) };
        let t = self.targets();
        let shown = t.shown;
        let bubble = if t.sec { self.cfg.appearance.notch_height + 8.0 + ear } else { 0.0 };
        let tb = Rect::new(self.win_w * 0.5 - t.w * 0.5 - ear, y_off, t.w + 2.0 * ear + bubble, t.h);
        let cur = self.body_rect();
        let mut cb = Rect::new(cur.x - ear, y_off, cur.w + 2.0 * ear, (cur.bottom() - y_off).max(0.0));
        if self.anim.sec.value > 0.01 {
            cb = cb.union(&self.bubble_rect().expand(ear));
        }
        let strip_w = self.cfg.appearance.notch_width;
        let strip = Rect::new(self.win_w * 0.5 - strip_w * 0.5, y_off, strip_w, 5.0);
        let want = if self.fs_hidden || (self.user_hidden && settled) {
            None
        } else if settled {
            self.region_anim = None;
            Some(if shown { tb.union(&strip) } else { strip })
        } else {
            let mut r = tb.expand(16.0).union(&cb).union(&strip);
            if let Some(prev) = self.region_anim {
                r = r.union(&prev);
            }
            self.region_anim = Some(r);
            Some(r)
        };
        let s = self.scale;
        let px = match want {
            Some(r) => {
                let top_px = if floating { ((r.y.max(y_off)) * s).floor().max(1.0) as i32 } else { 0 };
                (
                    (r.x * s).floor().max(0.0) as i32,
                    top_px,
                    (r.right() * s).ceil() as i32,
                    ((r.bottom() * s).ceil() as i32).min(self.win_px.3),
                )
            }
            None => (0, 0, 0, 0),
        };
        if self.region != Some(px) {
            self.region = Some(px);
            unsafe {
                let rgn = CreateRectRgn(px.0, px.1, px.2, px.3);
                SetWindowRgn(self.hwnd, Some(rgn), false);
            }
        }
    }

    fn render(&mut self, now: Instant) -> Effects {
        let mut fx = Effects::default();
        let (dc, off) = match self.host.begin_draw() {
            Ok(v) => v,
            Err(e) => {
                log!("BeginDraw failed: {e} — recreating devices");
                self.recover_device();
                return fx;
            }
        };
        let body = self.body_rect();
        let scale = self.scale;
        let mut ap = self.cfg.appearance.clone();
        let liquid = ap.material() == Material::Liquid;
        let quality = self.glass_quality();
        if (self.input.down.is_some() || self.input.click.is_some())
            && self.mode == Mode::Expanded
            && self.page == "settings"
        {
            if let Some(v) = self.preview {
                ap.glass_blur = v.blur;
                ap.expanded_opacity = v.opacity;
                ap.reflections = v.reflections;
            }
        }
        if self.cfg.general.auto_theme {
            ap.theme = if (7..19).contains(&unsafe { GetLocalTime() }.wHour) { "frosted" } else { "midnight" }.into();
        }
        if self.cfg.general.lightweight || (self.cfg.general.battery_saver && self.saving) {
            ap.shadow = false;
            ap.glow = false;
            if !liquid {
                ap.blur = false;
            }
        }
        ap.blur &= self.gfx.gpu.is_some() && (!liquid || quality != GlassQuality::Lite);
        let floating = self.top_offset() > 0.0;
        let a_glass = self.anim.glass.value;
        let media_active = (liquid && body.h > 0.25)
            || (self.mode == Mode::Expanded && self.page == "media")
            || (self.mode == Mode::Idle
                && self.activity.as_ref().is_some_and(|a| matches!(a.right, Slot::Bars { .. })));
        let skin = if media_active {
            self.module_index("media")
                .filter(|&i| self.started[i])
                .and_then(|i| self.modules[i].player_skin(now, ap.reduced_motion))
        } else {
            None
        };
        if skin.is_some_and(|s| s.blend < 1.) {
            fx.animate = true;
        }
        let a_r = self.anim.r.value.max(0.).min(body.h * 0.5).min(body.w * 0.5);
        // Clip, tint and edge lighting use the same reveal, including reversals.
        let live = if !ap.blur {
            0.
        } else if liquid {
            quality.live_amount(self.anim.backdrop.value)
        } else {
            a_glass.clamp(0., 1.)
        };
        let bp = Rect::new(body.x * scale, body.y * scale, body.w * scale, body.h * scale);
        let (light, moving) = self.light.sample(
            now,
            body,
            self.input.mouse,
            liquid
                && live > 0.01
                && !ap.reduced_motion
                && ((ap.pointer_light && ap.reflections > 0.) || ap.magnetic_controls),
        );
        fx.animate |= moving;
        let glint = if ap.pointer_light { light } else { Default::default() };
        let ready = self.host.set_backdrop(
            bp,
            a_r * scale,
            live * self.anim.shown.value.clamp(0., 1.),
            floating,
            crate::host::Backdrop::for_surface(&ap),
            glint.edge(body, ap.reflections),
        );
        let live = if ready { live } else { 0. };
        let glass_effects = self.host.glass_effects();
        let glass_status = if !liquid {
            "Choose a profile to switch to Liquid Glass."
        } else if self.cfg.glass_quality() == GlassQuality::Lite {
            "Software tint keeps the GPU off."
        } else if quality == GlassQuality::Lite {
            "Power saver is using the Lite finish."
        } else if !ready {
            "Live blur unavailable. Using a darker tint."
        } else if quality != self.cfg.glass_quality() {
            "On battery, Premium uses Adaptive glass."
        } else if quality == GlassQuality::Adaptive {
            "Live when open. Releases blur when collapsed."
        } else {
            "Live in both compact and expanded views."
        };
        let a_ear = self.anim.ear.value;
        let a_compact = self.anim.compact.value * crate::anim::smoothstep(0.55, 1., body.h / ap.notch_height);
        let a_peek = self.anim.peek.value;
        let banner = self.peek.as_ref().map(|active| &active.peek).or(self.fading_peek.as_ref());
        let a_exp = self.anim.exp.value;
        let target_h = if a_exp > 0.003 { self.expanded_height() } else { 0. };
        let bubble = self.bubble_rect();
        let secondary = self.secondary.clone();
        let hover_top = self.top_offset();
        let mut bars: Option<(Rect, Color, bool)> = None;
        {
            let mut p = Painter::new(dc.clone(), &self.gfx, &mut self.res, scale, off.x as f32, off.y as f32);
            if ready {
                p.magnet = light;
            }
            p.clear();
            // A fully transparent layered pixel does not receive hover input.
            // Retain the existing 5 DIP activation strip in hidden idle style.
            if self.gfx.gpu.is_none() && !self.fs_hidden && !self.user_hidden && self.mode == Mode::Idle && body.h < 5.
            {
                p.fill_rect(
                    Rect::new((self.win_w - ap.notch_width) * 0.5, hover_top, ap.notch_width, 5.),
                    Color::black(1. / 255.),
                );
            }
            if body.h > 0.25 {
                // shadow
                if ap.shadow && a_glass > 0.01 {
                    let sr = if floating {
                        body
                    } else {
                        // extend above the window so only the sides/bottom show
                        Rect::new(body.x, body.y - 60.0, body.w, body.h + 60.0)
                    };
                    p.shadow(sr, a_r, 0.5 * a_glass);
                }
                // secondary activity bubble (drawn first; the main body covers it while sliding out)
                let sec_v = self.anim.sec.value;
                if sec_v > 0.01 {
                    if let Some(sa) = secondary {
                        let br = bubble;
                        let sec_col = palette::theme_bg(&ap.theme, if liquid { 0.88 } else { ap.collapsed_opacity });
                        if floating {
                            p.fill_rounded(br, br.w * 0.5, sec_col);
                        } else if let Some(g) = gfx::notch_path(&p, br, br.w * 0.5, a_ear.min(6.0)) {
                            p.fill_geometry(&g, sec_col);
                        }
                        if liquid {
                            p.liquid_rim(br, br.w * 0.5, floating, self.accent, ap.reflections, Default::default());
                        }
                        let input = self.input.clone();
                        let mut ui = Ui {
                            desktop: &self.desktop,
                            costs: &self.costs,
                            glass_status,
                            glass_effects,
                            display: self.display,
                            p: &mut p,
                            input: &input,
                            fx: &mut fx,
                            cfg: &self.cfg,
                            bus: &self.bus,
                            now,
                            accent: self.accent,
                            hot: false,
                            keyboard: false,
                            interactive: false,
                        };
                        ui.p.alpha = sec_v.clamp(0.0, 1.0);
                        let slot = br.inset(5.0);
                        let mut no_bars = None;
                        draw_slot(&mut ui, &sa.left, slot, slot, true, &mut no_bars);
                        ui.p.alpha = 1.0;
                    }
                }
                // Desktop text underneath an unblurred panel competes with its labels.
                let opaque = if ap.blur { ap.expanded_opacity } else { 1.0 };
                let bg_alpha = lerp(ap.collapsed_opacity, opaque, a_glass);
                let mut tint = skin.map_or_else(|| palette::theme_bg(&ap.theme, 1.), |s| s.tint);
                if let Some(peek) = banner {
                    tint = tint.lerp(peek.accent, a_peek * 0.42);
                }
                let bg_color = if liquid {
                    gfx::liquid_surface(tint, lerp(ap.collapsed_opacity, ap.expanded_opacity, a_exp), live)
                } else if let Some(s) = skin {
                    s.surface(ap.blur, ap.expanded_opacity).with_a(if ap.blur {
                        lerp(ap.collapsed_opacity, s.surface(true, ap.expanded_opacity).a, a_exp)
                    } else {
                        1.
                    })
                } else {
                    palette::theme_bg(&ap.theme, bg_alpha)
                };
                if floating {
                    p.fill_rounded(body, a_r, bg_color);
                } else if let Some(g) = gfx::notch_path(&p, body, a_r, a_ear) {
                    p.fill_geometry(&g, bg_color);
                }
                if liquid {
                    p.liquid_rim(body, a_r, floating, tint, ap.reflections, glint);
                } else if let Some(s) = skin {
                    s.rim(&p, body, a_r, floating, a_exp.max(a_compact * 0.55));
                }
                if skin.is_none() {
                    if let Some(color) = Color::parse(&self.cfg.general.gradient) {
                        p.tint(body, a_r, self.accent.with_a(0.21), color.with_a(0.18));
                    } else if let Some(color) = self.wallpaper {
                        p.tint(body, a_r, color.with_a(0.20), color.with_a(0.035));
                    }
                }
                let accent = skin.map_or(self.accent, |s| s.accent);
                if self.cfg.general.border {
                    p.stroke_rounded(body.inset(0.5), a_r, 1.0, accent.with_a(0.55));
                }
                if ap.glow && ap.glow_opacity > 0.005 {
                    p.stroke_rounded(body.inset(0.75), a_r, 1.5, accent.with_a(ap.glow_opacity));
                }

                p.push_clip(body);
                let input = self.input.clone();
                let mut ui = Ui {
                    desktop: &self.desktop,
                    costs: &self.costs,
                    glass_status,
                    glass_effects,
                    display: self.display,
                    p: &mut p,
                    input: &input,
                    fx: &mut fx,
                    cfg: &self.cfg,
                    bus: &self.bus,
                    now,
                    accent,
                    hot: false,
                    keyboard: self.keyboard,
                    interactive: false,
                };

                // compact live activity / idle indicators
                if a_compact > 0.003 || self.mode == Mode::Idle {
                    ui.p.alpha = if self.activity.is_some() { a_compact } else { 1.0 - a_peek.max(a_exp) };
                    draw_compact(&mut ui, body, self.activity.as_ref(), &self.indicators, ap.notch_height, &mut bars);
                }
                // peek banner
                if a_peek > 0.003 {
                    if let Some(pk) = banner {
                        let w = (ap.notch_width + 150.).max(360.).min(ap.expanded_width);
                        let h = ap.notch_height + 46.;
                        let fit = (body.w / w).min(body.h / h).clamp(0., 1.);
                        ui.p.alpha = a_peek * crate::anim::smoothstep(0.65, 0.97, fit);
                        let s = (0.92 + 0.08 * a_peek).min(fit);
                        ui.p.set_local(s, body.cx(), body.y, 0.0, 0.0);
                        ui.interactive = self.mode == Mode::Peek && a_peek > 0.9;
                        if ui.p.alpha > 0.003 {
                            draw_peek(&mut ui, Rect::new(body.cx() - w * 0.5, body.y, w, h), pk);
                        }
                        ui.p.reset_local();
                    }
                }
                // Fit the outgoing and incoming page inside the *visible*
                // glass. Do not reflow controls against a rapidly shrinking rect.
                let tw = ap.expanded_width;
                let (s, opacity) = page_transition(body, tw, target_h, a_exp);
                let switching = self.mode == Mode::Expanded && self.anim.page_entry.value < 1. && a_exp > 0.97;
                if opacity > 0.003 || switching {
                    ui.p.alpha = if switching { a_exp } else { opacity };
                    if !switching {
                        ui.p.set_local(s, body.cx(), body.y, 0.0, 0.0);
                    }
                    ui.interactive = a_exp > 0.97
                        && self.mode == Mode::Expanded
                        && (body.w - ap.expanded_width).abs() < 2.0
                        && (body.h - target_h).abs() < 2.0;
                    let full = Rect::new(body.cx() - tw * 0.5, body.y, tw, target_h);
                    draw_expanded(
                        &mut ui,
                        PageLayout { full, scale: s, opacity, entry: self.anim.page_entry.value },
                        &mut self.modules,
                        &self.started,
                        self.page,
                        &self.indicators,
                        self.pinned,
                    );
                    ui.p.reset_local();
                }
                ui.p.alpha = 1.0;
                p.pop_clip();
            }
        }

        if let Err(e) = self.host.end_draw() {
            log!("EndDraw failed: {e}");
            self.recover_device();
        }
        self.res.end_frame();

        // compositor-driven visualizer
        let show_bars =
            self.cfg.media.visualizer && !ap.reduced_motion && !self.cfg.general.lightweight && self.mode == Mode::Idle;
        match bars {
            Some((r, c, playing)) if show_bars && a_compact > 0.01 => {
                let s = self.scale;
                let pr = Rect::new(r.x * s, r.y * s, r.w * s, r.h * s);
                self.host.visualizer(Some((pr, c, a_compact * self.anim.shown.value, playing)));
            }
            _ => self.host.visualizer(None),
        }

        if self.mode == Mode::Expanded && self.page == HOME && !self.fs_hidden {
            let st = unsafe { GetLocalTime() };
            self.clock_min = st.wMinute;
        }
        fx
    }

    fn glass_quality(&self) -> GlassQuality {
        self.cfg
            .glass_quality()
            .powered(self.cfg.general.battery_saver && self.on_battery, self.cfg.general.battery_saver && self.saving)
    }

    fn can_park(&self) -> bool {
        self.cfg.appearance.material() == Material::Liquid
            && self.glass_quality() != GlassQuality::Premium
            && self.mode == Mode::Idle
            && !self.hovering
            && self.anim.shown.value == 0.
            && !self.targets().shown
            && !self.widgets.iter().any(|w| w.page == "media")
    }

    fn sync_renderer(&mut self, idle: bool) {
        let parked = (idle || self.gfx.gpu.is_none()) && self.can_park();
        let software = self.cfg.software_renderer() || parked;
        if software != self.gfx.gpu.is_none() && (software || !self.gpu_failed) {
            self.switch_rendering(software);
            self.request_frame();
        }
        self.gfx.set_budget(
            self.cfg.general.lightweight
                || (self.cfg.appearance.material() == Material::Liquid
                    && self.glass_quality() != GlassQuality::Premium),
        );
    }

    fn switch_rendering(&mut self, software: bool) {
        crate::window::renderer_style(self.hwnd, software);
        // UpdateLayeredWindow changes the actual HWND size to match the small
        // parked buffer. A composition visual cannot extend past that HWND,
        // even when its swap chain and hit-test region are already full size.
        let restore = if !software {
            let (_, _, w, h) = self.win_px;
            unsafe {
                SetWindowPos(self.hwnd, None, 0, 0, w.max(1), h.max(1), SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE)
            }
        } else {
            Ok(())
        };
        match restore.and_then(|_| render_backend(self.hwnd, software)) {
            Ok((gfx, res, host)) => {
                for widget in &mut self.widgets {
                    widget.invalidate();
                }
                self.host = host;
                if self.debug {
                    log!("renderer: software={software}");
                }
                self.res = res;
                self.gfx = gfx;
                self.region = None;
            }
            Err(e) => {
                crate::window::renderer_style(self.hwnd, !software);
                self.gpu_failed = !software;
                log!("renderer change failed: {e}");
            }
        }
    }
    fn recover_device(&mut self) {
        for w in &mut self.widgets {
            w.invalidate();
        }
        let restored = self
            .gfx
            .recreate_devices()
            .and_then(|_| self.host.set_rendering_device(self.hwnd, &self.gfx))
            .and_then(|_| self.host.resource_target(&self.gfx))
            .and_then(Res::new);
        match restored {
            Ok(r) => {
                self.res = r;
                self.gfx.set_budget(
                    self.cfg.general.lightweight
                        || (self.cfg.appearance.material() == Material::Liquid
                            && self.glass_quality() != GlassQuality::Premium),
                );
            }
            Err(e) if self.gfx.gpu.is_some() => {
                log!("GPU recovery failed, using Lite: {e}");
                self.gpu_failed = true;
                self.switch_rendering(true);
            }
            Err(e) => log!("software surface recovery failed: {e}"),
        }
        self.request_frame();
    }
}

// ---------------------------------------------------------------------------
// Drawing helpers (free functions to keep borrows simple)
// ---------------------------------------------------------------------------

fn page_transition(body: Rect, width: f32, height: f32, fade: f32) -> (f32, f32) {
    if fade <= 0.003 || height <= 0. || width <= 0. {
        return (0., 0.);
    }
    let fit = (body.w / width).min(body.h / height).clamp(0., 1.);
    let opacity = fade * crate::anim::smoothstep(0.72, 0.97, fit);
    (fit.min(0.94 + 0.06 * fade), opacity)
}

fn draw_compact(
    ui: &mut Ui,
    body: Rect,
    activity: Option<&Activity>,
    indicators: &[Indicator],
    base_h: f32,
    bars: &mut Option<(Rect, Color, bool)>,
) {
    let h = body.h.min(base_h + 6.0);
    let slot = (base_h - 10.0).max(10.0);
    let cy = body.y + h * 0.5;
    let mut right_edge = body.right() - 10.0;
    if let Some(a) = activity {
        let wing = a.wing * base_h;
        let lr = Rect::new(body.x + 9.0, cy - slot * 0.5, slot, slot);
        let rr = Rect::new(body.right() - 9.0 - slot, cy - slot * 0.5, slot, slot);
        let lw = Rect::new(body.x + 9.0, cy - slot * 0.5, wing - 6.0, slot);
        let rw = Rect::new(body.right() - 9.0 - (wing - 6.0), cy - slot * 0.5, wing - 6.0, slot);
        draw_slot(ui, &a.left, lr, lw, true, bars);
        draw_slot(ui, &a.right, rr, rw, false, bars);
        right_edge = body.right() - wing - 4.0;
        if let Slot::Bars { title, progress, .. } = &a.right {
            if let Some(fraction) = progress {
                let inset = h * 0.58;
                let line = Rect::new(body.x + inset, body.y + h - 3.3, body.w - 2. * inset, 1.6);
                if line.w > 1. {
                    ui.progress(line, *fraction, ui.accent);
                }
            }
            let dots = indicators.iter().filter(|i| i.dot).count() as f32;
            let label = Rect::new(lr.right() + 10., body.y, (right_edge - dots * 10. - lr.right() - 17.).max(1.), h);
            ui.p.text(title, label, &TextStyle::new((base_h * 0.39).clamp(10., 14.), palette::TEXT).medium());
        }
    }
    // privacy dots (mic / camera)
    let mut x = right_edge;
    for ind in indicators.iter().filter(|i| i.dot).rev() {
        ui.p.fill_circle(x - 3.0, cy, 3.2, ind.color);
        x -= 10.0;
    }
}

fn draw_slot(ui: &mut Ui, slot: &Slot, sq: Rect, wing: Rect, left: bool, bars: &mut Option<(Rect, Color, bool)>) {
    match slot {
        Slot::Empty => {}
        Slot::Image { current, outgoing, blend } => {
            if let Some(prev) = outgoing {
                ui.p.image(prev, sq, sq.w * 0.26, 1.);
            }
            ui.p.image(current, sq, sq.w * 0.26, *blend);
        }
        Slot::Icon(ic, c) => ui.p.icon(*ic, sq.inset(sq.w * 0.06), *c),
        Slot::Text(s, c) => {
            let st = TextStyle::new((sq.h * 0.62).clamp(11.0, 15.0), *c).semibold().display();
            let st = if left { st } else { st.right() };
            ui.p.text(s, wing, &st);
        }
        Slot::Bars { playing, .. } => {
            let r = Rect::new(sq.x + sq.w * 0.12, sq.y + sq.h * 0.18, sq.w * 0.76, sq.h * 0.64);
            if ui.cfg.general.lightweight || ui.cfg.appearance.reduced_motion || !ui.cfg.media.visualizer || !playing {
                for (i, h) in [0.35, 0.75, 0.98, 0.52, 0.33].iter().enumerate() {
                    let ht = r.h * h;
                    ui.p.fill_rounded(
                        Rect::centered(r.x + (i as f32 + 0.5) * r.w / 5., r.cy(), r.w / 8., ht),
                        1.,
                        ui.accent,
                    );
                }
            } else {
                *bars = Some((r, ui.accent, *playing));
            }
        }
        Slot::Ring(progress, c) => {
            let cx = sq.cx();
            let cy = sq.cy();
            let rad = sq.w * 0.36;
            let w = (sq.w * 0.12).max(2.0);
            ui.p.stroke_circle(cx, cy, rad, w, Color::white(0.18));
            match progress {
                Some(f) => ui.p.arc(cx, cy, rad, 0.0, std::f32::consts::TAU * f.clamp(0.0, 1.0), w, *c),
                None => {
                    let t = crate::ui::epoch_secs() * 5.0;
                    ui.p.arc(cx, cy, rad, t, 1.6, w, *c);
                    ui.animate();
                }
            }
        }
        Slot::Battery { level, charging } => {
            let c = battery_color(*level, *charging);
            icons::battery(ui.p, sq.inset_xy(0.0, sq.h * 0.18), *level, *charging, c);
        }
        Slot::Wave { levels, color } => {
            let r = Rect::new(wing.x, wing.y + wing.h * 0.12, wing.w, wing.h * 0.76);
            modules::voice::draw_wave(ui, r, levels, *color);
        }
    }
}

pub fn battery_color(level: f32, charging: bool) -> Color {
    if charging {
        palette::GREEN
    } else if level <= 0.1 {
        palette::RED
    } else if level <= 0.2 {
        palette::YELLOW
    } else {
        Color::white(0.92)
    }
}

fn draw_peek(ui: &mut Ui, body: Rect, pk: &Peek) {
    let top = body.y + 10.0;
    let inner = Rect::new(body.x + 18.0, top + 6.0, body.w - 36.0, body.h - 26.0);
    let is = (inner.h).min(44.0);
    let ir = Rect::new(inner.x, inner.cy() - is * 0.5, is, is);
    match &pk.image {
        Some(img) => ui.p.image(img, ir, 10.0, 1.0),
        None => {
            ui.p.fill_rounded(ir, is * 0.5, pk.accent.with_a(0.2));
            ui.p.icon(pk.icon, ir.inset(is * 0.24), pk.accent);
        }
    }
    if ui.hovered(body) {
        ui.hot = true;
    }
    if let Trailing::Level { frac, color, text } = &pk.trailing {
        // title (+ dim subtitle) on top, a slider-like bar below, value on the right
        let tx = ir.right() + 12.0;
        let vs = TextStyle::new(15.0, palette::TEXT).semibold().display().right();
        let value = text.clone().unwrap_or_else(|| format!("{:.0}", frac.clamp(0.0, 1.0) * 100.0));
        let vw = ui.p.measure("100", &vs).0.max(ui.p.measure(&value, &vs).0) + 4.0;
        let ts = TextStyle::new(13.0, palette::TEXT).semibold();
        let (tw, _) = ui.p.measure(&pk.title, &ts);
        let col_w = inner.right() - tx;
        ui.p.text(&pk.title, Rect::new(tx, inner.cy() - 20.0, col_w, 18.0), &ts);
        if !pk.subtitle.is_empty() && tw + 30.0 < col_w {
            let sx = tx + tw + 8.0;
            ui.p.text(
                &pk.subtitle,
                Rect::new(sx, inner.cy() - 20.0, inner.right() - sx, 18.0),
                &TextStyle::new(12.5, palette::TEXT_DIM),
            );
        }
        let bar = Rect::new(tx, inner.cy() + 6.0, col_w - vw - 10.0, 6.0);
        ui.progress(bar, *frac, *color);
        ui.p.text(&value, Rect::new(inner.right() - vw, bar.cy() - 11.0, vw, 22.0), &vs.color(*color));
        return;
    }
    let trailing_w = match &pk.trailing {
        Trailing::None | Trailing::Level { .. } => 0.0,
        Trailing::Text(s, _) => ui.p.measure(s, &TextStyle::new(15.0, palette::TEXT).semibold()).0 + 8.0,
        Trailing::Ring(..) => 34.0,
        Trailing::Battery { .. } => 40.0,
    };
    let tx = ir.right() + 12.0;
    let tw = inner.right() - tx - trailing_w;
    let has_sub = !pk.subtitle.is_empty();
    let title_r =
        if has_sub { Rect::new(tx, inner.cy() - 19.0, tw, 20.0) } else { Rect::new(tx, inner.cy() - 10.0, tw, 20.0) };
    ui.p.text(&pk.title, title_r, &TextStyle::new(14.5, palette::TEXT).semibold());
    if has_sub {
        ui.p.text(&pk.subtitle, Rect::new(tx, inner.cy() + 1.0, tw, 18.0), &TextStyle::new(12.5, palette::TEXT_DIM));
    }
    let tr = Rect::new(inner.right() - trailing_w, inner.y, trailing_w, inner.h);
    match &pk.trailing {
        Trailing::None | Trailing::Level { .. } => {}
        Trailing::Text(s, c) => ui.p.text(s, tr, &TextStyle::new(15.0, *c).semibold().display().right()),
        Trailing::Ring(f, c) => {
            let (cx, cy) = (tr.right() - 14.0, tr.cy());
            ui.p.stroke_circle(cx, cy, 11.0, 3.0, Color::white(0.18));
            ui.p.arc(cx, cy, 11.0, 0.0, std::f32::consts::TAU * f.clamp(0.0, 1.0), 3.0, *c);
        }
        Trailing::Battery { level, charging } => {
            let r = Rect::new(tr.right() - 36.0, tr.cy() - 8.0, 36.0, 16.0);
            icons::battery(ui.p, r, *level, *charging, battery_color(*level, *charging));
        }
    }
}

#[allow(clippy::too_many_arguments)]
const SHORTCUTS: &[ModuleId] = &[HOME, "media", "timer", "notes", "clipboard", "ai", "controls"];
pub(crate) fn nav_order(cfg: &config::General) -> Vec<ModuleId> {
    let preset: &[ModuleId] = match cfg.layout.as_str() {
        "Music" => &[HOME, "media", "controls", "timer"],
        "Work" => &[HOME, "notes", "timer", "clipboard", "shelf", "tools", "ai"],
        "Code" => &[HOME, "ports", "agents", "ai", "tools", "network", "notes"],
        "Gaming" => &[HOME, "controls", "media", "network", "timer"],
        "Minimal" => &[HOME, "timer", "media"],
        _ => SHORTCUTS,
    };
    if cfg.favorites.is_empty() {
        return preset.to_vec();
    }
    let mut out = vec![HOME];
    for id in &cfg.favorites {
        let p = leak_page(id);
        if !out.contains(&p) && p != "settings" {
            out.push(p);
        }
    }
    out
}
const PAGE_GROUPS: [(&str, Color, [ModuleId; 5]); 3] = [
    ("PRODUCTIVITY", palette::TEAL, ["timer", "notes", "clipboard", "voice", "tools"]),
    ("LIBRARY", palette::PURPLE, ["media", "downloads", "shelf", "notifications", "apps"]),
    ("SYSTEM", palette::ORANGE, ["controls", "network", "ports", "ai", "agents"]),
];

fn draw_directory(ui: &mut Ui, r: Rect, modules: &[Box<dyn Module>], started: &[bool]) {
    let gap = 8.0;
    let cw = (r.w - 2.0 * gap) / 3.0;
    for (col, (label, color, ids)) in PAGE_GROUPS.iter().enumerate() {
        let x = r.x + col as f32 * (cw + gap);
        ui.caption(label, Rect::new(x + 8.0, r.y, cw - 8.0, 18.0));
        let mut y = r.y + 24.0;
        let mut ai_group = false;
        let h = if col == 2 { 29.0 } else { 34.0 };
        for id in ids {
            let Some((m, _)) = modules.iter().zip(started).find(|(m, on)| **on && m.id() == *id && m.has_page()) else {
                continue;
            };
            if matches!(*id, "ai" | "agents") && !ai_group {
                ui.caption("AI", Rect::new(x + 8.0, y, cw - 8.0, 18.0));
                y += 22.0;
                ai_group = true;
            }
            let row = Rect::new(x, y, cw, h);
            if ui.card(row, true) {
                ui.fx.open_page = Some(id);
            }
            ui.p.icon(
                m.icon(),
                Rect::new(x + 9.0, row.cy() - 9.0, 18.0, 18.0),
                if ai_group { palette::BLUE } else { *color },
            );
            ui.p.text(m.title(), Rect::new(x + 33.0, y, cw - 37.0, h), &TextStyle::new(12.5, palette::TEXT).medium());
            y += h + 6.0;
        }
    }
}

struct PageLayout {
    full: Rect,
    scale: f32,
    opacity: f32,
    entry: f32,
}

fn draw_expanded(
    ui: &mut Ui,
    layout: PageLayout,
    modules: &mut [Box<dyn Module>],
    started: &[bool],
    page: ModuleId,
    indicators: &[Indicator],
    pinned: bool,
) {
    let full = layout.full;
    let hy_ind = full.y + 10.0;
    let ts_ind = 30.0;
    let mut x = full.x + PAD;
    let mut rx = full.right() - PAD;
    let mut hovered_tab = None;
    let lookup = |id| {
        modules
            .iter()
            .zip(started)
            .find(|(m, on)| **on && m.id() == id && m.has_page())
            .map(|(m, _)| (m.icon(), m.title()))
    };
    let tab_accent = if page == "media" { ui.accent } else { palette::TEAL };
    let style = |active: bool| ButtonStyle {
        fg: if active && page == "media" {
            tab_accent
        } else if active {
            palette::TEXT
        } else {
            Color::white(0.7)
        },
        bg: Color::white(if active { 0.15 } else { 0.0 }),
        hover_bg: Color::white(if active { 0.2 } else { 0.09 }),
        radius: 10.0,
        icon_scale: 0.68,
    };
    let pin = Rect::new(rx - 30.0, hy_ind, 30.0, 30.0);
    if ui.hovered(pin) {
        hovered_tab = Some((if pinned { "Unpin" } else { "Keep open" }, pin));
    }
    let pin_style = if pinned {
        ButtonStyle::filled(tab_accent.with_a(0.18)).fg(tab_accent).radius(10.0).scale(0.68)
    } else {
        style(false)
    };
    if ui.icon_button(pin, Icon::Pin, pin_style) {
        ui.fx.toggle_pin = true;
    }
    rx -= 34.0;
    if lookup("settings").is_some() {
        let settings = Rect::new(rx - 30.0, hy_ind, 30.0, 30.0);
        if ui.hovered(settings) {
            hovered_tab = Some(("Settings", settings));
        }
        if ui.icon_button(settings, Icon::Settings, style(page == "settings")) {
            ui.fx.open_page = Some("settings");
        }
        rx -= 38.0;
    }
    let limit = if full.w < 510.0 { 5 } else { SHORTCUTS.len() };
    let shortcuts = nav_order(&ui.cfg.general);
    let shown: Vec<_> = shortcuts.into_iter().filter(|&id| id == HOME || lookup(id).is_some()).take(limit).collect();
    for &id in &shown {
        let (icon, title) = if id == HOME {
            (Icon::Home, "Home")
        } else if let Some(tab) = lookup(id) {
            tab
        } else {
            continue;
        };
        let r = Rect::new(x, hy_ind, 30.0, 30.0);
        if ui.hovered(r) {
            hovered_tab = Some((title, r));
        }
        if ui.icon_button(r, icon, style(page == id)) {
            ui.fx.open_page = Some(id);
        }
        x += 34.0;
    }
    let other = !shown.contains(&page) && page != "settings";
    let label = if other { lookup(page).map_or("All", |(_, title)| title) } else { "All" };
    let (tw, _) = ui.p.measure(label, &TextStyle::new(12.6, palette::TEXT).medium());
    let all = Rect::new(x + 4.0, hy_ind, (tw + 42.0).max(62.0), 30.0);
    if ui.pill_button(
        all,
        label,
        Some(Icon::Grid),
        ButtonStyle { bg: Color::white(if other { 0.15 } else { 0.065 }), ..style(other) },
    ) {
        ui.fx.open_page = Some(if page == "all" { HOME } else { "all" });
    }
    x = all.right() + 8.0;
    let tooltip = hovered_tab.map(|(label, rect)| (label.to_owned(), rect));
    for ind in indicators.iter().rev() {
        if rx < x + 28.0 {
            break;
        }
        if let Some((level, charging)) = ind.battery {
            let label = format!("{:.0}%", level * 100.0);
            let st = TextStyle::new(12.5, palette::TEXT_DIM).medium().right();
            let (tw, _) = ui.p.measure(&label, &st);
            if rx - 30.0 < x {
                continue;
            }
            let br = Rect::new(rx - 30.0, hy_ind + ts_ind * 0.5 - 7.0, 30.0, 14.0);
            icons::battery(ui.p, br, level, charging, battery_color(level, charging));
            rx = br.x - 10.0;
            if br.x - tw - 6.0 >= x {
                ui.p.text(&label, Rect::new(br.x - tw - 6.0, hy_ind, tw + 2.0, ts_ind), &st);
                rx -= tw + 6.0;
            }
        } else if let Some(icon) = ind.icon {
            if let Some(ref lbl) = ind.label {
                if !lbl.is_empty() {
                    let st = TextStyle::new(11.5, ind.color).medium();
                    let (tw, _) = ui.p.measure(lbl, &st);
                    let pw = (24.0 + tw + 8.0).min(88.0);
                    if rx - pw >= x + 20.0 {
                        let r = Rect::new(rx - pw, hy_ind + 4.0, pw, 22.0);
                        ui.p.fill_rounded(r, 11.0, ind.color.with_a(0.18));
                        ui.p.icon(icon, Rect::new(r.x + 5.0, r.y + 4.0, 14.0, 14.0), ind.color);
                        ui.p.text(lbl, Rect::new(r.x + 22.0, r.y, pw - 26.0, r.h), &st);
                        rx -= pw + 6.0;
                        continue;
                    }
                }
            }
            let r = Rect::new(rx - 22.0, hy_ind + 4.0, 22.0, 22.0);
            ui.p.fill_rounded(r, 11.0, ind.color.with_a(0.18));
            ui.p.icon(icon, r.inset(4.5), ind.color);
            rx -= 28.0;
        }
    }

    // Only draw the new page. The tab row stays put and outgoing controls
    // cannot handle clicks while the incoming page settles.
    if layout.opacity <= 0.003 {
        return;
    }
    if layout.entry < 1. {
        let t = layout.entry.clamp(0., 1.);
        ui.p.alpha = layout.opacity * (0.22 + 0.78 * t);
        ui.p.set_local(layout.scale * (0.985 + 0.015 * t), full.cx(), full.y, 0., 5. * (1. - t));
        ui.interactive &= t > 0.95;
    }
    let content = Rect::new(full.x + PAD, full.y + HEADER_H, full.w - 2.0 * PAD, full.h - HEADER_H - BOTTOM_PAD);
    if page == "all" {
        draw_directory(ui, content, modules, started);
    } else if page == HOME {
        draw_home(ui, content, modules, started);
    } else if let Some(i) = modules.iter().position(|m| m.id() == page) {
        ui.costs[i].measure(|| modules[i].draw_page(ui, content));
    }

    if let Some((ref title, tr)) = tooltip {
        let st = TextStyle::new(11.0, palette::TEXT).medium().center();
        let (tw, _) = ui.p.measure(title, &st);
        let bw = (tw + 14.0).max(44.0);
        let bx = (tr.cx() - bw * 0.5).clamp(full.x + PAD, full.right() - PAD - bw);
        let badge = Rect::new(bx, tr.bottom() + 3.0, bw, 18.0);
        ui.p.fill_rounded(badge, 6.0, Color::black(0.88));
        ui.p.stroke_rounded(badge.inset(0.5), 6.0, 1.0, Color::white(0.18));
        ui.p.text(title, badge, &st);
    }
}

fn draw_home(ui: &mut Ui, r: Rect, modules: &mut [Box<dyn Module>], started: &[bool]) {
    if ui.desktop.hidden(&ui.cfg.general) {
        draw_clock_card(ui, r);
        return;
    }
    let large = (0..modules.len()).find(|&i| started[i] && modules[i].card() == Some(CardSize::Large));
    let smalls: Vec<usize> = ui
        .cfg
        .general
        .home_order
        .iter()
        .filter_map(|id| modules.iter().position(|m| m.id() == id))
        .filter(|&i| started[i] && modules[i].card() == Some(CardSize::Small))
        .take(HOME_TILES)
        .collect();
    let (left, right) = if smalls.is_empty() {
        (r, Rect::default())
    } else {
        r.split_left((r.w * 0.58).round().min(r.w - 206.0), 12.0)
    };
    match large {
        Some(i) => ui.costs[i].measure(|| modules[i].draw_card(ui, left)),
        None => draw_clock_card(ui, left),
    }
    if !smalls.is_empty() {
        let n = smalls.len() as f32;
        let gap = 8.0;
        let ch = (right.h - gap * (n - 1.0)) / n;
        for (k, &i) in smalls.iter().enumerate() {
            let cr = Rect::new(right.x, right.y + k as f32 * (ch + gap), right.w, ch);
            ui.costs[i].measure(|| modules[i].draw_card(ui, cr));
        }
    }
}

fn draw_clock_card(ui: &mut Ui, r: Rect) {
    ui.card(r, false);
    let st = unsafe { GetLocalTime() };
    let mut tbuf = [0u16; 64];
    let mut dbuf = [0u16; 128];
    let tn = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&st), PCWSTR::null(), Some(&mut tbuf)) };
    let dn = unsafe {
        GetDateFormatEx(PCWSTR::null(), DATE_LONGDATE, Some(&st), PCWSTR::null(), Some(&mut dbuf), PCWSTR::null())
    };
    let time = String::from_utf16_lossy(&tbuf[..(tn.max(1) - 1) as usize]);
    let date = String::from_utf16_lossy(&dbuf[..(dn.max(1) - 1) as usize]);
    let inner = r.inset_xy(18.0, 14.0);
    let clock_style = TextStyle::new(42.0, palette::TEXT).semibold().display();
    let (time_width, _) = ui.p.measure(&time, &clock_style);
    let clock_size = (42.0 * inner.w / time_width.max(1.0)).clamp(20.0, 42.0);
    ui.p.text(
        &time,
        Rect::new(inner.x, inner.y, inner.w, 50.0),
        &TextStyle::new(clock_size, palette::TEXT).semibold().display(),
    );
    ui.p.text(&date, Rect::new(inner.x, inner.y + 52.0, inner.w, 20.0), &TextStyle::new(13.0, palette::TEXT_DIM));
    let hint = Rect::new(inner.x, inner.bottom() - 20.0, inner.w, 20.0);
    if ui.desktop.hidden(&ui.cfg.general) {
        return;
    }
    if ui.cfg.modules.weather && !ui.cfg.general.ultra_light {
        if let Some(w_str) = modules::weather::current_summary() {
            ui.p.icon(Icon::Brightness, Rect::new(hint.x, hint.y + 2.0, 16.0, 16.0), palette::YELLOW);
            ui.p.text(
                &w_str,
                Rect::new(hint.x + 22.0, hint.y, hint.w - 22.0, 20.0),
                &TextStyle::new(12.0, palette::TEXT_DIM),
            );
            return;
        }
    }
    if !ui.cfg.modules.media {
        return;
    }
    ui.p.icon(Icon::Music, Rect::new(hint.x, hint.y + 2.0, 16.0, 16.0), palette::TEXT_FAINT);
    ui.p.text(
        "Nothing playing",
        Rect::new(hint.x + 22.0, hint.y, hint.w - 22.0, 20.0),
        &TextStyle::new(12.0, palette::TEXT_FAINT),
    );
}

// ---------------------------------------------------------------------------
// Win32 helpers
// ---------------------------------------------------------------------------

unsafe extern "system" fn win_event_cb(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if event == EVENT_OBJECT_LOCATIONCHANGE
        && (id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd != GetForegroundWindow())
    {
        return;
    }
    let h = NOTCH_HWND.load(Ordering::Acquire);
    if h != 0 {
        let _ = PostMessageW(Some(HWND(h as *mut _)), WM_APP_FOREGROUND, WPARAM(event as usize), LPARAM(0));
    }
}

unsafe fn is_fullscreen_on(mon: HMONITOR, own: HWND) -> bool {
    let fg = GetForegroundWindow();
    if fg.is_invalid() || fg == own {
        return false;
    }
    let mut cls = [0u16; 64];
    let n = GetClassNameW(fg, &mut cls);
    let class = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
    // Desktop, taskbar and shell overlays (Start, Alt+Tab, Task View, flyouts)
    // cover the screen but are not fullscreen apps.
    if matches!(
        class.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "XamlExplorerHostIslandWindow"
            | "Windows.UI.Core.CoreWindow"
            | "MultitaskingViewFrame"
            | "TaskSwitcherWnd"
            | "ForegroundStaging"
            | "TopLevelWindowForOverflowXamlIsland"
    ) {
        return false;
    }
    if MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) != mon {
        return false;
    }
    // The shell's own verdict covers D3D exclusive fullscreen and presentations.
    if let Ok(state) = SHQueryUserNotificationState() {
        if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE {
            return true;
        }
    }
    // A maximized window is never "fullscreen" (matters with an auto-hide taskbar).
    if IsZoomed(fg).as_bool() {
        return false;
    }
    let mut wr = RECT::default();
    if GetWindowRect(fg, &mut wr).is_err() {
        return false;
    }
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !GetMonitorInfoW(mon, &mut mi).as_bool() {
        return false;
    }
    let m = mi.rcMonitor;
    let style = GetWindowLongW(fg, GWL_STYLE) as u32;
    let has_caption = style & WS_CAPTION.0 == WS_CAPTION.0;
    let fs = wr.left <= m.left && wr.top <= m.top && wr.right >= m.right && wr.bottom >= m.bottom && !has_caption;
    if fs {
        crate::log!("fullscreen window: class={class} rect=({},{},{},{})", wr.left, wr.top, wr.right, wr.bottom);
    }
    fs
}

fn monitors() -> Vec<HMONITOR> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> windows::core::BOOL {
        let v = &mut *(lp.0 as *mut Vec<HMONITOR>);
        v.push(m);
        true.into()
    }
    let mut v: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn translate_key(vk: u32) -> Option<Key> {
    let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
    let vk = VIRTUAL_KEY(vk as u16);
    Some(match vk {
        VK_RETURN => Key::Enter { shift },
        VK_BACK => Key::Backspace,
        VK_DELETE => Key::Delete,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_ESCAPE => Key::Escape,
        VK_TAB => Key::Tab,
        _ if ctrl && vk == VIRTUAL_KEY(b'A' as u16) => Key::SelectAll,
        _ if ctrl && vk == VIRTUAL_KEY(b'C' as u16) => Key::Copy,
        _ if ctrl && vk == VIRTUAL_KEY(b'V' as u16) => Key::Paste,
        _ if ctrl && vk == VIRTUAL_KEY(b'X' as u16) => Key::Cut,
        _ => return None,
    })
}

/// Banner for `dynamic-notch claude <event> <project> <message> <hwnd>` (see claude.rs).
fn claude_peek(args: &[String]) -> Peek {
    const CLAUDE: Color = Color::hex(0xD97757);
    let arg = |i: usize| args.get(i).map(|s| s.trim()).unwrap_or("");
    let (event, project, message) = (arg(0).to_ascii_lowercase(), arg(1), arg(2));
    let hwnd = arg(3).parse::<isize>().unwrap_or(0);
    let join = |a: &str, b: &str| match (a.is_empty(), b.is_empty()) {
        (false, false) => format!("{a} · {b}"),
        _ => format!("{a}{b}"),
    };
    let peek = if matches!(event.as_str(), "notification" | "attention" | "permission") {
        let msg = if message.is_empty() { "Waiting for your input" } else { message };
        Peek::new(Icon::Bell, CLAUDE, "Claude needs you", join(project, msg)).duration_ms(7000)
    } else {
        let sub = if project.is_empty() { "Ready for your next message".to_string() } else { project.to_string() };
        Peek::new(Icon::Sparkle, CLAUDE, "Claude finished", sub).duration_ms(4500)
    };
    peek.key("claude").focus(hwnd)
}

/// Map an IPC page name onto a static module id.
fn leak_page(p: &str) -> ModuleId {
    match p {
        "all" => "all",
        "media" => "media",
        "timer" => "timer",
        "clipboard" => "clipboard",
        "downloads" => "downloads",
        "ai" => "ai",
        "agents" => "agents",
        "apps" => "apps",
        "voice" => "voice",
        "shelf" => "shelf",
        "ports" => "ports",
        "controls" => "controls",
        "notes" => "notes",
        "weather" => HOME,
        "notifications" => "notifications",
        "network" => "network",
        "tools" => "tools",
        "settings" => "settings",
        _ => HOME,
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;

    #[test]
    fn reveal_and_reverse_keep_content_inside_the_glass() {
        for top in [0., 16.] {
            for fps in [30, 60, 120] {
                let mut anim = Anim::new(265., 32.);
                anim.w.snap(265.);
                anim.h.snap(32.);
                let mut peak = 0f32;
                for (open, frames) in [(true, fps / 6), (false, fps / 12), (true, fps * 2), (false, fps * 2)] {
                    let t = Targets {
                        w: if open { 709. } else { 265. },
                        h: if open { 406. } else { 32. },
                        r: if open { 34. } else { 11.5 },
                        ear: if top > 0. { 0. } else { 12. },
                        glass: if open { 1. } else { 0. },
                        compact: false,
                        peek: false,
                        exp: open,
                        shown: open,
                        sec: false,
                    };
                    for _ in 0..frames {
                        anim.target_shape(&t, 1., 0.7);
                        anim.step(1. / fps as f32);
                        let r = anim.bounds(805., 520., top);
                        assert_eq!(r.y, top);
                        assert_eq!(r.cx(), 402.5);
                        peak = peak.max(r.h);
                        let (scale, opacity) = page_transition(r, 709., 406., 1.);
                        assert!(scale * 709. <= r.w + 0.001 && scale * 406. <= r.h + 0.001);
                        if r.h < 275. {
                            assert_eq!(opacity, 0.);
                        }
                    }
                    if frames == fps * 2 {
                        assert_eq!(anim.bounds(805., 520., top).h, if open { 406. } else { 0. });
                    }
                }
                assert!((406.0..420.).contains(&peak));
            }
        }
    }
}
