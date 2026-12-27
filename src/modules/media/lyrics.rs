use super::*;
use crate::sys::http;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct Lyrics {
    pub request: u64,
    pending: bool,
    online: bool,
    status: String,
    lines: Vec<(u64, String)>,
    advance_ms: i64,
    next_ms: Option<u64>,
    last_row: Option<usize>,
    transition: Option<Instant>,
}

fn parse(raw: &str) -> Vec<(u64, String)> {
    // LRC offsets are milliseconds. Positive means the cues appear earlier.
    let raw = raw.trim_start_matches('\u{feff}');
    let offset = raw
        .lines()
        .take(4096)
        .filter_map(|line| line.trim().strip_prefix("[offset:")?.strip_suffix(']')?.trim().parse::<i32>().ok())
        .last()
        .unwrap_or_default();
    let mut lines = Vec::new();
    for line in raw.lines().take(4096) {
        let mut rest = line.trim();
        let mut stamps = Vec::new();
        while let Some((tag, tail)) = rest.strip_prefix('[').and_then(|s| s.split_once(']')) {
            let Some((m, s)) = tag.split_once(':') else { break };
            let (Ok(m), Ok(s)) = (m.parse::<u16>(), s.parse::<f64>()) else { break };
            if !(0.0..60.0).contains(&s) || stamps.len() >= 8 {
                break;
            }
            stamps.push(m as u64 * 60000 + (s * 1000.0).round() as u64);
            rest = tail;
        }
        for stamp in stamps {
            if lines.len() == 4096 {
                break;
            }
            lines.push((stamp.saturating_add_signed(-i64::from(offset)), rest.trim().chars().take(240).collect()));
        }
    }
    lines.sort_by_key(|l| l.0);
    lines
}

fn encode(value: &str) -> String {
    use std::fmt::Write;
    let mut url = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"_.~-".contains(&byte) {
            url.push(byte as char);
        } else {
            let _ = write!(url, "%{byte:02X}");
        }
    }
    url
}

fn matching<'a>(rows: &'a serde_json::Value, track: &str, artist: &str, duration: f64) -> Option<&'a str> {
    rows.as_array()?
        .iter()
        .filter_map(|v| {
            if !v["trackName"].as_str()?.trim().eq_ignore_ascii_case(track)
                || !v["artistName"].as_str()?.trim().eq_ignore_ascii_case(artist)
            {
                return None;
            }
            let diff = if duration > 0. { (v["duration"].as_f64()? - duration).abs() } else { 0. };
            let lrc = v["syncedLyrics"].as_str()?;
            (diff <= 5. && !lrc.trim().is_empty()).then_some((diff, lrc))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|v| v.1)
}

fn lookup(track: &str, artist: &str, duration: f64) -> Result<Vec<(u64, String)>, &'static str> {
    let url = format!("https://lrclib.net/api/search?track_name={}&artist_name={}", encode(track), encode(artist));
    let headers =
        [("User-Agent", format!("DynamicNotch/{} ({})", env!("CARGO_PKG_VERSION"), env!("CARGO_PKG_REPOSITORY")))];
    let (status, body) = http::fetch(
        "GET",
        &url,
        &headers,
        &[],
        http::Timeouts(3000, 3500, 3000, 6000),
        1024 * 1024,
        &AtomicBool::new(false),
    )
    .map_err(|_| "Unable to reach LRCLIB. Try again later.")?;
    if status != 200 {
        return Err("LRCLIB is unavailable. Try again later.");
    }
    let rows = serde_json::from_slice(&body).map_err(|_| "Unexpected LRCLIB response.")?;
    let lines = matching(&rows, track, artist, duration).map(parse).unwrap_or_default();
    if lines.is_empty() {
        Err("No synchronized match. You can still add a local LRC file.")
    } else {
        Ok(lines)
    }
}

fn filename(track: &str, artist: &str) -> String {
    let name = if artist.trim().is_empty() { track.to_owned() } else { format!("{artist} - {track}") };
    let safe: String = name
        .chars()
        .take(if artist.trim().is_empty() { 80 } else { 110 })
        .map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    format!("track-{safe}.lrc")
}

