//! Now playing — Windows Global System Media Transport Controls (the same
//! source the Windows volume flyout uses). Works with Spotify, browsers,
//! Media Player, VLC, ... anything that integrates with SMTC.
//!
//! A worker thread owns the WinRT session manager, subscribes to its
//! events and pushes immutable snapshots to the UI thread.

use std::any::Any;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Media::MediaPlaybackAutoRepeatMode;
use windows::Storage::Streams::DataReader;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows_future::IAsyncOperation;

use super::{Activity, CardSize, Cx, Module, ModuleId, Peek, Slot, SystemEvent};
use crate::bus::Bus;
use crate::gfx::{image, Icon, ImageData, TextStyle};
use crate::sys::clip;
use crate::ui::{ButtonStyle, Ui};
use crate::util::{format_duration, palette, truncate_chars, Color, Rect, SendHwnd};

const ID: ModuleId = "media";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    fn from_win(mode: MediaPlaybackAutoRepeatMode) -> Self {
        match mode {
            MediaPlaybackAutoRepeatMode::List => Self::All,
            MediaPlaybackAutoRepeatMode::Track => Self::One,
            _ => Self::Off,
        }
    }

    fn to_win(self) -> MediaPlaybackAutoRepeatMode {
        match self {
            Self::Off => MediaPlaybackAutoRepeatMode::None,
            Self::All => MediaPlaybackAutoRepeatMode::List,
            Self::One => MediaPlaybackAutoRepeatMode::Track,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::All => "All",
            Self::One => "1",
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Snapshot {
    active: bool,
    aumid: String,
    app: String,
    sessions: Vec<(String, String)>,
    title: String,
    artist: String,
    playing: bool,
    /// Position at `stamp`, seconds.
    position: f64,
    duration: f64,
    can_seek: bool,
    can_next: bool,
    can_prev: bool,
    shuffle: bool,
    repeat: RepeatMode,
    can_shuffle: bool,
    can_repeat: bool,
    art: Option<ImageData>,
}

enum Cmd {
    Refresh,
    PlayPause,
    Next,
    Prev,
    Seek(f64),
    ToggleShuffle,
    CycleRepeat,
    SwitchSession(usize),
    Quit,
}

pub struct Media {
    snap: Snapshot,
    stamp: Instant,
    tx: Option<Sender<Cmd>>,
    paused_at: Option<Instant>,
    expanded: bool,
    visible_page: bool,
    progress_ms: u64,
    linger: Duration,
    first: bool,
    /// Optimistic UI state after a click, until the worker confirms.
    pending_playing: Option<(bool, Instant)>,
    hwnd: SendHwnd,
    scrub_frac: Option<f32>,
    copied_at: Option<Instant>,
}

impl Media {
    pub fn new() -> Self {
        Self {
            snap: Snapshot::default(),
            stamp: Instant::now(),
            tx: None,
            paused_at: None,
            expanded: false,
            visible_page: false,
            progress_ms: 500,
            linger: Duration::from_secs(20),
            first: true,
            pending_playing: None,
            hwnd: SendHwnd::new(Default::default()),
            scrub_frac: None,
            copied_at: None,
        }
    }

    fn send(&self, c: Cmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(c);
        }
    }

    fn playing(&self) -> bool {
        match self.pending_playing {
            Some((p, t)) if t.elapsed() < Duration::from_millis(1500) => p,
            _ => self.snap.playing,
        }
    }

    fn position(&self) -> f64 {
        let mut p = self.snap.position;
        if self.snap.playing {
            p += self.stamp.elapsed().as_secs_f64();
        }
        if self.snap.duration > 0.0 {
            p = p.min(self.snap.duration);
        }
        p.max(0.0)
    }

    fn visible(&self) -> bool {
        self.snap.active && (self.playing() || self.paused_at.is_some_and(|t| t.elapsed() < self.linger))
    }

    fn accent(&self) -> Color {
        self.snap.art.as_ref().and_then(|a| a.accent).unwrap_or(Color::white(0.9))
    }

    fn toggle(&mut self) {
        let p = !self.playing();
        self.pending_playing = Some((p, Instant::now()));
        self.send(Cmd::PlayPause);
    }
}

impl Module for Media {
    fn id(&self) -> ModuleId {
        ID
    }
    fn title(&self) -> &str {
        "Media"
    }
    fn icon(&self) -> Icon {
        Icon::Music
    }

    fn start(&mut self, cx: &mut Cx) {
        self.hwnd = cx.hwnd;
        self.linger = Duration::from_secs(cx.cfg.media.linger_after_pause_secs as u64);
        let (tx, rx) = channel();
        let bus = cx.bus.clone();
        let tx2 = tx.clone();
        let _ = std::thread::Builder::new().name("media".into()).spawn(move || worker(rx, tx2, bus));
        self.tx = Some(tx);
    }

    fn stop(&mut self) {
        self.send(Cmd::Quit);
        self.tx = None;
        self.snap = Snapshot::default();
        self.scrub_frac = None;
        self.copied_at = None;
    }

    fn on_message(&mut self, msg: Box<dyn Any + Send>, cx: &mut Cx) {
        let Ok(s) = msg.downcast::<Snapshot>() else { return };
        let s = *s;
        let track_changed = s.title != self.snap.title || s.artist != self.snap.artist;
        if self.snap.playing && !s.playing {
            self.paused_at = Some(Instant::now());
        }
        if s.playing {
            self.paused_at = None;
        }
        if !self.first
            && track_changed
            && s.active
            && s.playing
            && !s.title.is_empty()
            && cx.cfg.media.peek_on_track_change
            && !self.expanded
        {
            let p = Peek::new(
                Icon::Music,
                s.art.as_ref().and_then(|a| a.accent).unwrap_or(palette::PINK),
                &s.title,
                &s.artist,
            )
            .image(s.art.clone())
            .key("media")
            .duration_ms(3000);
            cx.fx.peek(p);
        }
        self.first = false;
        // Keep the optimistic play/pause icon until the player confirms the
        // change; snapshots read right after the click are often stale and
        // would make the icon flicker (pause → play → pause → play).
        if let Some((want, at)) = self.pending_playing {
            if s.playing == want || at.elapsed() > Duration::from_millis(1500) {
                self.pending_playing = None;
            }
        }
        if !s.active || !s.can_seek {
            self.scrub_frac = None;
        }
        cx.fx.redraw = self.visible_page
            || track_changed
            || self.snap.active != s.active
            || self.snap.playing != s.playing
            || self.snap.art.as_ref().map(|a| a.id) != s.art.as_ref().map(|a| a.id);
        self.snap = s;
        self.stamp = Instant::now();
    }

    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {
        match ev {
            SystemEvent::Page(page) => {
                self.visible_page = matches!(page, Some("home" | ID));
                self.progress_ms = if cx.cfg.general.lightweight || cx.cfg.appearance.reduced_motion {
                    1000
                } else if *page == Some(ID) {
                    250
                } else {
                    500
                };
            }
            SystemEvent::Expanded(e) => {
                self.expanded = *e;
                if !*e {
                    self.scrub_frac = None;
                }
            }
            SystemEvent::ConfigReloaded => {
                self.linger = Duration::from_secs(cx.cfg.media.linger_after_pause_secs as u64)
            }
            SystemEvent::Command { verb, .. } => match verb.as_str() {
                "playpause" | "play" | "pause" => self.toggle(),
                "next" => self.send(Cmd::Next),
                "prev" | "previous" => self.send(Cmd::Prev),
                _ => {}
            },
            _ => {}
        }
    }

    fn next_tick(&self) -> Option<Instant> {
        if self.visible_page && self.snap.active && self.snap.playing {
            return Some(Instant::now() + Duration::from_millis(self.progress_ms));
        }
        // when the paused linger expires the activity disappears
        self.paused_at.map(|t| t + self.linger).filter(|t| *t > Instant::now())
    }

    fn on_tick(&mut self, cx: &mut Cx) {
        cx.fx.redraw = true;
    }

    fn activity(&self) -> Option<Activity> {
        if !self.visible() {
            return None;
        }
        let left = match &self.snap.art {
            Some(img) => Slot::Image(img.clone()),
            None => Slot::Icon(Icon::Music, self.accent()),
        };
        Some(Activity {
            priority: if self.playing() { 50 } else { 10 },
            left,
            right: Slot::Bars { color: self.accent(), playing: self.playing() },
            wing: 1.05,
            page: None,
        })
    }

    fn card(&self) -> Option<CardSize> {
        if self.snap.active {
            Some(CardSize::Large)
        } else {
            None
        }
    }

    fn draw_card(&mut self, ui: &mut Ui, r: Rect) {
        ui.card(r, false);
        let accent = self.accent().brighten_for_dark();
        ui.p.fill_rounded(r, 14.0, accent.with_a(0.09));
        let pad = 12.0;
        let art_s = (r.h - 2.0 * pad).min((r.w - 172.0).max(0.0));
        let art = Rect::new(r.x + pad, r.cy() - art_s * 0.5, art_s, art_s);
        if art_s >= 54.0 {
            match &self.snap.art {
                Some(img) => ui.p.image(img, art, 14.0, 1.0),
                None => {
                    ui.p.fill_rounded(art, 14.0, Color::white(0.08));
                    ui.p.icon(Icon::Music, art.center_square(art_s * 0.4), palette::TEXT_FAINT);
                }
            }
        }
        let start = if art_s >= 54.0 { art.right() + 14.0 } else { r.x + pad };
        let col = Rect::new(start, r.y + pad, r.right() - start - pad, r.h - 2.0 * pad);
        let title = if self.snap.title.is_empty() { "Unknown title" } else { &self.snap.title };
        ui.p.text(title, Rect::new(col.x, col.y + 2.0, col.w, 20.0), &TextStyle::new(14.5, palette::TEXT).semibold());
        let sub = if !self.snap.artist.is_empty() {
            self.snap.artist.clone()
        } else if self.snap.app != title {
            self.snap.app.clone()
        } else {
            String::new()
        };
        ui.p.text(&sub, Rect::new(col.x, col.y + 22.0, col.w, 18.0), &TextStyle::new(12.5, palette::TEXT_DIM));

        // progress
        let bar_y = col.y + 53.0;
        let pos = self.position();
        let dur = self.snap.duration;
        let bar = Rect::new(col.x, bar_y, col.w, 4.0);
        let frac = if dur > 0.0 { (pos / dur) as f32 } else { 0.0 };
        let hit = bar.inset_xy(0.0, -8.0);
        let hover = self.snap.can_seek && dur > 0.0 && ui.hovered(hit);
        let bar_draw = if hover { Rect::new(bar.x, bar.y - 1.0, bar.w, 6.0) } else { bar };
        ui.progress(bar_draw, frac, accent);
        if self.snap.can_seek && dur > 0.0 {
            if let Some(f) = ui.clicked_at(hit) {
                let target = f as f64 * dur;
                self.snap.position = target;
                self.stamp = Instant::now();
                self.send(Cmd::Seek(target));
            }
        }
        if dur > 0.0 {
            let ts = TextStyle::new(10.5, palette::TEXT_FAINT).display();
            ui.p.text(&format_duration(pos), Rect::new(col.x, bar_y + 7.0, 60.0, 14.0), &ts);
            ui.p.text(
                &format!("-{}", format_duration(dur - pos)),
                Rect::new(col.right() - 60.0, bar_y + 7.0, 60.0, 14.0),
                &ts.right(),
            );
        }

        // transport controls
        let cy = col.bottom() - 17.0;
        let big = 36.0;
        let small = 30.0;
        let cx = col.cx();
        let style = ButtonStyle::default().scale(0.5);
        let prev = Rect::centered(cx - big * 0.5 - 14.0 - small * 0.5, cy, small, small);
        let play = Rect::centered(cx, cy, big, big);
        let next = Rect::centered(cx + big * 0.5 + 14.0 + small * 0.5, cy, small, small);
        let dim = |on: bool| if on { palette::TEXT } else { palette::TEXT_FAINT };
        if ui.icon_button(prev, Icon::Prev, style.fg(dim(self.snap.can_prev))) {
            self.send(Cmd::Prev);
        }
        let pp = if self.playing() { Icon::Pause } else { Icon::Play };
        if ui.icon_button(play, pp, ButtonStyle::default().scale(0.56)) {
            self.toggle();
        }
        if ui.icon_button(next, Icon::Next, style.fg(dim(self.snap.can_next))) {
            self.send(Cmd::Next);
        }
    }

    fn has_page(&self) -> bool {
        true
    }

    fn page_height(&self, _width: f32) -> f32 {
        172.0
    }

    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {
        let header_h = 22.0;
        let mut caption_w = r.w;

        // Multi-session switcher pill on the top-right when > 1 session exists.
        if self.snap.sessions.len() > 1 {
            let n = self.snap.sessions.len();
            let active_idx = self.snap.sessions.iter().position(|(aumid, _)| aumid == &self.snap.aumid).unwrap_or(0);
            let app_name = self
                .snap
                .sessions
                .get(active_idx)
                .map(|(_, name)| name.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Player");
            let label = format!("{}/{} {}", active_idx + 1, n, truncate_chars(app_name, 14));
            let label_style = TextStyle::new(11.0, palette::TEXT).medium().center();
            let (tw, _) = ui.p.measure(&label, &label_style);
            let mid_w = (tw + 14.0).clamp(56.0, 156.0);
            let btn_w = 20.0;
            let total_w = btn_w * 2.0 + mid_w;
            let pill_r = Rect::new(r.right() - total_w, r.y, total_w, header_h);
            caption_w = (pill_r.x - r.x - 10.0).max(80.0);

            ui.p.fill_rounded(pill_r, 11.0, Color::white(0.08));
            let prev_r = Rect::new(pill_r.x, pill_r.y, btn_w, header_h);
            let mid_r = Rect::new(prev_r.right(), pill_r.y, mid_w, header_h);
            let next_r = Rect::new(mid_r.right(), pill_r.y, btn_w, header_h);

            let arrow_style = TextStyle::new(11.5, palette::TEXT_DIM).semibold().center();
            if ui.hovered(prev_r) {
                ui.hot = true;
                ui.p.fill_rounded(prev_r, 11.0, Color::white(0.12));
            }
            ui.p.text("<", prev_r, &arrow_style);
            if ui.clicked(prev_r) {
                self.send(Cmd::SwitchSession((active_idx + n - 1) % n));
            }

            if ui.hovered(mid_r) {
                ui.hot = true;
                ui.p.fill_rounded(mid_r, 8.0, Color::white(0.08));
            }
            ui.p.text(&label, mid_r, &label_style);
            if ui.clicked(mid_r) {
                self.send(Cmd::SwitchSession((active_idx + 1) % n));
            }

            if ui.hovered(next_r) {
                ui.hot = true;
                ui.p.fill_rounded(next_r, 11.0, Color::white(0.12));
            }
            ui.p.text(">", next_r, &arrow_style);
            if ui.clicked(next_r) {
                self.send(Cmd::SwitchSession((active_idx + 1) % n));
            }
        }

        let header_txt = if self.snap.active {
            let app = if self.snap.app.is_empty() { "Player" } else { &self.snap.app };
            format!("NOW PLAYING  \u{00B7}  {app}")
        } else {
            "MEDIA PLAYERS  \u{00B7}  NO ACTIVE STREAM".to_string()
        };
        ui.caption(&header_txt, Rect::new(r.x, r.y + 3.0, caption_w, 16.0));

        let body_y = r.y + header_h + 8.0;
        let body_h = (r.bottom() - body_y).max(0.0);
        if !self.snap.active {
            ui.empty_state(Rect::new(r.x, body_y, r.w, body_h), Icon::Music, "No active media session");
            return;
        }

        let accent = self.accent().brighten_for_dark();
        let art_s = body_h.min(158.0).min(r.w - 276.0);
        let art = Rect::new(r.x, body_y + (body_h - art_s) * 0.5, art_s, art_s);
        match &self.snap.art {
            Some(img) => ui.p.image(img, art, 14.0, 1.0),
            None => {
                ui.p.fill_rounded(art, 14.0, Color::white(0.08));
                ui.p.icon(Icon::Music, art.center_square(art_s * 0.4), palette::TEXT_FAINT);
            }
        }

        let col_x = art.right() + 16.0;
        let col = Rect::new(col_x, body_y, (r.right() - col_x).max(160.0), body_h);

        // Quick action pills on the top-right of the detail column.
        let copy_r = Rect::new(col.right() - 26.0, body_y, 26.0, 24.0);
        let copied = self.copied_at.is_some_and(|t| t.elapsed() < Duration::from_millis(1500));
        let copy_style = ButtonStyle::filled(Color::white(0.08))
            .fg(if copied { palette::GREEN } else { palette::TEXT_DIM })
            .radius(12.0)
            .scale(0.56);
        if ui.icon_button(copy_r, if copied { Icon::Check } else { Icon::Copy }, copy_style) {
            let copy_text = match (self.snap.artist.trim(), self.snap.title.trim()) {
                ("", "") => String::new(),
                ("", t) => t.to_string(),
                (a, "") => a.to_string(),
                (a, t) => format!("{a} - {t}"),
            };
            if !copy_text.is_empty() && clip::set_text(self.hwnd.hwnd(), &copy_text) {
                self.copied_at = Some(Instant::now());
            }
        }

        let ask_w = 76.0;
        let ask_r = Rect::new(copy_r.x - 6.0 - ask_w, body_y, ask_w, 24.0);
        let title = if self.snap.title.is_empty() { "Unknown title" } else { &self.snap.title };
        let artist = if self.snap.artist.is_empty() { "Unknown artist" } else { &self.snap.artist };
        if ui.pill_button(ask_r, "Ask AI", Some(Icon::Sparkle), ButtonStyle::filled(accent.with_a(0.18)).fg(accent)) {
            ui.fx.commands.push(("ask".into(), vec![format!("Tell me about the song {} by {}", title, artist)]));
        }

        let title_w = (ask_r.x - col.x - 10.0).max(60.0);
        ui.p.text(
            title,
            Rect::new(col.x, body_y + 1.0, title_w, 22.0),
            &TextStyle::new(15.5, palette::TEXT).semibold(),
        );
        let sub = if !self.snap.artist.is_empty() {
            self.snap.artist.as_str()
        } else if self.snap.app != title {
            self.snap.app.as_str()
        } else {
            ""
        };
        ui.p.text(sub, Rect::new(col.x, body_y + 25.0, col.w, 18.0), &TextStyle::new(12.5, palette::TEXT_DIM));

        // Interactive smooth timeline scrub bar.
        let bar_y = body_y + 56.0;
        let pos = self.position();
        let dur = self.snap.duration;
        let bar = Rect::new(col.x, bar_y, col.w, 5.0);
        let hit = bar.inset_xy(0.0, -9.0);
        let seekable = self.snap.can_seek && dur > 0.0;
        let hover = seekable && ui.hovered(hit);
        if hover {
            ui.hot = true;
        }
        if seekable && ui.interactive {
            if ui.input.down.is_some_and(|(dx, dy)| hit.contains(dx, dy)) {
                if let Some((mx, _)) = ui.input.mouse {
                    self.scrub_frac = Some(((mx - bar.x) / bar.w).clamp(0.0, 1.0));
                    ui.hot = true;
                }
            } else if ui.input.down.is_none() {
                if let Some(f) = ui.clicked_at(hit) {
                    self.scrub_frac = None;
                    let target = f as f64 * dur;
                    self.snap.position = target;
                    self.stamp = Instant::now();
                    self.send(Cmd::Seek(target));
                } else if let Some(f) = self.scrub_frac.take() {
                    let target = f as f64 * dur;
                    self.snap.position = target;
                    self.stamp = Instant::now();
                    self.send(Cmd::Seek(target));
                }
            }
        } else {
            self.scrub_frac = None;
        }

        let frac = self.scrub_frac.unwrap_or_else(|| if dur > 0.0 { (pos / dur) as f32 } else { 0.0 }).clamp(0.0, 1.0);
        let display_pos = if self.scrub_frac.is_some() { frac as f64 * dur } else { pos };
        let active_bar = hover || self.scrub_frac.is_some();
        let bar_draw = if active_bar { Rect::new(bar.x, bar.y - 1.0, bar.w, 7.0) } else { bar };
        ui.progress(bar_draw, frac, accent);
        if active_bar {
            let thumb = Rect::centered(bar.x + bar.w * frac, bar.cy(), 11.0, 11.0);
            ui.p.fill_rounded(thumb, 5.5, Color::white(0.98));
        }

        if dur > 0.0 {
            let ts = TextStyle::new(10.5, palette::TEXT_FAINT).display();
            ui.p.text(&format_duration(display_pos), Rect::new(col.x, bar_y + 10.0, 64.0, 14.0), &ts);
            ui.p.text(
                &format!("-{}", format_duration((dur - display_pos).max(0.0))),
                Rect::new(col.right() - 64.0, bar_y + 10.0, 64.0, 14.0),
                &ts.right(),
            );
        }

        // Bottom transport row: Shuffle pill, Prev, Play/Pause, Next, Repeat pill.
        let cy = body_y + body_h - 19.0;
        let pill_h = 26.0;
        let shuf_r = Rect::new(col.x, cy - pill_h * 0.5, 56.0, pill_h);
        let shuf_style = if self.snap.shuffle {
            ButtonStyle::filled(accent.with_a(0.24)).fg(accent)
        } else {
            ButtonStyle::filled(Color::white(0.06)).fg(if self.snap.can_shuffle {
                palette::TEXT_DIM
            } else {
                palette::TEXT_FAINT
            })
        };
        if ui.pill_button(shuf_r, "Shuf", None, shuf_style) {
            self.send(Cmd::ToggleShuffle);
        }

        let big = 38.0;
        let small = 32.0;
        let cx = col.cx();
        let style = ButtonStyle::default().scale(0.5);
        let prev = Rect::centered(cx - big * 0.5 - 12.0 - small * 0.5, cy, small, small);
        let play = Rect::centered(cx, cy, big, big);
        let next = Rect::centered(cx + big * 0.5 + 12.0 + small * 0.5, cy, small, small);
        let dim = |on: bool| if on { palette::TEXT } else { palette::TEXT_FAINT };
        if ui.icon_button(prev, Icon::Prev, style.fg(dim(self.snap.can_prev))) {
            self.send(Cmd::Prev);
        }
        let pp = if self.playing() { Icon::Pause } else { Icon::Play };
        if ui.icon_button(play, pp, ButtonStyle::filled(Color::white(0.14)).fg(palette::TEXT).scale(0.54)) {
            self.toggle();
        }
        if ui.icon_button(next, Icon::Next, style.fg(dim(self.snap.can_next))) {
            self.send(Cmd::Next);
        }

        let rep_w = 58.0;
        let rep_r = Rect::new(col.right() - rep_w, cy - pill_h * 0.5, rep_w, pill_h);
        let rep_style = if self.snap.repeat != RepeatMode::Off {
            ButtonStyle::filled(accent.with_a(0.24)).fg(accent)
        } else {
            ButtonStyle::filled(Color::white(0.06)).fg(if self.snap.can_repeat {
                palette::TEXT_DIM
            } else {
                palette::TEXT_FAINT
            })
        };
        if ui.pill_button(rep_r, self.snap.repeat.label(), Some(Icon::Refresh), rep_style) {
            self.send(Cmd::CycleRepeat);
        }
    }
}

// ---------------------------------------------------------------------------
// Worker
// ---------------------------------------------------------------------------

fn worker(rx: Receiver<Cmd>, tx: Sender<Cmd>, bus: Bus) {
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let mgr = match Manager::RequestAsync().and_then(|op| op.join()) {
        Ok(m) => m,
        Err(e) => {
            crate::log!("media: session manager unavailable: {e}");
            return;
        }
    };
    let ev_tx = tx.clone();
    let _ = mgr.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = ev_tx.send(Cmd::Refresh);
        Ok(())
    }));
    let ev_tx = tx.clone();
    let _ = mgr.SessionsChanged(&TypedEventHandler::new(move |_, _| {
        let _ = ev_tx.send(Cmd::Refresh);
        Ok(())
    }));

    let mut session: Option<(Session, [i64; 3])> = None;
    let mut selected_aumid: Option<String> = None;
    let mut last_key = String::new();
    let mut last_art: Option<ImageData> = None;
    let mut refresh = true;

    loop {
        if refresh {
            refresh = false;
            let all = collect_sessions(&mgr);
            // Prefer selected_aumid if still present in GetSessions(); otherwise fall back to GetCurrentSession().
            let current = if let Some(ref wanted) = selected_aumid {
                if let Some((s, _, _)) = all.iter().find(|(_, aumid, _)| aumid == wanted) {
                    Some(s.clone())
                } else {
                    selected_aumid = None;
                    mgr.GetCurrentSession().ok()
                }
            } else {
                mgr.GetCurrentSession().ok()
            };
            let same = match (&session, &current) {
                (Some((a, _)), Some(b)) => a == b,
                (None, None) => true,
                _ => false,
            };
            if !same {
                unbind_session(&mut session);
                last_key.clear();
                last_art = None;
                if let Some(s) = current {
                    let t0 = s.MediaPropertiesChanged(&refresh_handler(&tx)).unwrap_or(0);
                    let t1 = s.PlaybackInfoChanged(&refresh_handler(&tx)).unwrap_or(0);
                    let t2 = s.TimelinePropertiesChanged(&refresh_handler(&tx)).unwrap_or(0);
                    session = Some((s, [t0, t1, t2]));
                }
            }
            let sessions: Vec<(String, String)> = all.into_iter().map(|(_, aumid, app)| (aumid, app)).collect();
            let mut snap = match &session {
                Some((s, _)) => read_snapshot(s, &mut last_key, &mut last_art),
                None => {
                    last_key.clear();
                    last_art = None;
                    Snapshot::default()
                }
            };
            snap.sessions = sessions;
            bus.to_module(ID, snap);
        }

        // wait for the next event / command; coalesce bursts of events
        let cmd = match rx.recv() {
            Ok(c) => c,
            Err(_) => {
                unbind_session(&mut session);
                return;
            }
        };
        let mut cmds = vec![cmd];
        loop {
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(c) => cmds.push(c),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    unbind_session(&mut session);
                    return;
                }
            }
        }
        for c in cmds {
            let s = session.as_ref().map(|(s, _)| s);
            match c {
                Cmd::Refresh => refresh = true,
                Cmd::Quit => {
                    unbind_session(&mut session);
                    return;
                }
                Cmd::PlayPause => {
                    if let Some(s) = s {
                        let _ = s.TryTogglePlayPauseAsync().and_then(|o| o.join());
                    }
                    refresh = true;
                }
                Cmd::Next => {
                    if let Some(s) = s {
                        let _ = s.TrySkipNextAsync().and_then(|o| o.join());
                    }
                }
                Cmd::Prev => {
                    if let Some(s) = s {
                        let _ = s.TrySkipPreviousAsync().and_then(|o| o.join());
                    }
                }
                Cmd::Seek(secs) => {
                    if let Some(s) = s {
                        let ticks = (secs * 10_000_000.0) as i64;
                        let _ = s.TryChangePlaybackPositionAsync(ticks).and_then(|o| o.join());
                    }
                    refresh = true;
                }
                Cmd::ToggleShuffle => {
                    if let Some(s) = s {
                        let cur = s
                            .GetPlaybackInfo()
                            .ok()
                            .and_then(|info| info.IsShuffleActive().ok())
                            .and_then(|r| r.Value().ok())
                            .unwrap_or(false);
                        let _ = s.TryChangeShuffleActiveAsync(!cur).and_then(|o| o.join());
                    }
                    refresh = true;
                }
                Cmd::CycleRepeat => {
                    if let Some(s) = s {
                        let cur = s
                            .GetPlaybackInfo()
                            .ok()
                            .and_then(|info| info.AutoRepeatMode().ok())
                            .and_then(|r| r.Value().ok())
                            .map(RepeatMode::from_win)
                            .unwrap_or(RepeatMode::Off);
                        let _ = s.TryChangeAutoRepeatModeAsync(cur.next().to_win()).and_then(|o| o.join());
                    }
                    refresh = true;
                }
                Cmd::SwitchSession(idx) => {
                    let list = collect_sessions(&mgr);
                    if let Some((_, aumid, _)) = list.get(idx) {
                        selected_aumid = Some(aumid.clone());
                    }
                    refresh = true;
                }
            }
        }
    }
}

