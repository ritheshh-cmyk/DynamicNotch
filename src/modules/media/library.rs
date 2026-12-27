//! Track metadata only. Recents stay in memory. The saved list is opened lazily.
use super::*;
use std::io::{self, Read};

const LIMIT: usize = 100;
const PAGE: usize = 4;

#[derive(Default)]
pub(super) struct Library {
    recent: Vec<String>,
    saved: Option<io::Result<Vec<String>>>,
    favorites: bool,
    page: usize,
}

fn read_saved() -> io::Result<Vec<String>> {
    let file = match std::fs::File::open(crate::util::app_dir().join("saved-tracks.json")) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let rows: Vec<String> = serde_json::from_reader(file.take(256 * 1024))?;
    if rows.len() > LIMIT || rows.iter().any(|t| t.chars().count() > 256) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(rows)
}

fn write_saved(rows: &[String]) -> io::Result<()> {
    let dir = crate::util::app_dir();
    let temp = dir.join("saved-tracks.json.tmp");
    std::fs::write(&temp, serde_json::to_vec(rows)?)?;
    std::fs::rename(temp, dir.join("saved-tracks.json"))
}

fn star(ui: &mut Ui, hit: Rect, saved: bool, accent: Color) -> bool {
    if ui.hovered(hit) {
        ui.hot = true;
        ui.p.fill_circle(hit.cx(), hit.cy(), 14., Color::white(0.11));
    }
    ui.p.glyph(if saved { '\u{E735}' } else { '\u{E734}' }, hit, 16., if saved { accent } else { Color::white(0.78) });
    ui.clicked(hit)
}

impl Library {
    pub fn remember(&mut self, snap: &Snapshot) {
        let mut track = truncate_chars(snap.title.trim(), 144);
        if track.is_empty() {
            return;
        }
        if !snap.artist.trim().is_empty() {
            track.push_str(" · ");
            track.push_str(&truncate_chars(snap.artist.trim(), 100));
        }
        self.recent.retain(|t| t != &track);
        self.recent.insert(0, track);
        self.recent.truncate(12);
    }

    fn saved(&mut self) -> &[String] {
        self.saved.get_or_insert_with(read_saved).as_deref().unwrap_or_default()
    }

    fn toggle(&mut self, ui: &mut Ui, track: String) {
        let mut rows = self.saved().to_vec();
        let error = if self.saved.as_ref().is_some_and(Result::is_err) {
            self.saved = None;
            "Could not read saved-tracks.json"
        } else if rows.len() == LIMIT && !rows.contains(&track) {
            "Remove a favorite to make space for another"
        } else {
            if let Some(i) = rows.iter().position(|t| t == &track) {
                rows.remove(i);
            } else {
                rows.insert(0, track);
            }
            if write_saved(&rows).is_ok() {
                self.saved = Some(Ok(rows));
                ui.fx.redraw = true;
                return;
            }
            "Could not update saved-tracks.json"
        };
        ui.fx.peek(Peek::new(Icon::Music, ui.accent, "Favorites unchanged", error));
    }

    pub fn current(&mut self, ui: &mut Ui, hit: Rect, accent: Color) {
        self.saved();
        if let (Some(track), Some(rows)) = (self.recent.first(), &self.saved) {
            let saved = rows.as_ref().is_ok_and(|v| v.contains(track));
            if star(ui, hit, saved, accent) {
                self.toggle(ui, track.clone());
            }
        }
    }

    pub fn open(&mut self, favorites: bool) {
        self.favorites = favorites;
        self.page = 0;
    }

    pub fn draw(&mut self, ui: &mut Ui, r: Rect) {
        for (i, label) in ["Recent", "Favorites"].into_iter().enumerate() {
            let selected = self.favorites == (i == 1);
            let bg = if selected { ui.accent.with_a(0.22) } else { Color::white(0.07) };
            if ui.pill_button(
                Rect::new(r.x + i as f32 * 97., r.y, 92., 27.),
                label,
                None,
                ButtonStyle::filled(bg).fg(palette::TEXT),
            ) {
                self.open(i == 1);
            }
        }
        self.saved();
        let saved = self.saved.as_ref().and_then(|v| v.as_ref().ok());
        let rows = if self.favorites { saved.map(Vec::as_slice).unwrap_or_default() } else { &self.recent };
        if rows.is_empty() {
            let hint = if !self.favorites {
                "Play a track to start your history"
            } else if saved.is_none() {
                "Could not read saved-tracks.json"
            } else {
                "Star a track to save it on this PC"
            };
            ui.empty_state(Rect::new(r.x, r.y + 32., r.w, r.h - 32.), Icon::Music, hint);
            return;
        }
        let pages = rows.len().div_ceil(PAGE);
        self.page = self.page.min(pages - 1);
        if pages > 1 {
            let style = ButtonStyle::filled(Color::white(0.08)).scale(0.5);
            if self.page > 0 && ui.icon_button(Rect::new(r.right() - 115., r.y, 27., 27.), Icon::Prev, style) {
                self.page -= 1;
            }
            if self.page + 1 < pages && ui.icon_button(Rect::new(r.right() - 27., r.y, 27., 27.), Icon::Next, style) {
                self.page += 1;
            }
            ui.p.text(
                &format!("{} / {pages}", self.page + 1),
                Rect::new(r.right() - 88., r.y, 61., 27.),
                &TextStyle::new(12., palette::TEXT_DIM).center(),
            );
        }
        let mut toggle = None;
        for (i, track) in rows.iter().skip(self.page * PAGE).take(PAGE).enumerate() {
            let y = r.y + 34. + i as f32 * 34.;
            if star(ui, Rect::new(r.x, y, 30., 30.), saved.is_some_and(|v| v.contains(track)), ui.accent) {
                toggle = Some(track.clone());
            }
            ui.p.text(track, Rect::new(r.x + 39., y, r.w - 42., 30.), &TextStyle::new(13., palette::TEXT));
        }
        if let Some(track) = toggle {
            self.toggle(ui, track);
        }
    }
}

#[test]
fn history_is_bounded_distinct_and_does_not_open_storage() {
    let mut lib = Library::default();
    for i in 0..16 {
        lib.remember(&Snapshot { title: i.to_string(), ..Default::default() });
    }
    lib.remember(&Snapshot { title: "9".into(), ..Default::default() });
    assert_eq!(lib.recent.len(), 12);
    assert_eq!(lib.recent[0], "9");
    assert_eq!(lib.recent[1], "15");
    assert!(lib.saved.is_none());
}