impl Lyrics {
    pub fn load(snap: &Snapshot, bus: Bus) -> Self {
        let track = snap.title.clone();
        let artist = snap.artist.clone();
        let request = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut pending = Self { request, ..Default::default() };
        if track.trim().is_empty() {
            pending.status = "Start a track to see timed lyrics here.".into();
        } else if crate::modules::background(move || {
            let name = filename(&track, "");
            let specific = filename(&track, &artist);
            let dir = crate::util::app_dir().join("lyrics");
            let _ = std::fs::create_dir_all(&dir);
            let lines = [&specific, &name]
                .into_iter()
                .take(if specific == name { 1 } else { 2 })
                .find_map(|file| {
                    let mut data = String::new();
                    std::fs::File::open(dir.join(file)).ok()?.take(256 * 1024).read_to_string(&mut data).ok()?;
                    let lines = parse(&data);
                    (!lines.is_empty()).then_some(lines)
                })
                .unwrap_or_default();
            let status = format!("Add {name} to the lyrics folder, then click Reload.");
            bus.to_module(ID, Self { request, status, lines, ..Default::default() });
        }) {
            pending.pending = true;
            pending.status = "Reading local lyrics...".into();
        } else {
            pending.status = "Busy. Reopen Lyrics to retry.".into();
        }
        pending
    }
    fn cue_ms(&self, stamp: u64) -> u64 {
        stamp.saturating_add_signed(-self.advance_ms)
    }

    fn sync(&mut self, position: f64) -> usize {
        let count = self.lines.partition_point(|l| self.cue_ms(l.0) as f64 <= position * 1000.);
        self.next_ms = self.lines.get(count).map(|l| self.cue_ms(l.0));
        count
    }

    pub fn deadline(&self, position: f64, duration: f64, rate: f64) -> Option<Instant> {
        let cue = self.next_ms? as f64 / 1000.;
        if duration > 0. && cue > duration {
            return None;
        }
        // Use the last *painted* cue. A late wake must still repaint a missed line.
        Some(Instant::now() + Duration::from_secs_f64(((cue - position) / rate).max(0.001)))
    }

    pub fn draw(&mut self, ui: &mut Ui, r: Rect, pos: f64, snap: &Snapshot) -> Option<f64> {
        let button = ButtonStyle::filled(Color::white(0.09)).fg(palette::TEXT);
        let source = if self.online { "LRCLIB" } else { "Local" };
        let title = if snap.title.is_empty() { "Lyrics" } else { &snap.title };
        let space = if self.lines.is_empty() { 84. } else { 248. };
        ui.p.text(
            &format!("{source}  ·  {title}"),
            Rect::new(r.x, r.y, r.w - space, 26.),
            &TextStyle::new(12., palette::TEXT_DIM).medium(),
        );
        if !self.pending && ui.pill_button(Rect::new(r.right() - 72., r.y, 72., 26.), "Reload", None, button) {
            *self = Self::load(snap, ui.bus.clone());
            return None;
        }
        if self.lines.is_empty() {
            ui.p.text(
                &self.status,
                Rect::new(r.x, r.y + 29., r.w, 53.),
                &TextStyle::new(13., palette::TEXT_DIM).wrap(),
            );
            let can_lookup = !snap.title.trim().is_empty()
                && !snap.artist.trim().is_empty()
                && snap.artist.len() + snap.title.len() < 1024;
            let info = if can_lookup {
                "Search sends the track title and artist to LRCLIB."
            } else {
                "Online search requires a title and artist."
            };
            ui.p.text(info, Rect::new(r.x, r.y + 83., r.w, 38.), &TextStyle::new(12., palette::TEXT_DIM).wrap());
            let w = (r.w - 8.) * 0.5;
            if ui.pill_button(
                Rect::new(r.x, r.y + 128., w, 32.),
                "Open lyrics folder",
                None,
                ButtonStyle::filled(Color::white(0.09)).fg(palette::TEXT),
            ) {
                crate::sys::shell_open(&crate::util::app_dir().join("lyrics").to_string_lossy());
            }
            if can_lookup
                && !self.pending
                && ui.pill_button(
                    Rect::new(r.x + w + 8., r.y + 128., w, 32.),
                    "Search LRCLIB",
                    None,
                    ButtonStyle::filled(palette::TEAL.with_a(0.22)).fg(palette::TEXT),
                )
            {
                let request = self.request;
                let (title, artist, duration) = (snap.title.clone(), snap.artist.clone(), snap.duration);
                let bus = ui.bus.clone();
                self.pending = crate::modules::background(move || {
                    let mut loaded = Self { request, online: true, ..Default::default() };
                    match lookup(title.trim(), artist.trim(), duration) {
                        Ok(lines) => loaded.lines = lines,
                        Err(status) => loaded.status = status.into(),
                    }
                    bus.to_module(ID, loaded);
                });
                self.status = if self.pending { "Searching LRCLIB…" } else { "Busy. Try again." }.into();
                ui.fx.redraw = true;
            }
            return None;
        }
        let label = format!("{:+.2} s", self.advance_ms as f32 / 1000.);
        for (dx, w, title, change) in [(240., 36., "−", -250), (199., 78., label.as_str(), 0), (116., 36., "+", 250)]
        {
            if ui.pill_button(Rect::new(r.right() - dx, r.y, w, 26.), title, None, button) {
                self.advance_ms = if change == 0 { 0 } else { (self.advance_ms + change).clamp(-5000, 5000) };
            }
        }
        let count = self.sync(pos);
        if self.last_row.replace(count).is_some_and(|prev| prev + 1 == count)
            && !ui.cfg.general.lightweight
            && !ui.cfg.appearance.reduced_motion
            && snap.playing
        {
            self.transition = Some(ui.now);
        }
        let mut shift = 0.;
        if let Some(start) = self.transition {
            let t = ui.now.saturating_duration_since(start).as_secs_f32() / 0.18;
            if t < 1. && snap.playing && !ui.cfg.general.lightweight && !ui.cfg.appearance.reduced_motion {
                shift = 28. * (1. - t).powi(3);
                ui.animate();
            } else {
                self.transition = None;
            }
        }
        let mut seek = None;
        let body = Rect::new(r.x, r.y + 31., r.w, 140.);
        ui.p.push_clip(body);
        for row in -1..5 {
            let idx = count as isize + row - 3;
            let Some((stamp, text)) = self.lines.get(idx as usize) else { continue };
            let at = self.cue_ms(*stamp) as f64 / 1000.;
            let hit = Rect::new(r.x, body.y + 28. * row as f32 + shift, r.w, 28.);
            let current = row == 2;
            let clickable = snap.can_seek && at <= snap.duration && snap.duration > 0.;
            let hover = clickable && ui.hovered(body) && ui.hovered(hit);
            if hover {
                ui.hot = true;
            }
            if current || hover {
                ui.p.fill_rounded(
                    hit.inset_xy(0., 1.),
                    9.,
                    if hover { Color::white(0.14) } else { ui.accent.with_a(0.11) },
                );
            }
            let color = if current {
                ui.accent
            } else if hover {
                palette::TEXT
            } else {
                palette::TEXT_DIM
            };
            let style = if current { TextStyle::new(15., color).semibold() } else { TextStyle::new(13., color) };
            ui.p.text(
                &format_duration(at),
                Rect::new(hit.x + 10., hit.y, 51., hit.h),
                &TextStyle::new(11., color).medium(),
            );
            ui.p.text(
                if text.is_empty() { "♪" } else { text },
                Rect::new(hit.x + 65., hit.y, hit.w - 75., hit.h),
                &style,
            );
            if clickable && ui.clicked(body) && ui.clicked(hit) {
                seek = Some(at);
            }
        }
        ui.p.pop_clip();
        seek
    }
}

