//! Countdown timer, Pomodoro work/break cycles + Focus Mode, and stopwatch.
//! Ticks only once per second (10x while the stopwatch page is visible), so
//! a running timer costs next to nothing.

use std::time::{Duration, Instant};

use super::{Activity, CardSize, Cx, Indicator, Module, ModuleId, Peek, Slot, SystemEvent, Trailing};
use crate::gfx::{Icon, TextStyle};
use crate::sys;
use crate::ui::{ButtonStyle, Ui};
use crate::util::{palette, Color, Rect};

const ID: ModuleId = "timer";
const TIMER_COLOR: Color = palette::ORANGE;
const POMO_COLOR: Color = palette::PINK;
const SW_COLOR: Color = palette::TEAL;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Timer,
    Pomodoro,
    Stopwatch,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PomoPhase {
    Work,
    ShortBreak,
    LongBreak,
}

pub struct Timer {
    mode: Mode,
    total: Duration,
    /// Set while the countdown runs.
    end: Option<Instant>,
    /// Remaining time while paused.
    paused_left: Option<Duration>,
    sw_start: Option<Instant>,
    sw_accum: Duration,
    sw_laps: Vec<(Duration, Duration)>,
    presets: Vec<u32>,
    sound: bool,
    sound_volume: f32,
    pomo_work_min: f32,
    pomo_break_min: f32,
    pomo_long_break_min: f32,
    pomo_cycles: u32,
    pomo_phase: PomoPhase,
    pomo_completed: u32,
    focus_suppress_cfg: bool,
    focus_active: bool,
    expanded: bool,
}

impl Timer {
    pub fn new() -> Self {
        Self {
            mode: Mode::Timer,
            total: Duration::from_secs(5 * 60),
            end: None,
            paused_left: None,
            sw_start: None,
            sw_accum: Duration::ZERO,
            sw_laps: Vec::new(),
            presets: vec![1, 3, 5, 10, 15, 25, 45],
            sound: true,
            sound_volume: 1.6,
            pomo_work_min: 25.0,
            pomo_break_min: 5.0,
            pomo_long_break_min: 15.0,
            pomo_cycles: 4,
            pomo_phase: PomoPhase::Work,
            pomo_completed: 0,
            focus_suppress_cfg: false,
            focus_active: false,
            expanded: false,
        }
    }

    fn apply_cfg(&mut self, cx: &Cx) {
        let tc = &cx.cfg.timer;
        self.presets = tc.presets_min.clone();
        self.sound = tc.sound;
        self.sound_volume = tc.sound_volume;
        self.pomo_work_min = tc.pomodoro_work_min.clamp(0.01, 240.0);
        self.pomo_break_min = tc.pomodoro_break_min.clamp(0.01, 120.0);
        self.pomo_long_break_min = tc.pomodoro_long_break_min.clamp(0.01, 180.0);
        self.pomo_cycles = tc.pomodoro_cycles.clamp(1, 16);
        self.focus_suppress_cfg = tc.focus_suppress_peeks;
    }

    fn remaining(&self) -> Option<Duration> {
        match (self.end, self.paused_left) {
            (Some(e), _) => Some(e.saturating_duration_since(Instant::now())),
            (None, Some(p)) => Some(p),
            _ => None,
        }
    }

    fn timer_active(&self) -> bool {
        self.end.is_some() || self.paused_left.is_some()
    }

    fn sw_elapsed(&self) -> Duration {
        self.sw_accum + self.sw_start.map_or(Duration::ZERO, |s| s.elapsed())
    }

    fn sw_active(&self) -> bool {
        self.sw_start.is_some() || self.sw_accum > Duration::ZERO
    }

    fn start(&mut self, d: Duration) {
        let d = d.max(Duration::from_millis(200));
        self.total = d;
        self.end = Some(Instant::now() + d);
        self.paused_left = None;
        if self.mode == Mode::Stopwatch {
            self.mode = Mode::Timer;
        }
    }

