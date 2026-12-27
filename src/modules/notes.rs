//! Quick Notes & Mini To-Do tab persisted to `%APPDATA%\DynamicNotch\notes.json`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{CardSize, Cx, Key, Module, ModuleId, SystemEvent};
use crate::gfx::{Icon, TextStyle};
use crate::sys::clip;
use crate::ui::{ButtonStyle, Ui};
use crate::util::{app_dir, one_line, palette, truncate_chars, Color, Rect, SendHwnd};

const ID: ModuleId = "notes";
const ROW_H: f32 = 32.0;
const INPUT_H: f32 = 34.0;
const MAX_VISIBLE_ROWS: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteItem {
    pub text: String,
    #[serde(default)]
    pub done: bool,
}

pub struct Notes {
    items: Vec<NoteItem>,
    input: Vec<char>,
    caret: usize,
    select_all: bool,
    scroll: f32,
    max_items: usize,
    hwnd: SendHwnd,
}

impl Notes {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            input: Vec::new(),
            caret: 0,
            select_all: false,
            scroll: 0.0,
            max_items: 100,
            hwnd: SendHwnd(0),
        }
    }

    fn input_text(&self) -> String {
        self.input.iter().collect()
    }

    fn insert(&mut self, s: &str) {
        if self.select_all {
            self.input.clear();
            self.caret = 0;
            self.select_all = false;
        }
        for c in s.chars().map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c }) {
            if self.input.len() < 2000 {
                self.input.insert(self.caret, c);
                self.caret += 1;
            }
        }
    }

    fn load_from_disk(&mut self) {
        let path = store_path();
        if let Ok(raw) = std::fs::read_to_string(&path) {
            match serde_json::from_str::<Vec<NoteItem>>(&raw) {
                Ok(list) => {
                    self.items = list;
                }
                Err(e) => {
                    crate::log!("notes.json parse error, starting empty: {e}");
                    self.items.clear();
                }
            }
        }
    }

    fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(&self.items) {
            let _ = std::fs::write(store_path(), json);
        }
    }

    fn submit_input(&mut self) {
        let text = self.input_text().trim().to_string();
        self.input.clear();
        self.caret = 0;
        self.select_all = false;
        if text.is_empty() {
            return;
        }
        self.items.push(NoteItem { text, done: false });
        self.scroll = f32::MAX;
        if self.items.len() > self.max_items {
            let drop_n = self.items.len() - self.max_items;
            self.items.drain(0..drop_n);
        }
        self.save();
    }

    fn remaining_count(&self) -> usize {
        self.items.iter().filter(|i| !i.done).count()
    }
}

fn store_path() -> PathBuf {
    app_dir().join("notes.json")
}

impl Module for Notes {
    fn widget_text(&self) -> String {
        let text = self
            .items
            .iter()
            .filter(|n| !n.done)
            .take(3)
            .map(|n| n.text.chars().take(48).collect::<String>())
            .collect::<Vec<_>>()
            .join("\r\n");
        if text.is_empty() {
            "No open notes".into()
        } else {
            text
        }
    }
    fn id(&self) -> ModuleId {
        ID
    }
    fn title(&self) -> &str {
        "Notes"
    }
    fn icon(&self) -> Icon {
        Icon::File
    }

    fn start(&mut self, cx: &mut Cx) {
        self.hwnd = cx.hwnd;
        self.max_items = cx.cfg.notes.max_items;
        self.load_from_disk();
    }

    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {
        match ev {
            SystemEvent::ConfigReloaded => {
                self.max_items = cx.cfg.notes.max_items;
            }
            SystemEvent::Command { verb, args } if verb == "notes" => {
                let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                match sub.as_str() {
                    "add" => {
                        let txt = args.get(1..).map(|s| s.join(" ")).unwrap_or_default();
                        let trimmed = txt.trim().to_string();
                        if !trimmed.is_empty() {
                            self.items.push(NoteItem { text: trimmed, done: false });
                            self.save();
                        }
                    }
                    "clear" => {
                        self.items.clear();
                        self.save();
                    }
                    _ => {}
                }
                cx.fx.open_page = Some(ID);
                cx.fx.layout_changed = true;
            }
            _ => {}
        }
    }

    fn card(&self) -> Option<CardSize> {
        (!self.items.is_empty()).then_some(CardSize::Small)
    }

