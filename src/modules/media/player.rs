use super::*;
use crate::{anim::Spring, gfx::Painter};
use windows::Win32::Media::Audio::{
    Endpoints::{IAudioEndpointVolume, IAudioMeterInformation},
    *,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

#[derive(Clone, Copy)]
pub struct Skin {
    pub tint: Color,
    pub accent: Color,
    pub blend: f32,
}
impl Default for Skin {
    fn default() -> Self {
        Self { tint: Color::hex(0x314463), accent: Color::hex(0x97d8ff), blend: 1. }
    }
}
impl Skin {
    fn from_art(art: Option<&ImageData>) -> Self {
        let Some(img) = art else { return Self::default() };
        let Some(base) = img.dominant else { return Self::default() };
        let accent = img.accent.unwrap_or(Color::white(1.)).lerp(Color::white(1.), 0.17);
        // Preserve the hue of deep covers even against a bright desktop.
        // Remove some neutral light before boosting the dominant color.
        let floor = base.r.min(base.g).min(base.b) * 0.65;
        let peak = base.r.max(base.g).max(base.b) - floor;
        let gain = (0.48 / peak.max(0.01)).min(2.4);
        let channel = |v: f32| (v - floor) * gain;
        let tint = Color::rgba(channel(base.r), channel(base.g), channel(base.b), 1.);
        Self { accent, tint: tint.lerp(accent, 0.13), blend: 1. }
    }
    pub fn surface(&self, blur: bool, opacity: f32) -> Color {
        let color = Color::hex(0x090b11).lerp(self.tint, 0.30);
        color.with_a(if blur { (opacity * 0.79).clamp(0.44, 0.96) } else { 1. })
    }
    pub fn rim(&self, p: &Painter, r: Rect, radius: f32, floating: bool, amount: f32) {
        let shape = if floating { r } else { Rect::new(r.x, r.y - radius, r.w, r.h + radius) };
        p.push_clip(r);
        p.tint(shape, radius, self.tint.with_a(0.22 * amount), Color::white(0.013 * amount));
        if radius > 2. && shape.w > 5. && shape.h > 5. {
            p.glass_edge(shape.inset(0.65), radius - 0.65, amount);
            p.stroke_rounded(shape.inset(1.95), radius - 1.95, 1., Color::black(0.12 * amount));
        }
        p.pop_clip();
    }
}

pub(super) struct Motion {
    at: Instant,
    old: Skin,
    current: Skin,
    prior: Option<ImageData>,
    hover: [[Spring; 3]; 2],
    play: [Spring; 2],
    drag: [Spring; 2],
    drawn: [Instant; 2],
}
impl Default for Motion {
    fn default() -> Self {
        Self {
            at: Instant::now(),
            old: Skin::default(),
            current: Skin::default(),
            prior: None,
            hover: [[Spring::unit(0., 0.26, 0.78); 3]; 2],
            drag: [Spring::unit(0., 0.21, 0.78); 2],
            play: [Spring::unit(0., 0.29, 0.72); 2],
            drawn: [Instant::now(); 2],
        }
    }
}
impl Motion {
    pub(super) fn change(&mut self, old: &Snapshot, new: &Snapshot, now: Instant, reduce: bool) {
        self.old = self.skin(now, false);
        self.current = Skin::from_art(new.art.as_ref());
        self.prior = if reduce { None } else { old.art.clone() };
        self.at = now;
    }
    pub(super) fn compact_art(&self, img: &ImageData) -> Slot {
        let blend = if self.prior.is_some() { self.skin(Instant::now(), false).blend } else { 1. };
        let outgoing = self.prior.as_ref().filter(|_| blend < 1.).cloned();
        Slot::Image { current: img.clone(), outgoing, blend }
    }
    pub(super) fn skin(&self, now: Instant, reduce: bool) -> Skin {
        let t = (now.saturating_duration_since(self.at).as_secs_f32() / 0.48).min(1.);
        let blend = if reduce { 1. } else { t * t * (3. - 2. * t) };
        Skin {
            accent: self.old.accent.lerp(self.current.accent, blend),
            tint: self.old.tint.lerp(self.current.tint, blend),
            blend,
        }
    }
}

// Only connect to the render endpoint while the player is open. Prefer the
// active, unambiguous app session. Never open a microphone or record audio.
#[derive(Default)]
pub(super) struct Sound {
    volume: Option<IAudioEndpointVolume>,
    meter: Option<IAudioMeterInformation>,
    spectrum: Option<spectrum::Spectrum>,
    pub(super) refresh: Option<Instant>,
    sampled: Option<Instant>,
    level: f32,
    muted: bool,
    peak: f32,
}
fn spectrum_match(app: &str, exe: &str) -> bool {
    let exe = exe.to_ascii_lowercase();
    let Some(stem) = exe.strip_suffix(".exe") else {
        return false;
    };
    !stem.is_empty()
        && (app.eq_ignore_ascii_case(stem)
            || matches!((app, stem), ("Microsoft Edge", "msedge") | ("Media Player", "zunemusic" | "mediaplayer")))
}

unsafe fn app_meter(device: &IMMDevice, app: &str) -> Option<(u32, IAudioMeterInformation)> {
    if app.is_empty() {
        return None;
    }
    let mgr: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None).ok()?;
    let sessions = mgr.GetSessionEnumerator().ok()?;
    let mut found = None;
    for i in 0..sessions.GetCount().ok()? {
        let Ok(session) = sessions.GetSession(i) else { continue };
        if session.GetState().ok() != Some(AudioSessionStateActive) {
            continue;
        }
        let Ok(pid) = session.cast::<IAudioSessionControl2>().and_then(|c| c.GetProcessId()) else { continue };
        let Some(name) = crate::modules::apps::process_exe_name(pid) else { continue };
        if !friendly_app(&name).eq_ignore_ascii_case(app) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some((if spectrum_match(app, &name) { pid } else { 0 }, session.cast().ok()?));
    }
    found
}
impl Sound {
    fn sample(&mut self, now: Instant, app: &str, reactive: bool, spectrum: bool) {
        unsafe {
            if self.refresh.is_none_or(|t| now >= t) {
                let device = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .and_then(|e| e.GetDefaultAudioEndpoint(eRender, eMultimedia))
                    .ok();
                self.volume = device.as_ref().and_then(|d| d.Activate(CLSCTX_ALL, None).ok());
                let session = device.as_ref().filter(|_| reactive).and_then(|d| app_meter(d, app));
                let pid = session.as_ref().filter(|s| spectrum && s.0 != 0).map(|s| s.0);
                if self.spectrum.as_ref().map(|s| s.pid) != pid {
                    self.spectrum = pid.map(spectrum::Spectrum::start);
                }
                self.meter = session.map(|s| s.1);
                if reactive && std::env::var_os("DN_DEBUG").is_some() && self.refresh.is_none() {
                    crate::log!("media: app peak meter available={}", self.meter.is_some());
                }
                self.peak = 0.;
                self.refresh = Some(now + Duration::from_secs(4));
            }
            if self.sampled.is_none_or(|t| now >= t) {
                if let Some(vol) = &self.volume {
                    self.level = vol.GetMasterVolumeLevelScalar().unwrap_or_default();
                    self.muted = vol.GetMute().unwrap_or_default().as_bool();
                }
                self.sampled = Some(now + Duration::from_millis(450));
            }
            if reactive {
                if let Some(level) = self.meter.as_ref().and_then(|m| m.GetPeakValue().ok()) {
                    self.peak = level.clamp(0., 1.).sqrt().max(self.peak * 0.78);
                } else {
                    self.meter = None;
                    self.spectrum = None;
                }
            }
        }
    }
    fn draw(&mut self, ui: &mut Ui, r: Rect, accent: Color) {
        let icon = Rect::new(r.x, r.cy() - 14., 28., 28.);
        let bar = Rect::new(icon.right() + 6., r.cy() - 10., r.w - 40., 20.);
        let muted = self.muted || self.level <= 0.;
        let isolated = crate::window::isolated();
        if ui.icon_button(icon, if muted { Icon::Mute } else { Icon::Volume }, ButtonStyle::default().scale(0.62))
            && !isolated
        {
            if let Some(vol) = &self.volume {
                if unsafe { vol.SetMute(!self.muted, std::ptr::null()) }.is_ok() {
                    self.muted = !self.muted;
                }
            } else {
                self.refresh = None;
            }
        }
        if let Some(v) = ui.slider_fraction(bar) {
            if let Some(vol) = &self.volume {
                if !isolated
                    && (v - self.level).abs() > 0.001
                    && unsafe { vol.SetMasterVolumeLevelScalar(v, std::ptr::null()) }.is_ok()
                {
                    self.level = v;
                }
            }
        }
        let track = bar.inset_xy(0., 8.);
        let fill = if self.muted { 0. } else { self.level };
        ui.progress(track, fill, accent);
        if self.volume.is_some() {
            ui.p.fill_circle(bar.x + fill * bar.w, bar.cy(), if ui.hovered(bar) { 5. } else { 3.8 }, palette::TEXT);
        }
    }
}