    fn start_pomo_phase(&mut self, phase: PomoPhase) {
        self.pomo_phase = phase;
        self.mode = Mode::Pomodoro;
        let mins = match phase {
            PomoPhase::Work => self.pomo_work_min,
            PomoPhase::ShortBreak => self.pomo_break_min,
            PomoPhase::LongBreak => self.pomo_long_break_min,
        };
        let d = Duration::from_secs_f64((mins as f64 * 60.0).max(0.2));
        self.total = d;
        self.end = Some(Instant::now() + d);
        self.paused_left = None;
    }

    fn pause_resume(&mut self) {
        if let Some(e) = self.end.take() {
            self.paused_left = Some(e.saturating_duration_since(Instant::now()));
        } else if let Some(p) = self.paused_left.take() {
            self.end = Some(Instant::now() + p);
        } else if self.mode == Mode::Pomodoro {
            self.start_pomo_phase(self.pomo_phase);
        } else {
            self.start(self.total);
        }
    }

    fn reset(&mut self) {
        self.end = None;
        self.paused_left = None;
    }

    fn sw_toggle(&mut self) {
        match self.sw_start.take() {
            Some(s) => self.sw_accum += s.elapsed(),
            None => self.sw_start = Some(Instant::now()),
        }
    }

    fn sw_reset(&mut self) {
        self.sw_start = None;
        self.sw_accum = Duration::ZERO;
        self.sw_laps.clear();
    }

    fn sw_lap(&mut self) {
        let total = self.sw_elapsed();
        let prev_total = self.sw_laps.last().map_or(Duration::ZERO, |(t, _)| *t);
        let split = total.saturating_sub(prev_total);
        self.sw_laps.push((total, split));
    }

    fn skip_pomo_phase(&mut self) {
        let next = match self.pomo_phase {
            PomoPhase::Work => {
                self.pomo_completed += 1;
                if self.pomo_completed.is_multiple_of(self.pomo_cycles.max(1)) {
                    PomoPhase::LongBreak
                } else {
                    PomoPhase::ShortBreak
                }
            }
            PomoPhase::ShortBreak | PomoPhase::LongBreak => PomoPhase::Work,
        };
        self.start_pomo_phase(next);
    }

    fn progress(&self) -> f32 {
        match self.remaining() {
            Some(r) if !self.total.is_zero() => r.as_secs_f32() / self.total.as_secs_f32(),
            _ => 0.0,
        }
    }
}