#[test]
fn lyrics_follow_rate_offsets_seeks_and_last_painted_cue() {
    let mut l = Lyrics {
        lines: parse("\u{feff}[00:00.10]Zero\n[00:01.25]One\n[00:02.25]Two\n[offset:+250]"),
        ..Default::default()
    };
    assert_eq!(l.sync(0.), 1);
    let now = Instant::now();
    assert!(l.deadline(0., 3., 2.).unwrap().duration_since(now).as_secs_f64() >= 0.5);
    assert!(l.deadline(0., 3., 2.).unwrap() <= Instant::now() + Duration::from_millis(500));
    assert!(l.deadline(0., 0.9, 1.).is_none());
    assert_eq!(l.sync(1.), 2);
    l.advance_ms = -250;
    assert_eq!(l.sync(1.), 1);
    assert_eq!(l.next_ms, Some(1250));
    assert_eq!(l.sync(3.), 3);
    assert!(l.deadline(3., 4., 1.).is_none());
    assert_eq!(l.sync(0.), 0);
    assert_eq!(parse("[offset:-50]\n[00:01]Start")[0].0, 1050);
}

#[test]
fn filenames_keep_the_legacy_path_and_isolate_artist_names() {
    assert_eq!(filename("A / B", ""), "track-A _ B.lrc");
    assert_eq!(filename("CON", r"Demo\Band"), "track-Demo_Band - CON.lrc");
}

#[test]
fn timed_lines_ignore_metadata_and_sort_repeated_verses() {
    assert_eq!(
        parse("[ar:Title]\n[01:00.3][00:02.05]Hi\n[00:99]bad\n[00:04]Hey"),
        [(2050, "Hi".into()), (4000, "Hey".into()), (60300, "Hi".into())]
    );
}

#[test]
fn search_escapes_metadata_and_avoids_other_versions() {
    assert_eq!(encode("a +&/é"), "a%20%2B%26%2F%C3%A9");
    let rows = serde_json::json!([
        {"trackName":"Song","artistName":"A","duration":181,"syncedLyrics":"other"},
        {"trackName":"Song","artistName":"A","duration":180,"syncedLyrics":"expected"},
        {"trackName":"Song","artistName":"B","duration":180,"syncedLyrics":null}
    ]);
    assert_eq!(matching(&rows, "song", "A", 180.), Some("expected"));
    assert!(matching(&rows, "Song", "A", 195.).is_none());
    assert!(matching(&rows, "Song", "B", 180.).is_none());
}
