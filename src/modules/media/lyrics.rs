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
}

fn parse(raw: &str) -> Vec<(u64, String)> {
    let mut lines = Vec::new();
    for line in raw.trim_start_matches('\u{feff}').lines().take(4096) {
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
            lines.push((stamp, rest.trim().chars().take(240).collect()));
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

impl Lyrics {
    pub fn load(track: String, bus: Bus) -> Self {
        let request = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut pending = Self { request, ..Default::default() };
        if track.trim().is_empty() {
            pending.status = "Start a track, then open Lyrics again.".into();
        } else if crate::modules::background(move || {
            // A fixed prefix also prevents reserved Windows device names.
            let safe: String = track
                .chars()
                .take(80)
                .map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
                .collect();
            let name = format!("track-{safe}.lrc");
            let dir = crate::util::app_dir().join("lyrics");
            let _ = std::fs::create_dir_all(&dir);
            let mut data = String::new();
            let lines =
                match std::fs::File::open(dir.join(&name)).and_then(|f| f.take(256 * 1024).read_to_string(&mut data)) {
                    Ok(_) => parse(&data),
                    Err(_) => Vec::new(),
                };
            let status = format!("Add a timed LRC file named {name} to the lyrics folder, then reopen Lyrics.");
            bus.to_module(ID, Self { request, status, lines, ..Default::default() });
        }) {
            pending.pending = true;
            pending.status = "Reading local lyrics...".into();
        } else {
            pending.status = "Busy. Reopen Lyrics to retry.".into();
        }
        pending
    }
    pub fn draw(&mut self, ui: &mut Ui, r: Rect, pos: f64, snap: &Snapshot) {
        ui.caption(
            if self.online { "SYNCED LYRICS   /   LRCLIB" } else { "LOCAL LYRICS" },
            Rect::new(r.x, r.y, r.w, 20.0),
        );
        if self.lines.is_empty() {
            ui.p.text(
                &self.status,
                Rect::new(r.x, r.y + 20., r.w, 62.),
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
            return;
        }
        let count = self.lines.partition_point(|l| l.0 <= (pos * 1000.0) as u64);
        for row in 0..5 {
            let Some(i) = (count + row).checked_sub(3) else { continue };
            if let Some((_, text)) = self.lines.get(i) {
                let style = if row == 2 {
                    TextStyle::new(16.0, ui.accent).semibold()
                } else {
                    TextStyle::new(13.0, palette::TEXT_DIM)
                };
                ui.p.text(text, Rect::new(r.x, r.y + 22.0 + 29.0 * row as f32, r.w, 28.0), &style);
            }
        }
    }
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