fn fmt_countdown(d: Duration) -> String {
    let s = d.as_secs_f64().ceil() as u64;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn fmt_stopwatch(d: Duration, tenths: bool) -> String {
    let ms = d.as_millis() as u64;
    let (h, m, s, t) = (ms / 3_600_000, (ms / 60_000) % 60, (ms / 1000) % 60, (ms / 100) % 10);
    match (h > 0, tenths) {
        (true, _) => format!("{h}:{m:02}:{s:02}"),
        (false, true) => format!("{m}:{s:02}.{t}"),
        (false, false) => format!("{m}:{s:02}"),
    }
}

impl Module for Timer {
    fn widget_text(&self) -> String {
        self.remaining()
            .map(|d| format!("{}  {}", fmt_countdown(d), if self.end.is_none() { "Paused" } else { "Remaining" }))
            .unwrap_or_else(|| "Open Timer to set a countdown".into())
    }
    fn id(&self) -> ModuleId {
        ID
    }
    fn title(&self) -> &str {
        "Timer"
    }
    fn icon(&self) -> Icon {
        Icon::Timer
    }

    fn start(&mut self, cx: &mut Cx) {
        self.apply_cfg(cx);
    }

    fn stop(&mut self) {
        self.end = None;
        self.paused_left = None;
        self.focus_active = false;
    }

    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {
        match ev {
            SystemEvent::Command { verb, .. } if verb == "widget-pause" => {
                if self.timer_active() {
                    self.pause_resume();
                } else {
                    cx.fx.open_page = Some(ID);
                }
                cx.fx.redraw = true;
            }
            SystemEvent::Page(page) => self.expanded = *page == Some(ID),
            SystemEvent::ConfigReloaded => {
                self.apply_cfg(cx);
            }
            SystemEvent::Command { verb, args } if verb == "timer" || verb == "pomodoro" => {
                if verb == "pomodoro" {
                    let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "start".into());
                    match sub.as_str() {
                        "stop" | "reset" | "0" => self.reset(),
                        "break" => self.start_pomo_phase(PomoPhase::ShortBreak),
                        _ => self.start_pomo_phase(PomoPhase::Work),
                    }
                    cx.fx.redraw = true;
                    return;
                }
                let mins = args.first().and_then(|a| a.parse::<f64>().ok()).unwrap_or(5.0);
                if mins <= 0.0 {
                    self.reset();
                } else {
                    self.start(Duration::from_secs_f64(mins * 60.0));
                    cx.fx.peek(
                        Peek::new(Icon::Timer, TIMER_COLOR, "Timer started", fmt_countdown(self.total))
                            .key("timer")
                            .duration_ms(1800)
                            .urgent(),
                    );
                }
                cx.fx.redraw = true;
            }
            SystemEvent::Command { verb, args } if verb == "focus" => {
                let arg = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "toggle".into());
                let next = match arg.as_str() {
                    "on" | "1" | "true" => true,
                    "off" | "0" | "false" => false,
                    _ => !self.focus_active,
                };
                self.focus_active = next;
                cx.fx.focus_mode = Some(next);
                crate::log!("focus mode = {next}");
                cx.fx.redraw = true;
            }
            _ => {}
        }
    }

    fn next_tick(&self) -> Option<Instant> {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        if let Some(end) = self.end {
            let left = end.saturating_duration_since(now);
            let frac = left.as_secs_f64().fract();
            let wait = if frac < 0.001 { 1.0 } else { frac };
            next = Some(now + Duration::from_secs_f64(wait.min(left.as_secs_f64()).max(0.005)));
        }
        if self.sw_start.is_some() {
            let step = if self.expanded { 100 } else { 1000 };
            let t = now + Duration::from_millis(step);
            next = Some(next.map_or(t, |n| n.min(t)));
        }
        next
    }

    fn on_tick(&mut self, cx: &mut Cx) {
        if let Some(end) = self.end {
            if Instant::now() + Duration::from_millis(5) >= end {
                self.end = None;
                self.paused_left = None;
                let elapsed_str = fmt_countdown(self.total);
                crate::log!("timer done ({elapsed_str})");

                if self.mode == Mode::Pomodoro {
                    match self.pomo_phase {
                        PomoPhase::Work => {
                            self.pomo_completed += 1;
                            let next_phase = if self.pomo_completed.is_multiple_of(self.pomo_cycles.max(1)) {
                                PomoPhase::LongBreak
                            } else {
                                PomoPhase::ShortBreak
                            };
                            let break_title = if next_phase == PomoPhase::LongBreak {
                                "Long break time!"
                            } else {
                                "Short break time!"
                            };
                            cx.fx.peek(
                                Peek::new(
                                    Icon::Bell,
                                    POMO_COLOR,
                                    break_title,
                                    format!("Session #{} complete ({elapsed_str})", self.pomo_completed),
                                )
                                .trailing(Trailing::Text("Break".into(), POMO_COLOR))
                                .duration_ms(6000)
                                .key("timer")
                                .page(ID)
                                .urgent(),
                            );
                            self.pomo_phase = next_phase;
                        }
                        PomoPhase::ShortBreak | PomoPhase::LongBreak => {
                            cx.fx.peek(
                                Peek::new(Icon::Bell, TIMER_COLOR, "Break finished", "Ready for next focus session")
                                    .trailing(Trailing::Text("Focus".into(), TIMER_COLOR))
                                    .duration_ms(6000)
                                    .key("timer")
                                    .page(ID)
                                    .urgent(),
                            );
                            self.pomo_phase = PomoPhase::Work;
                        }
                    }
                } else {
                    cx.fx.peek(
                        Peek::new(Icon::Bell, TIMER_COLOR, "Timer done", format!("{elapsed_str} elapsed"))
                            .trailing(Trailing::Text("0:00".into(), TIMER_COLOR))
                            .duration_ms(6000)
                            .key("timer")
                            .page(ID)
                            .urgent(),
                    );
                }
                if self.sound {
                    sys::play_sound_gain("Notification.Reminder", self.sound_volume);
                }
            }
        }
        cx.fx.redraw = true;
    }

    fn activity(&self) -> Option<Activity> {
        if let Some(r) = self.remaining() {
            let paused = self.end.is_none();
            let base_c = if self.mode == Mode::Pomodoro { POMO_COLOR } else { TIMER_COLOR };
            let c = if paused { palette::TEXT_DIM } else { base_c };
            return Some(Activity {
                priority: 40,
                left: Slot::Ring(Some(self.progress()), c),
                right: Slot::Text(fmt_countdown(r), c),
                wing: 1.75,
                page: Some(ID),
            });
        }
        if self.sw_start.is_some() {
            return Some(Activity {
                priority: 35,
                left: Slot::Icon(Icon::Timer, SW_COLOR),
                right: Slot::Text(fmt_stopwatch(self.sw_elapsed(), false), SW_COLOR),
                wing: 1.75,
                page: Some(ID),
            });
        }
        None
    }

    fn indicators(&self, out: &mut Vec<Indicator>) {
        if self.focus_active {
            out.push(Indicator {
                color: POMO_COLOR,
                icon: Some(Icon::Bell),
                label: Some("Focus".into()),
                battery: None,
                dot: true,
            });
        }
    }

    fn card(&self) -> Option<CardSize> {
        Some(CardSize::Small)
    }

    fn draw_card(&mut self, ui: &mut Ui, r: Rect) {
        let open_timer = ui.card(r, true);
        let mut action = false;
        let inner = r.inset_xy(12.0, 0.0);
        let is = 18.0;
        let sw = !self.timer_active() && self.sw_active();
        let color = if sw {
            SW_COLOR
        } else if self.mode == Mode::Pomodoro {
            POMO_COLOR
        } else {
            TIMER_COLOR
        };
        ui.p.icon(Icon::Timer, Rect::new(inner.x, r.cy() - is * 0.5, is, is), color);
        let label_x = inner.x + is + 8.0;
        let bh = (r.h - 12.0).clamp(22.0, 30.0);
        if self.timer_active() || sw {
            let txt = if sw {
                fmt_stopwatch(self.sw_elapsed(), false)
            } else {
                fmt_countdown(self.remaining().unwrap_or_default())
            };
            let running = if sw { self.sw_start.is_some() } else { self.end.is_some() };
            let btn = Rect::new(inner.right() - bh, r.cy() - bh * 0.5, bh, bh);
            ui.p.text(
                &txt,
                Rect::new(label_x, r.y, btn.x - label_x - 6.0, r.h),
                &TextStyle::new(17.0, palette::TEXT).semibold().display(),
            );
            let icon = if running { Icon::Pause } else { Icon::Play };
            if ui.icon_button(btn, icon, ButtonStyle::filled(color.with_a(0.22)).fg(color).scale(0.46)) {
                action = true;
                if sw {
                    self.sw_toggle();
                } else {
                    self.pause_resume();
                }
            }
        } else {
            ui.p.text("Timer", Rect::new(label_x, r.y, 80.0, r.h), &TextStyle::new(13.0, palette::TEXT).medium());
            let quick = [5u32, 25];
            let cw = 44.0;
            let mut x = inner.right() - (cw + 6.0) * quick.len() as f32 + 6.0;
            for m in quick {
                let b = Rect::new(x, r.cy() - bh * 0.5, cw, bh);
                if ui.pill_button(b, &format!("{m}m"), None, ButtonStyle::filled(Color::white(0.1))) {
                    action = true;
                    self.start(Duration::from_secs(m as u64 * 60));
                }
                x += cw + 6.0;
            }
        }
        if open_timer && !action {
            ui.fx.open_page = Some(ID);
        }
    }

    fn has_page(&self) -> bool {
        true
    }

    fn page_height(&self, w: f32) -> f32 {
        if w < 480.0 {
            290.0
        } else {
            164.0
        }
    }

    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {
        // 3-way segmented mode switch: Timer | Pomodoro | Stopwatch
        let seg = Rect::new(r.x, r.y, 264.0, 28.0);
        ui.p.fill_rounded(seg, 14.0, Color::white(0.08));
        let third = Rect::new(seg.x, seg.y, seg.w / 3.0, seg.h);
        for (i, (label, m)) in
            [("Timer", Mode::Timer), ("Pomodoro", Mode::Pomodoro), ("Stopwatch", Mode::Stopwatch)].iter().enumerate()
        {
            let b = third.translate(i as f32 * third.w, 0.0).inset(2.0);
            let sel = self.mode == *m;
            if sel {
                ui.p.fill_rounded(b, 12.0, Color::white(0.16));
            }
            let st = TextStyle::new(12.0, if sel { palette::TEXT } else { palette::TEXT_DIM }).medium().center();
            ui.p.text(label, b, &st);
            if ui.clicked(b) {
                self.mode = *m;
            }
            if ui.hovered(b) {
                ui.hot = true;
            }
        }

        // Focus mode toggle button on the top-right
        let focus_r = Rect::new(r.right() - 110.0, r.y, 110.0, 28.0);
        let focus_style = if self.focus_active {
            ButtonStyle::filled(POMO_COLOR.with_a(0.28)).fg(POMO_COLOR)
        } else {
            ButtonStyle::filled(Color::white(0.08)).fg(palette::TEXT_DIM)
        };
        if ui.pill_button(
            focus_r,
            if self.focus_active { "Focus: ON" } else { "Focus Mode" },
            Some(Icon::Bell),
            focus_style,
        ) {
            self.focus_active = !self.focus_active;
            ui.fx.focus_mode = Some(self.focus_active);
        }

        let (_, body) = r.split_top(28.0, 14.0);
        let (left, right) = if r.w < 480.0 {
            body.split_top(116.0, 16.0)
        } else {
            body.split_left((r.w * 0.47).clamp(224.0, 290.0), 16.0)
        };
        let bh = 32.0;
        match self.mode {
            Mode::Timer | Mode::Pomodoro => {
                let is_pomo = self.mode == Mode::Pomodoro;
                let accent = if is_pomo { POMO_COLOR } else { TIMER_COLOR };
                let rem = self.remaining();
                let running = self.end.is_some();
                let default_dur = if is_pomo {
                    let mins = match self.pomo_phase {
                        PomoPhase::Work => self.pomo_work_min,
                        PomoPhase::ShortBreak => self.pomo_break_min,
                        PomoPhase::LongBreak => self.pomo_long_break_min,
                    };
                    Duration::from_secs_f64((mins as f64 * 60.0).max(1.0))
                } else {
                    self.total
                };
                let shown = rem.unwrap_or(default_dur);
                let color = if rem.is_some() { accent } else { palette::TEXT };
                ui.p.text(
                    &fmt_countdown(shown),
                    Rect::new(left.x, left.y - 2.0, left.w, 56.0),
                    &TextStyle::new(48.0, color).semibold().display(),
                );
                ui.progress(
                    Rect::new(left.x, left.y + 58.0, left.w, 4.0),
                    if rem.is_some() { self.progress() } else { 1.0 },
                    color.with_a(0.9),
                );
                let by = left.bottom() - bh;
                let main = Rect::new(left.x, by, 104.0, bh);
                let (label, icon) = if running {
                    ("Pause", Icon::Pause)
                } else if rem.is_some() {
                    ("Resume", Icon::Play)
                } else {
                    ("Start", Icon::Play)
                };
                if ui.pill_button(main, label, Some(icon), ButtonStyle::filled(accent.with_a(0.24)).fg(accent)) {
                    self.pause_resume();
                }
                let reset = Rect::new(main.right() + 8.0, by, bh, bh);
                if ui.icon_button(reset, Icon::Refresh, ButtonStyle::filled(Color::white(0.1)).scale(0.44)) {
                    self.reset();
                }
                let plus = Rect::new(reset.right() + 8.0, by, bh, bh);
                if ui.icon_button(plus, Icon::Plus, ButtonStyle::filled(Color::white(0.1)).scale(0.6)) {
                    let add = Duration::from_secs(60);
                    match (self.end, self.paused_left) {
                        (Some(e), _) => {
                            self.end = Some(e + add);
                            self.total += add;
                        }
                        (None, Some(p)) => {
                            self.paused_left = Some(p + add);
                            self.total += add;
                        }
                        _ => self.total += add,
                    }
                }
                let minus = Rect::new(plus.right() + 8.0, by, bh, bh);
                if ui.icon_button(minus, Icon::Minus, ButtonStyle::filled(Color::white(0.1)).scale(0.6))
                    && !self.timer_active()
                {
                    self.total = self.total.saturating_sub(Duration::from_secs(60)).max(Duration::from_secs(60));
                }

                if is_pomo {
                    let phase_lbl = match self.pomo_phase {
                        PomoPhase::Work => "FOCUS SESSION",
                        PomoPhase::ShortBreak => "SHORT BREAK",
                        PomoPhase::LongBreak => "LONG BREAK",
                    };
                    ui.caption(
                        &format!("{phase_lbl}  ·  #{}", self.pomo_completed + 1),
                        Rect::new(right.x, right.y - 4.0, (right.w - 64.0).max(40.0), 14.0),
                    );
                    let skip_r = Rect::new(right.right() - 58.0, right.y - 6.0, 58.0, 18.0);
                    if ui.pill_button(
                        skip_r,
                        "Skip",
                        Some(Icon::Next),
                        ButtonStyle::filled(Color::white(0.08)).fg(palette::TEXT_DIM),
                    ) {
                        self.skip_pomo_phase();
                    }
                    let phases = [
                        ("Work", PomoPhase::Work, self.pomo_work_min),
                        ("Short Break", PomoPhase::ShortBreak, self.pomo_break_min),
                        ("Long Break", PomoPhase::LongBreak, self.pomo_long_break_min),
                    ];
                    for (i, (name, ph, mins)) in phases.iter().enumerate() {
                        let b = Rect::new(right.x, right.y + 16.0 + i as f32 * 34.0, right.w, 28.0);
                        let active_ph = self.pomo_phase == *ph;
                        let st = if active_ph {
                            ButtonStyle::filled(POMO_COLOR.with_a(0.22)).fg(POMO_COLOR)
                        } else {
                            ButtonStyle::filled(Color::white(0.08)).fg(palette::TEXT_DIM)
                        };
                        if ui.pill_button(b, &format!("{name} ({mins:.0}m)"), None, st) {
                            self.start_pomo_phase(*ph);
                        }
                    }
                } else {
                    ui.caption("PRESETS", Rect::new(right.x, right.y - 4.0, right.w, 14.0));
                    let cols = 4usize;
                    let gap = 8.0;
                    let cw = (right.w - gap * (cols as f32 - 1.0)) / cols as f32;
                    let ch = 30.0;
                    for (i, m) in self.presets.clone().iter().take(8).enumerate() {
                        let (cxi, cyi) = ((i % cols) as f32, (i / cols) as f32);
                        let b = Rect::new(right.x + cxi * (cw + gap), right.y + 16.0 + cyi * (ch + gap), cw, ch);
                        let label = if *m >= 60 && m.is_multiple_of(60) {
                            format!("{}h", m / 60)
                        } else if cw < 60.0 {
                            format!("{m}m")
                        } else {
                            format!("{m} min")
                        };
                        if ui.pill_button(b, &label, None, ButtonStyle::filled(Color::white(0.09))) {
                            self.start(Duration::from_secs(*m as u64 * 60));
                        }
                    }
                }
            }
            Mode::Stopwatch => {
                let running = self.sw_start.is_some();
                let color = if self.sw_active() { SW_COLOR } else { palette::TEXT };
                ui.p.text(
                    &fmt_stopwatch(self.sw_elapsed(), true),
                    Rect::new(left.x, left.y - 2.0, left.w, 56.0),
                    &TextStyle::new(44.0, color).semibold().display(),
                );
                let by = left.bottom() - bh;
                let main = Rect::new(left.x, by, 96.0, bh);
                let (label, icon) = if running { ("Stop", Icon::Pause) } else { ("Start", Icon::Play) };
                if ui.pill_button(main, label, Some(icon), ButtonStyle::filled(SW_COLOR.with_a(0.22)).fg(SW_COLOR)) {
                    self.sw_toggle();
                }
                let lap_btn = Rect::new(main.right() + 8.0, by, bh, bh);
                if ui.icon_button(lap_btn, Icon::Plus, ButtonStyle::filled(Color::white(0.1)).scale(0.44))
                    && (running || self.sw_active())
                {
                    self.sw_lap();
                }
                let reset = Rect::new(lap_btn.right() + 8.0, by, bh, bh);
                if ui.icon_button(reset, Icon::Refresh, ButtonStyle::filled(Color::white(0.1)).scale(0.44)) {
                    self.sw_reset();
                }

                // Right column: Laps
                ui.caption(&format!("LAPS ({})", self.sw_laps.len()), Rect::new(right.x, right.y - 4.0, right.w, 14.0));
                if self.sw_laps.is_empty() {
                    ui.p.fill_rounded(Rect::new(right.x, right.y + 16.0, right.w, right.h - 16.0), 10.0, palette::CARD);
                    ui.p.text(
                        "Click + to record a lap",
                        Rect::new(right.x, right.y + 16.0, right.w, right.h - 16.0),
                        &TextStyle::new(11.5, palette::TEXT_FAINT).center(),
                    );
                } else {
                    let show = self.sw_laps.len().min(3);
                    let start = self.sw_laps.len() - show;
                    for (row_i, (i, (tot, split))) in self.sw_laps[start..].iter().enumerate().rev().enumerate() {
                        let lap_num = start + i + 1;
                        let r_lap = Rect::new(right.x, right.y + 16.0 + row_i as f32 * 28.0, right.w, 24.0);
                        ui.p.fill_rounded(r_lap, 7.0, palette::CARD);
                        ui.p.text(
                            &format!("#{lap_num}"),
                            Rect::new(r_lap.x + 10.0, r_lap.y, 34.0, r_lap.h),
                            &TextStyle::new(11.0, SW_COLOR).mono().semibold(),
                        );
                        ui.p.text(
                            &format!("+{}", fmt_stopwatch(*split, true)),
                            Rect::new(r_lap.x + 48.0, r_lap.y, 84.0, r_lap.h),
                            &TextStyle::new(11.0, palette::TEXT_DIM).mono(),
                        );
                        ui.p.text(
                            &fmt_stopwatch(*tot, true),
                            Rect::new(r_lap.right() - 86.0, r_lap.y, 76.0, r_lap.h),
                            &TextStyle::new(11.5, palette::TEXT).mono().right(),
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting() {
        assert_eq!(fmt_countdown(Duration::from_millis(299_100)), "5:00");
        assert_eq!(fmt_countdown(Duration::from_secs(3725)), "1:02:05");
        assert_eq!(fmt_stopwatch(Duration::from_millis(83_450), true), "1:23.4");
    }
}