fn timeline(ui: &mut Ui, bar: Rect, fraction: f32, accent: Color, amplitudes: [f32; 3], phase: f32, hover: bool) {
    let end = bar.x + bar.w * fraction.clamp(0., 1.);
    let y = bar.cy();
    if end < bar.right() {
        ui.p.line(end, y, bar.right(), y, 2.3, Color::white(0.26));
    }
    if end > bar.x {
        if let Some(g) = ui.p.path(|b| {
            b.move_to(bar.x, y);
            let n = ((end - bar.x) / 1.45).ceil() as usize;
            for i in 1..=n {
                let x = bar.x + (end - bar.x) * i as f32 / n as f32;
                let d = x - bar.x;
                let taper = ((end - x).min(d) / 7.).clamp(0., 1.);
                let mix = (2. * i as f32 / n as f32).clamp(0., 2.);
                let k = usize::from(mix >= 1.);
                let amplitude = amplitudes[k] + (amplitudes[k + 1] - amplitudes[k]) * (mix - k as f32);
                let h = amplitude * (0.79 + 0.21 * (d * 0.043 - phase * 0.33).sin());
                b.line_to(x, y + taper * h * (d * 0.304 - phase).sin());
            }
            b.end_open();
        }) {
            ui.p.stroke_path(&g, accent, if hover { 3.1 } else { 2.4 });
        }
    }
    ui.p.fill_circle(end, y, if hover { 5.6 } else { 3.6 }, accent);
}