fn unbind_session(session: &mut Option<(Session, [i64; 3])>) {
    if let Some((s, t)) = session.take() {
        let _ = s.RemoveMediaPropertiesChanged(t[0]);
        let _ = s.RemovePlaybackInfoChanged(t[1]);
        let _ = s.RemoveTimelinePropertiesChanged(t[2]);
    }
}

fn collect_sessions(mgr: &Manager) -> Vec<(Session, String, String)> {
    let mut out = Vec::new();
    if let Ok(list) = mgr.GetSessions() {
        let count = list.Size().unwrap_or(0);
        for i in 0..count {
            if let Ok(s) = list.GetAt(i) {
                let aumid = s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
                let app = friendly_app(&aumid);
                out.push((s, aumid, app));
            }
        }
    }
    out
}

fn refresh_handler<S, A>(tx: &Sender<Cmd>) -> TypedEventHandler<S, A>
where
    S: windows::core::RuntimeType + 'static,
    A: windows::core::RuntimeType + 'static,
{
    let t = tx.clone();
    TypedEventHandler::new(move |_, _| {
        let _ = t.send(Cmd::Refresh);
        Ok(())
    })
}

fn read_snapshot(s: &Session, last_key: &mut String, last_art: &mut Option<ImageData>) -> Snapshot {
    let mut snap = Snapshot { active: true, ..Default::default() };
    snap.aumid = s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
    snap.app = friendly_app(&snap.aumid);
    if let Ok(props) = s.TryGetMediaPropertiesAsync().and_then(|o| o.join()) {
        snap.title = props.Title().map(|h| h.to_string()).unwrap_or_default();
        snap.artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
        let key = format!("{}\u{1}{}\u{1}{}", snap.aumid, snap.title, snap.artist);
        if key != *last_key || last_art.is_none() {
            *last_art = props.Thumbnail().ok().and_then(|t| load_thumbnail(&t));
            *last_key = key;
        }
        snap.art = last_art.clone();
    }
    if let Ok(info) = s.GetPlaybackInfo() {
        snap.playing = info.PlaybackStatus().map(|st| st == Status::Playing).unwrap_or(false);
        snap.shuffle = info.IsShuffleActive().and_then(|r| r.Value()).unwrap_or(false);
        snap.repeat =
            info.AutoRepeatMode().and_then(|r| r.Value()).map(RepeatMode::from_win).unwrap_or(RepeatMode::Off);
        if let Ok(c) = info.Controls() {
            snap.can_next = c.IsNextEnabled().unwrap_or(false);
            snap.can_prev = c.IsPreviousEnabled().unwrap_or(false);
            snap.can_seek = c.IsPlaybackPositionEnabled().unwrap_or(false);
            snap.can_shuffle = c.IsShuffleEnabled().unwrap_or(false);
            snap.can_repeat = c.IsRepeatEnabled().unwrap_or(false);
        }
    }
    if let Ok(tl) = s.GetTimelineProperties() {
        let start = tl.StartTime().map(|t| t.Duration).unwrap_or(0);
        let end = tl.EndTime().map(|t| t.Duration).unwrap_or(0);
        let pos = tl.Position().map(|t| t.Duration).unwrap_or(0);
        snap.duration = ((end - start) as f64 / 1e7).max(0.0);
        let mut p = (pos - start) as f64 / 1e7;
        // The timeline is a snapshot from `LastUpdatedTime`; extrapolate.
        if snap.playing {
            if let Ok(updated) = tl.LastUpdatedTime() {
                let now = unsafe { GetSystemTimeAsFileTime() };
                let now = ((now.dwHighDateTime as i64) << 32) | now.dwLowDateTime as i64;
                let dt = (now - updated.UniversalTime) as f64 / 1e7;
                if (0.0..3600.0).contains(&dt) {
                    p += dt;
                }
            }
        }
        snap.position = p.max(0.0);
    }
    snap
}