    fn draw_card(&mut self, ui: &mut Ui, r: Rect) {
        if ui.card(r, true) {
            ui.fx.open_page = Some(ID);
        }
        let inner = r.inset_xy(12.0, 0.0);
        ui.p.icon(Icon::File, Rect::new(inner.x, r.cy() - 9.0, 18.0, 18.0), palette::YELLOW);
        let rem = self.remaining_count();
        let total = self.items.len();
        let summary = if rem == 0 {
            format!("All {total} done")
        } else if rem == 1 {
            "1 task left".into()
        } else {
            format!("{rem} tasks left")
        };
        ui.p.text(
            &summary,
            Rect::new(inner.x + 26.0, r.y, inner.w - 26.0, r.h),
            &TextStyle::new(12.5, palette::TEXT).medium(),
        );
    }

    fn has_page(&self) -> bool {
        true
    }

    fn wants_keyboard(&self) -> bool {
        true
    }

    fn page_height(&self, _w: f32) -> f32 {
        let rows = self.items.len().clamp(2, MAX_VISIBLE_ROWS);
        22.0 + rows as f32 * (ROW_H + 4.0) + 8.0 + INPUT_H
    }

    fn on_key(&mut self, key: Key, cx: &mut Cx) {
        match key {
            Key::Char(c) => {
                let mut b = [0u8; 4];
                self.insert(c.encode_utf8(&mut b));
            }
            Key::Backspace => {
                if self.select_all {
                    self.input.clear();
                    self.caret = 0;
                    self.select_all = false;
                } else if self.caret > 0 {
                    self.caret -= 1;
                    self.input.remove(self.caret);
                }
            }
            Key::Delete => {
                if self.select_all {
                    self.input.clear();
                    self.caret = 0;
                    self.select_all = false;
                } else if self.caret < self.input.len() {
                    self.input.remove(self.caret);
                }
            }
            Key::Left => {
                self.select_all = false;
                self.caret = self.caret.saturating_sub(1);
            }
            Key::Right => {
                self.select_all = false;
                self.caret = (self.caret + 1).min(self.input.len());
            }
            Key::Home => {
                self.select_all = false;
                self.caret = 0;
            }
            Key::End => {
                self.select_all = false;
                self.caret = self.input.len();
            }
            Key::Enter { .. } => {
                self.submit_input();
            }
            Key::SelectAll => self.select_all = !self.input.is_empty(),
            Key::Paste => {
                if let Some(t) = clip::get_text(self.hwnd.hwnd()) {
                    self.insert(&t);
                }
            }
            Key::Copy | Key::Cut => {
                if !self.input.is_empty() {
                    clip::set_text(self.hwnd.hwnd(), &self.input_text());
                    if key == Key::Cut {
                        self.input.clear();
                        self.caret = 0;
                        self.select_all = false;
                    }
                }
            }
            Key::Up => self.scroll = (self.scroll - ROW_H - 4.0).max(0.0),
            Key::Down => self.scroll += ROW_H + 4.0,
            Key::Tab | Key::Escape => {}
        }
        cx.fx.layout_changed = true;
    }

    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {
        let (head, rest) = r.split_top(18.0, 4.0);
        let rem = self.remaining_count();
        let header_txt = if self.items.is_empty() {
            "QUICK NOTES & TO-DO".to_string()
        } else {
            format!("QUICK NOTES & TO-DO  ·  {rem} LEFT")
        };
        ui.caption(&header_txt, Rect::new(head.x, head.y, head.w - 80.0, head.h));

        if self.items.iter().any(|i| i.done) {
            let clr = Rect::new(head.right() - 74.0, head.y - 2.0, 74.0, 20.0);
            if ui.pill_button(clr, "Clear done", None, ButtonStyle::filled(Color::white(0.08)).fg(palette::TEXT_DIM)) {
                self.items.retain(|i| !i.done);
                self.save();
                ui.fx.layout_changed = true;
            }
        }

        let (field, list_area) = rest.split_bottom(INPUT_H, 6.0);

        // --- notes list ----------------------------------------------------
        if self.items.is_empty() {
            ui.empty_state(list_area, Icon::File, "Type a note or task below and press Enter");
        } else {
            let step = ROW_H + 4.0;
            let total_h = self.items.len() as f32 * step;
            let max_scroll = (total_h - list_area.h).max(0.0);
            let wheel = ui.wheel(list_area);
            if wheel != 0.0 {
                self.scroll = (self.scroll - wheel * step).clamp(0.0, max_scroll);
            } else {
                self.scroll = self.scroll.clamp(0.0, max_scroll);
            }

            ui.p.push_clip(list_area);
            let mut toggle_idx: Option<usize> = None;
            let mut remove_idx: Option<usize> = None;

            for (i, item) in self.items.iter().enumerate() {
                let ry = list_area.y + i as f32 * step - self.scroll;
                if ry + ROW_H < list_area.y || ry > list_area.bottom() {
                    continue;
                }
                let row = Rect::new(list_area.x, ry, list_area.w, ROW_H);
                let hover = ui.hovered(row);
                if hover {
                    ui.hot = true;
                }
                ui.p.fill_rounded(row, 10.0, if hover { palette::CARD_HOVER } else { palette::CARD });

                let chk = Rect::new(row.x + 8.0, row.cy() - 9.0, 18.0, 18.0);
                if item.done {
                    ui.p.fill_rounded(chk, 5.0, palette::GREEN.with_a(0.28));
                    ui.p.icon(Icon::Check, chk.inset(3.0), palette::GREEN);
                } else {
                    ui.p.stroke_rounded(chk.inset(1.0), 5.0, 1.4, palette::TEXT_DIM);
                }

                let del = Rect::new(row.right() - 28.0, row.cy() - 11.0, 22.0, 22.0);
                if ui.icon_button(del, Icon::Trash, ButtonStyle::default().scale(0.55).fg(palette::TEXT_FAINT)) {
                    remove_idx = Some(i);
                } else if ui.clicked(Rect::new(row.x, row.y, del.x - row.x - 4.0, row.h)) {
                    toggle_idx = Some(i);
                }

                let tx = chk.right() + 10.0;
                let tw = (del.x - tx - 8.0).max(10.0);
                let display_txt = truncate_chars(&one_line(&item.text), 120);
                let color = if item.done { palette::TEXT_FAINT } else { palette::TEXT };
                ui.p.text(&display_txt, Rect::new(tx, row.y, tw, row.h), &TextStyle::new(12.5, color));
            }
            ui.p.pop_clip();

            if let Some(i) = toggle_idx {
                if let Some(it) = self.items.get_mut(i) {
                    it.done = !it.done;
                    self.save();
                }
            }
            if let Some(i) = remove_idx {
                if i < self.items.len() {
                    self.items.remove(i);
                    self.save();
                    ui.fx.layout_changed = true;
                }
            }
        }

        // --- bottom input field --------------------------------------------
        let accent = palette::YELLOW;
        let focused = ui.keyboard;
        ui.p.fill_rounded(field, 12.0, Color::white(0.08));
        ui.p.stroke_rounded(field.inset(0.5), 12.0, 1.0, accent.with_a(if focused { 0.5 } else { 0.18 }));
        if ui.clicked(field) {
            ui.fx.keyboard_focus = Some(true);
        }
        if ui.hovered(field) {
            ui.hot = true;
        }
        let add_btn = Rect::new(field.right() - 30.0, field.cy() - 12.0, 24.0, 24.0);
        let text_r = Rect::new(field.x + 12.0, field.y, add_btn.x - field.x - 18.0, field.h);
        let st = TextStyle::new(13.0, palette::TEXT);
        if self.input.is_empty() {
            ui.p.text("Add a note or task…", text_r, &st.color(palette::TEXT_FAINT));
        }
        let text = self.input_text();
        let caret = self.input[..self.caret].iter().map(|c| c.len_utf8()).sum();
        ui.editor_text(text_r, &text, caret, self.select_all, st, accent);
        let can_add = !text.trim().is_empty();
        let btn_style = if can_add {
            ButtonStyle::filled(accent.with_a(0.85)).fg(Color::black(0.95))
        } else {
            ButtonStyle::filled(Color::white(0.08)).fg(palette::TEXT_FAINT)
        };
        if ui.icon_button(add_btn, Icon::Plus, btn_style.scale(0.55)) && can_add {
            self.submit_input();
            ui.fx.layout_changed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_serialization_roundtrip() {
        let items =
            vec![NoteItem { text: "Buy milk".into(), done: false }, NoteItem { text: "Ship build".into(), done: true }];
        let json = serde_json::to_string(&items).unwrap();
        let parsed: Vec<NoteItem> = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, items);
    }
}