fn artwork_swipe(art: Rect, down: (f32, f32), up: (f32, f32), snap: &Snapshot) -> Option<Cmd> {
    let (dx, dy) = (up.0 - down.0, up.1 - down.1);
    if !art.contains(down.0, down.1) || dx.abs() < 32. || dx.abs() < 1.5 * dy.abs() {
        return None;
    }
    match dx < 0. {
        true if snap.can_next => Some(Cmd::Next),
        false if snap.can_prev => Some(Cmd::Prev),
        _ => None,
    }
}

impl Media {
    pub(super) fn player(&mut self, ui: &mut Ui, r: Rect, small: bool) {
        let slot = usize::from(small);
        let reduced = ui.cfg.appearance.reduced_motion;
        let motion = !reduced && !ui.cfg.general.lightweight;
        let skin = self.motion.skin(ui.now, reduced);
        let accent = skin.accent;
        if skin.blend < 1. {
            ui.animate()
        } else {
            self.motion.prior = None;
        }
        let dt = ui.now.saturating_duration_since(self.motion.drawn[slot]).as_secs_f32().clamp(0.001, 0.032);
        self.motion.drawn[slot] = ui.now;
        let playing = self.playing();
        let press = &mut self.motion.play[slot];
        press.set_target(if playing { 1. } else { 0. });
        if reduced {
            press.snap(press.target)
        } else if press.step(dt) {
            ui.animate()
        }
        let play = press.value;
        let narrow = r.w < 460.;
        let art_size = if small {
            58.
        } else if narrow {
            66.
        } else {
            82.
        };
        let cy = r.y + if small { 31. } else { 44. };
        let art = Rect::centered(r.x + art_size * 0.5, cy, art_size, art_size);
        if ui.interactive {
            if let Some((down, up)) = ui.input.click {
                if let Some(cmd) = artwork_swipe(art, down, up, &self.snap) {
                    self.send(cmd);
                }
            }
        }
        let drag = &mut self.motion.drag[slot];
        let dx = ui
            .input
            .down
            .zip(ui.input.mouse)
            .filter(|((x, y), _)| ui.interactive && motion && art.contains(*x, *y))
            .map_or(0., |((x, _), (end, _))| end - x);
        let enabled = if dx < 0. { self.snap.can_next } else { self.snap.can_prev };
        drag.set_target(if enabled { (dx * 0.18).clamp(-7., 7.) } else { 0. });
        if !motion {
            drag.snap(0.);
        } else if drag.step(dt) {
            ui.animate();
        }
        let art = art.translate(drag.value, 0.);
        let spring = if motion {
            let a = skin.blend;
            (1. - a) * ((a * 6.5).cos()) * 0.092
        } else {
            0.
        };
        let art = art.inset(art_size * (spring + 0.028 * (1. - play)));
        let radius = art_size * 0.22;
        if !ui.cfg.general.lightweight {
            for i in 1..=6 {
                let d = i as f32 * 1.15;
                ui.p.fill_rounded(art.expand(d).translate(0., 2.), radius + d, accent.with_a(0.017));
            }
        }
        ui.p.fill_rounded(art, radius, skin.tint.with_a(0.45));
        if let Some(old) = &self.motion.prior {
            ui.p.image(old, art, radius, if self.snap.art.is_some() { 1. } else { 1. - skin.blend });
        }
        if let Some(img) = &self.snap.art {
            ui.p.image(img, art, radius, skin.blend);
        } else {
            ui.p.icon(Icon::Music, art.center_square(art_size * 0.46), accent);
        }
        ui.p.stroke_rounded(art.inset(0.55), radius, 1., Color::white(0.23));
        let b = if small { 9. } else { 11. };
        let (bx, by) = (art.right() - 4., art.bottom() - 5.);
        ui.p.fill_circle(bx, by, b + 1.5, Color::hex(0x12151b));
        ui.p.fill_circle(bx, by, b, accent);
        ui.p.icon(Icon::Music, Rect::centered(bx, by, b * 1.32, b * 1.32), Color::hex(0x12151b));
        let side = if narrow { 33. } else { 40. };
        let big = if narrow { 43. } else { 53. };
        let gap = if narrow { 3. } else { 9. };
        let right = r.right() - side * 0.5;
        let center = right - side * 0.5 - gap - big * 0.5;
        let left = center - big * 0.5 - gap - side * 0.5;
        let x = r.x + art_size + if narrow { 14. } else { 20. };
        let width = (left - side * 0.5 - x - 7.).max(30.);
        let shift = if motion { 6. * (1. - skin.blend) } else { 0. };
        let title = if self.snap.title.is_empty() { "Unknown title" } else { &self.snap.title };
        let artist = if self.snap.artist.is_empty() { &self.snap.app } else { &self.snap.artist };
        ui.p.text(
            title,
            Rect::new(x, cy - 27. + shift, width, 31.),
            &TextStyle::new(if narrow { 17. } else { 22. }, palette::TEXT).display().semibold(),
        );
        ui.p.text(
            artist,
            Rect::new(x, cy + 4. + shift, width, 22.),
            &TextStyle::new(if narrow { 13. } else { 15. }, Color::white(0.74)),
        );
        for (i, (cx, size, icon, enabled)) in [
            (left, side, Icon::Prev, self.snap.can_prev),
            (center, big, if playing { Icon::Pause } else { Icon::Play }, true),
            (right, side, Icon::Next, self.snap.can_next),
        ]
        .into_iter()
        .enumerate()
        {
            let hit = Rect::centered(cx, cy, size, size);
            let hover = ui.hovered(hit) && enabled;
            let painted = if enabled { ui.magnetic(hit) } else { hit };
            let (cx, cy) = (painted.cx(), painted.cy());
            let spring = &mut self.motion.hover[slot][i];
            spring.set_target(if ui.pressed(hit) {
                -0.85
            } else if hover {
                1.
            } else {
                0.
            });
            if reduced {
                spring.snap(spring.target)
            } else if spring.step(dt) {
                ui.animate()
            }
            let k = spring.value;
            let diameter = size * (1. + k * 0.10);
            let color = if i == 1 {
                ui.p.fill_circle(cx, cy, diameter * 0.5, accent);
                Color::hex(0x11131a)
            } else {
                ui.p.fill_circle(cx, cy, diameter * 0.5, accent.with_a((k * 0.12).max(0.)));
                if enabled {
                    accent.lerp(Color::white(1.), 0.6)
                } else {
                    Color::white(0.34)
                }
            };
            let scale = if i == 1 { 0.50 + 0.06 * (1. - (2. * play - 1.).abs()) } else { 0.65 };
            ui.p.icon(icon, Rect::centered(cx, cy, diameter * scale, diameter * scale), color);
            if hover {
                ui.hot = true
            }
            if enabled && ui.clicked(hit) {
                match i {
                    0 => self.send(Cmd::Prev),
                    1 => self.toggle(),
                    _ => self.send(Cmd::Next),
                }
            }
        }
        let dur = self.snap.duration;
        let reactive = playing && self.snap.playing && motion && !self.low && self.live_player();
        self.sound.sample(ui.now, &self.snap.app, reactive, ui.cfg.media.spectrum);
        let line = Rect::new(r.x + 3., r.y + if small { 69. } else { 99. }, r.w - 6., 22.);
        let can_seek = dur > 0. && self.snap.can_seek;
        if can_seek && ui.interactive {
            if let Some(f) = ui.slider_fraction(line) {
                if ui.input.down.is_some() {
                    self.scrub_window = slot;
                    self.scrub_frac = Some(f);
                } else {
                    self.scrub_frac = None;
                    self.seek(f, dur);
                }
            } else if ui.input.down.is_none() && self.scrub_window == slot {
                if let Some(f) = self.scrub_frac.take() {
                    self.seek(f, dur);
                }
            }
        }
        let pos = self.position();
        let frac = self.scrub_frac.unwrap_or_else(|| if dur > 0. { (pos / dur) as f32 } else { 0. }).clamp(0., 1.);
        let amplitude = if reactive && self.sound.meter.is_some() { 1.2 + 6. * self.sound.peak } else { 4.4 };
        let phase = if reactive { (pos * 5.4 % std::f64::consts::TAU) as f32 } else { 0. };
        let levels = self.sound.spectrum.as_ref().and_then(|s| s.levels()).filter(|_| reactive);
        let amplitudes = levels.map_or([amplitude; 3], |v| v.map(|level| 1.2 + 6. * level));
        timeline(ui, line, frac, accent, amplitudes, phase, can_seek && ui.hovered(line));
        if ui.cfg.media.spectrum {
            let status = if !reactive {
                "Static"
            } else if levels.is_some() {
                "Spectrum"
            } else if self.sound.meter.is_some() {
                "Peak"
            } else {
                "Timeline"
            };
            ui.p.text(
                status,
                Rect::centered(r.cx(), line.bottom() + 9., 96., 17.),
                &TextStyle::new(11., palette::TEXT_DIM).center(),
            );
        }
        let ts = TextStyle::new(11.5, Color::white(0.72)).medium();
        let label = if dur > 0. { format_duration(frac as f64 * dur) } else { "LIVE".into() };
        ui.p.text(&label, Rect::new(r.x, line.bottom() + 1., 70., 17.), &ts);
        if dur > 0. {
            ui.p.text(
                &format!("-{}", format_duration((1. - frac as f64) * dur)),
                Rect::new(r.right() - 70., line.bottom() + 1., 70., 17.),
                &ts.right(),
            );
        }
        let y = r.bottom() - 15.;
        if ui.pill_button(
            Rect::centered(r.x + 38., y, 76., 29.),
            "Lyrics",
            Some(Icon::Mic),
            ButtonStyle::filled(Color::white(0.095)).fg(palette::TEXT),
        ) {
            self.lyrics = Some(lyrics::Lyrics::load(&self.snap, ui.bus.clone()));
            self.history = false;
            self.tools = false;
            if small {
                self.audio = None;
                ui.fx.open_page = Some(ID);
            }
            ui.fx.redraw = true;
        }
        let mut start = r.x + 81.;
        if !self.snap.title.trim().is_empty() {
            self.library.current(ui, Rect::centered(start + 15., y, 30., 30.), accent);
            start += 34.;
        }
        if !small {
            for (i, (glyph, on, enabled)) in [
                ('\u{E8B1}', self.snap.shuffle, self.snap.can_shuffle),
                ('\u{E8EE}', self.snap.repeat != RepeatMode::Off, self.snap.can_repeat),
            ]
            .into_iter()
            .enumerate()
            {
                let hit = Rect::centered(start + 15., y, 30., 30.);
                if enabled && ui.hovered(hit) {
                    ui.hot = true;
                    ui.p.fill_circle(hit.cx(), y, 15., Color::white(0.09));
                }
                ui.p.glyph(
                    if i == 1 && self.snap.repeat == RepeatMode::One { '\u{E8ED}' } else { glyph },
                    hit,
                    16.,
                    if on {
                        accent
                    } else if enabled {
                        Color::white(0.8)
                    } else {
                        Color::white(0.38)
                    },
                );
                if enabled && ui.clicked(hit) {
                    self.send(if i == 0 { Cmd::ToggleShuffle } else { Cmd::CycleRepeat });
                }
                start += 34.;
            }
        }
        let end = r.right() - if small { 0. } else { 41. };
        let w = (end - start - 8.).min(if small { 160. } else { 208. });
        self.sound.draw(ui, Rect::new(end - w, y - 15., w, 30.), accent);
        if !small {
            let more = Rect::centered(r.right() - 15., y, 30., 30.);
            ui.p.fill_circle(more.cx(), y, 15., Color::white(if ui.hovered(more) { 0.18 } else { 0.09 }));
            for j in -1..=1 {
                ui.p.fill_circle(more.cx() + 5. * j as f32, y, 1.5, palette::TEXT);
            }
            if ui.hovered(more) {
                ui.hot = true
            }
            if ui.clicked(more) {
                self.tools = true;
                self.wave_options = false;
            }
        }
    }
    fn seek(&mut self, f: f32, dur: f64) {
        self.seek_to(dur * f as f64);
    }
    pub(super) fn seek_to(&mut self, position: f64) {
        self.snap.position = position.clamp(0., self.snap.duration);
        self.stamp = Instant::now();
        self.send(Cmd::Seek(self.snap.position));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_rejects_ambiguous_friendly_names() {
        assert!(spectrum_match("Spotify", "Spotify.exe"));
        assert!(spectrum_match("Microsoft Edge", "msedge.exe"));
        assert!(!spectrum_match("Spotify", "Spotify_helper.exe"));
        assert!(!spectrum_match("Chrome", "Unknown.Chrome.exe"));
        assert!(!spectrum_match("", ""));
    }

    #[test]
    fn swipes_require_a_horizontal_gesture_from_the_cover_and_available_controls() {
        let mut snap = Snapshot { can_next: true, ..Default::default() };
        let rect = Rect::new(50., 50., 70., 70.);
        let gesture = |a, b, s: &Snapshot| artwork_swipe(rect, a, b, s);
        assert!(matches!(gesture((100., 80.), (60., 85.), &snap), Some(Cmd::Next)));
        assert!(gesture((60., 80.), (140., 80.), &snap).is_none());
        snap.can_prev = true;
        assert!(matches!(gesture((60., 80.), (140., 80.), &snap), Some(Cmd::Prev)));
        assert!(gesture((60., 80.), (70., 80.), &snap).is_none());
        assert!(gesture((60., 80.), (110., 130.), &snap).is_none());
        assert!(gesture((10., 80.), (110., 80.), &snap).is_none());
    }

    #[test]
    fn color_change_resumes_at_current_mix_and_respects_reduced_motion() {
        let mut motion = Motion::default();
        let old = Snapshot::default();
        let cover = Snapshot { art: Some(ImageData::from_pbgra(1, 1, vec![15, 205, 34, 255])), ..Default::default() };
        let now = Instant::now();
        motion.change(&old, &cover, now, false);
        let mid = now + Duration::from_millis(240);
        let during = motion.skin(mid, false);
        assert!((during.blend - 0.5).abs() < 0.001);
        assert!(motion.skin(now, true).accent.g > 0.8);
        motion.change(&cover, &old, mid, false);
        assert!((motion.skin(mid, false).accent.r - during.accent.r).abs() < 0.001);
        assert_eq!(motion.skin(mid + Duration::from_secs(1), false).blend, 1.);
        motion.change(&cover, &old, mid, true);
        assert!(motion.prior.is_none());
    }
}