fn load_thumbnail(r: &windows::Storage::Streams::IRandomAccessStreamReference) -> Option<ImageData> {
    let stream = r.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 || size > 16 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let op: IAsyncOperation<u32> = reader.LoadAsync(size).ok()?.cast().ok()?;
    let n = op.join().ok()?;
    let mut buf = vec![0u8; n as usize];
    reader.ReadBytes(&mut buf).ok()?;
    image::decode(&buf, 256).map(crop_letterbox)
}

/// Browser thumbnails are often 16:9 with the square cover in the middle
/// and flat bars on the sides; crop to the center square in that case.
fn crop_letterbox(img: ImageData) -> ImageData {
    let (w, h) = (img.width, img.height);
    if w <= h + h / 10 {
        return img;
    }
    let side = h;
    let x0 = (w - side) / 2;
    let mut out = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        let row = ((y * w + x0) * 4) as usize;
        out.extend_from_slice(&img.pixels[row..row + (side * 4) as usize]);
    }
    ImageData::from_pbgra(side, side, out)
}

fn friendly_app(aumid: &str) -> String {
    // Packaged apps: "Publisher.AppName_hash!EntryPoint" → use the package name.
    let s = aumid.split_once('!').map_or(aumid, |(pkg, _)| pkg);
    let s = s.trim_end_matches(".exe").trim_end_matches(".EXE");
    let s = s.split('_').next().unwrap_or(s);
    let s = s.rsplit('.').next().unwrap_or(s);
    let lower = s.to_ascii_lowercase();
    match lower.as_str() {
        "msedge" => "Microsoft Edge".into(),
        "chrome" => "Chrome".into(),
        "firefox" => "Firefox".into(),
        "spotify" | "spotifymusic" => "Spotify".into(),
        "zunemusic" | "mediaplayer" => "Media Player".into(),
        "vlc" => "VLC".into(),
        _ => {
            let mut c = s.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_mode_cycles_off_all_one() {
        assert_eq!(RepeatMode::Off.next(), RepeatMode::All);
        assert_eq!(RepeatMode::All.next(), RepeatMode::One);
        assert_eq!(RepeatMode::One.next(), RepeatMode::Off);
    }

    #[test]
    fn repeat_mode_winrt_roundtrip_and_labels() {
        for (mode, win, lbl) in [
            (RepeatMode::Off, MediaPlaybackAutoRepeatMode::None, "Off"),
            (RepeatMode::All, MediaPlaybackAutoRepeatMode::List, "All"),
            (RepeatMode::One, MediaPlaybackAutoRepeatMode::Track, "1"),
        ] {
            assert_eq!(mode.to_win(), win);
            assert_eq!(RepeatMode::from_win(win), mode);
            assert_eq!(mode.label(), lbl);
        }
    }

    #[test]
    fn friendly_app_parses_known_and_packaged_aumids() {
        assert_eq!(friendly_app("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(friendly_app("Spotify.exe"), "Spotify");
        assert_eq!(friendly_app("msedge.exe"), "Microsoft Edge");
        assert_eq!(friendly_app("CHROME.EXE"), "Chrome");
        assert_eq!(friendly_app("firefox.exe"), "Firefox");
        assert_eq!(friendly_app("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), "Media Player");
        assert_eq!(friendly_app("Microsoft.MediaPlayer_8wekyb3d8bbwe!App"), "Media Player");
        assert_eq!(friendly_app("vlc.exe"), "VLC");
        assert_eq!(friendly_app("brave.exe"), "Brave");
        assert_eq!(friendly_app(""), "");
    }

    #[test]
    fn idle_media_has_no_tick() {
        let m = Media::new();
        assert!(m.next_tick().is_none());
    }
}
