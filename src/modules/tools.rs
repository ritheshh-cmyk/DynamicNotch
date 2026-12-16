//! Built-in Developer & Productivity Utilities:
//! - Instant math expression & `%` evaluator (`(120 + 30) * 1.18`, `sqrt(144)`, `2^10`)
//! - Unit & number-base converter (`72 f to c`, `10 km to mi`, `2.5 gb to mb`, `255 to hex`, `0xff to dec`)
//! - Strong password & UUID v4 generator (OS-seeded via `std::collections::hash_map::RandomState`)
//! - Screen Color Eyedropper (`GetCursorPos` + `GetPixel` -> `#RRGGBB` clipboard copy)

use std::any::Any;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use super::{Cx, Key, Module, ModuleId, Peek, SystemEvent};
use crate::gfx::{Icon, TextStyle};
use crate::sys::clip;
use crate::ui::{ButtonStyle, Ui};
use crate::util::{palette, truncate_chars, Color, Rect, SendHwnd};

const ID: ModuleId = "tools";

pub struct Tools {
    hwnd: SendHwnd,
    input: String,
    caret: usize,
    select_all: bool,
    last_output: String,
    status_hint: String,
    hint_until: Option<Instant>,
    eyedropper_at: Option<Instant>,
    picked_rgb: Option<(u8, u8, u8)>,
}

impl Tools {
    pub fn new() -> Self {
        Self {
            hwnd: SendHwnd::new(Default::default()),
            input: String::new(),
            caret: 0,
            select_all: false,
            last_output: String::new(),
            status_hint: String::new(),
            hint_until: None,
            eyedropper_at: None,
            picked_rgb: None,
        }
    }

    fn set_hint(&mut self, msg: impl Into<String>) {
        self.status_hint = msg.into();
        self.hint_until = Some(Instant::now() + Duration::from_secs(2));
    }

    fn recompute(&mut self) {
        self.last_output = evaluate_query(&self.input).unwrap_or_default();
    }

    fn insert(&mut self, s: &str) {
        let clean: String = s.chars().filter(|c| !matches!(c, '\r' | '\n')).collect();
        if clean.is_empty() {
            return;
        }
        if self.select_all {
            self.input.clear();
            self.caret = 0;
            self.select_all = false;
        }
        let pos = self.caret.min(self.input.len());
        self.input.insert_str(pos, &clean);
        self.caret = pos + clean.len();
        self.recompute();
    }

    fn copy_text(&mut self, text: &str, label: &str) {
        if text.is_empty() {
            return;
        }
        clip::set_text(self.hwnd.hwnd(), text);
        self.set_hint(format!("Copied {label}"));
    }
}

impl Module for Tools {
    fn id(&self) -> ModuleId {
        ID
    }
    fn title(&self) -> &str {
        "Tools"
    }
    fn icon(&self) -> Icon {
        Icon::Package
    }

    fn start(&mut self, cx: &mut Cx) {
        self.hwnd = cx.hwnd;
    }

    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {
        if let SystemEvent::Command { verb, args } = ev {
            if verb == "tools" {
                let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                match sub.as_str() {
                    "uuid" => {
                        let u = gen_uuid_v4();
                        self.input = u.clone();
                        self.caret = self.input.len();
                        self.last_output = u.clone();
                        self.copy_text(&u, "UUID");
                    }
                    "pass" | "password" => {
                        let p = gen_password(16);
                        self.input = p.clone();
                        self.caret = self.input.len();
                        self.last_output = p.clone();
                        self.copy_text(&p, "password");
                    }
                    "calc" => {
                        let expr = args.get(1..).map(|s| s.join(" ")).unwrap_or_default();
                        self.input = expr;
                        self.caret = self.input.len();
                        self.recompute();
                    }
                    _ => {}
                }
                cx.fx.open_page = Some(ID);
                cx.fx.layout_changed = true;
            }
        }
    }

    fn on_message(&mut self, _msg: Box<dyn Any + Send>, _cx: &mut Cx) {}

    fn next_tick(&self) -> Option<Instant> {
        self.eyedropper_at.into_iter().chain(self.hint_until).min()
    }

    fn on_tick(&mut self, cx: &mut Cx) {
        if self.hint_until.is_some_and(|t| cx.now >= t) {
            self.hint_until = None;
        }
        if let Some(target) = self.eyedropper_at {
            if Instant::now() >= target {
                self.eyedropper_at = None;
                if let Some((r, g, b)) = sample_cursor_rgb() {
                    self.picked_rgb = Some((r, g, b));
                    let hex = format!("#{r:02X}{g:02X}{b:02X}");
                    self.last_output = format!("{hex}  ·  rgb({r}, {g}, {b})");
                    clip::set_text(self.hwnd.hwnd(), &hex);
                    self.set_hint(format!("Copied {hex}"));
                    cx.fx.peek(
                        Peek::new(
                            Icon::Camera,
                            Color::rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0),
                            format!("Picked {hex}"),
                            format!("rgb({r}, {g}, {b}) copied to clipboard"),
                        )
                        .key("eyedropper")
                        .duration_ms(3200)
                        .page(ID),
                    );
                }
                cx.fx.redraw = true;
            }
        }
    }

    fn has_page(&self) -> bool {
        true
    }

    fn wants_keyboard(&self) -> bool {
        true
    }

    fn page_height(&self, _w: f32) -> f32 {
        150.0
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
                    let prev = self.input[..self.caret].char_indices().last().map(|(i, _)| i).unwrap_or(0);
                    self.input.remove(prev);
                    self.caret = prev;
                }
                self.recompute();
            }
            Key::Delete => {
                if self.select_all {
                    self.input.clear();
                    self.caret = 0;
                    self.select_all = false;
                } else if self.caret < self.input.len() {
                    self.input.remove(self.caret);
                }
                self.recompute();
            }
            Key::Left => {
                self.select_all = false;
                if self.caret > 0 {
                    self.caret = self.input[..self.caret].char_indices().last().map(|(i, _)| i).unwrap_or(0);
                }
            }
            Key::Right => {
                self.select_all = false;
                if self.caret < self.input.len() {
                    let next_len = self.input[self.caret..].chars().next().map_or(0, char::len_utf8);
                    self.caret = (self.caret + next_len).min(self.input.len());
                }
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
                self.recompute();
                if !self.last_output.is_empty() {
                    let out = self.last_output.clone();
                    self.copy_text(&out, "result");
                }
            }
            Key::SelectAll => self.select_all = !self.input.is_empty(),
            Key::Paste => {
                if let Some(t) = clip::get_text(self.hwnd.hwnd()) {
                    self.insert(&t);
                }
            }
            Key::Copy | Key::Cut => {
                let target = if !self.last_output.is_empty() { self.last_output.clone() } else { self.input.clone() };
                if !target.is_empty() {
                    self.copy_text(&target, "text");
                    if key == Key::Cut {
                        self.input.clear();
                        self.caret = 0;
                        self.select_all = false;
                        self.last_output.clear();
                    }
                }
            }
            Key::Up | Key::Down | Key::Tab | Key::Escape => {}
        }
        cx.fx.redraw = true;
    }

    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {
        let (head, body) = r.split_top(20.0, 6.0);
        let hint_active = self.hint_until.is_some_and(|t| Instant::now() < t);
        let header = if hint_active && !self.status_hint.is_empty() {
            format!("UTILITIES  ·  {}", self.status_hint.to_uppercase())
        } else {
            "UTILITIES  ·  CALC, CONVERTER & GENERATORS".to_string()
        };
        ui.caption(&header, Rect::new(head.x, head.y, head.w - 72.0, head.h));
        if !self.input.is_empty() {
            let clr = Rect::new(head.right() - 56.0, head.y - 2.0, 56.0, 20.0);
            if ui.pill_button(clr, "Clear", None, ButtonStyle::filled(Color::white(0.08)).fg(palette::TEXT_DIM)) {
                self.input.clear();
                self.caret = 0;
                self.select_all = false;
                self.last_output.clear();
            }
        }

        // 1. Expression input bar
        let input_r = Rect::new(body.x, body.y, body.w, 34.0);
        let focused = ui.keyboard;
        ui.p.fill_rounded(input_r, 11.0, Color::white(0.08));
        ui.p.stroke_rounded(input_r.inset(0.5), 11.0, 1.0, palette::TEAL.with_a(if focused { 0.55 } else { 0.2 }));
        if ui.clicked(input_r) {
            ui.fx.keyboard_focus = Some(true);
        }
        if ui.hovered(input_r) {
            ui.hot = true;
        }
        let text_r = Rect::new(input_r.x + 12.0, input_r.y, input_r.w - 24.0, input_r.h);
        if self.input.is_empty() {
            ui.p.text(
                "Type math or unit conversion: 125 * 4.5, 72 f to c, 255 to hex…",
                text_r,
                &TextStyle::new(12.5, palette::TEXT_FAINT),
            );
        }
        ui.editor_text(
            text_r,
            &self.input,
            self.caret,
            self.select_all,
            TextStyle::new(13.0, palette::TEXT).mono(),
            palette::TEAL,
        );

        // 2. Result output card
        let res_r = Rect::new(body.x, input_r.bottom() + 8.0, body.w, 42.0);
        let res_hover = ui.hovered(res_r);
        if res_hover && !self.last_output.is_empty() {
            ui.hot = true;
        }
        ui.p.fill_rounded(
            res_r,
            12.0,
            if res_hover && !self.last_output.is_empty() { palette::CARD_HOVER } else { palette::CARD },
        );
        if self.last_output.is_empty() {
            ui.p.text(
                "Result appears live as you type · Click or press Enter to copy",
                Rect::new(res_r.x + 14.0, res_r.y, res_r.w - 28.0, res_r.h),
                &TextStyle::new(12.0, palette::TEXT_FAINT),
            );
        } else {
            let out_shown = truncate_chars(&self.last_output, 52);
            ui.p.text(
                &out_shown,
                Rect::new(res_r.x + 14.0, res_r.y, res_r.w - 94.0, res_r.h),
                &TextStyle::new(16.0, palette::TEAL).semibold().mono(),
            );
            let copy_r = Rect::new(res_r.right() - 72.0, res_r.cy() - 12.0, 60.0, 24.0);
            if ui.pill_button(
                copy_r,
                "Copy",
                Some(Icon::Copy),
                ButtonStyle::filled(palette::TEAL.with_a(0.2)).fg(palette::TEAL),
            ) || ui.clicked(Rect::new(res_r.x, res_r.y, res_r.w - 76.0, res_r.h))
            {
                let out = self.last_output.clone();
                self.copy_text(&out, "result");
            }
        }

        // 3. Action bar: Pass Gen, UUID v4, Pick Color + color swatch
        let act_y = res_r.bottom() + 10.0;
        let gap = 8.0;
        let has_swatch = self.picked_rgb.is_some();
        let cols = if has_swatch { 4.0 } else { 3.0 };
        let bw = (body.w - gap * (cols - 1.0)) / cols;

        let r_pass = Rect::new(body.x, act_y, bw, 30.0);
        if ui.pill_button(
            r_pass,
            if bw < 130.0 { "Password" } else { "Gen Password" },
            Some(Icon::Keyboard),
            ButtonStyle::filled(Color::white(0.09)).fg(palette::TEXT),
        ) {
            let p = gen_password(16);
            self.input = p.clone();
            self.caret = self.input.len();
            self.last_output = p.clone();
            self.copy_text(&p, "16-char password");
        }

        let r_uuid = Rect::new(r_pass.right() + gap, act_y, bw, 30.0);
        if ui.pill_button(
            r_uuid,
            if bw < 130.0 { "UUID" } else { "Gen UUID v4" },
            Some(Icon::Sparkle),
            ButtonStyle::filled(Color::white(0.09)).fg(palette::TEXT),
        ) {
            let u = gen_uuid_v4();
            self.input = u.clone();
            self.caret = self.input.len();
            self.last_output = u.clone();
            self.copy_text(&u, "UUID v4");
        }

        let r_pick = Rect::new(r_uuid.right() + gap, act_y, bw, 30.0);
        let picking = self.eyedropper_at.is_some();
        let pick_lbl = if picking {
            "Picking..."
        } else if bw < 140.0 {
            "Pick color"
        } else {
            "Pick Color (2.5s)"
        };
        if ui.pill_button(
            r_pick,
            pick_lbl,
            Some(Icon::Camera),
            ButtonStyle::filled(if picking { palette::ORANGE.with_a(0.24) } else { Color::white(0.09) })
                .fg(if picking { palette::ORANGE } else { palette::TEXT }),
        ) {
            self.eyedropper_at = Some(Instant::now() + Duration::from_millis(2500));
            self.set_hint("Hover screen target...");
            ui.fx.collapse = true;
        }

        if let Some((cr, cg, cb)) = self.picked_rgb {
            let r_swatch = Rect::new(r_pick.right() + gap, act_y, bw, 30.0);
            let hex = format!("#{cr:02X}{cg:02X}{cb:02X}");
            ui.p.fill_rounded(r_swatch, 15.0, palette::CARD);
            let dot = Rect::new(r_swatch.x + 8.0, r_swatch.cy() - 8.0, 16.0, 16.0);
            ui.p.fill_rounded(dot, 8.0, Color::rgba(cr as f32 / 255.0, cg as f32 / 255.0, cb as f32 / 255.0, 1.0));
            ui.p.stroke_rounded(dot.inset(0.5), 8.0, 1.0, Color::white(0.28));
            ui.p.text(
                &hex,
                Rect::new(dot.right() + 6.0, r_swatch.y, r_swatch.w - 30.0, r_swatch.h),
                &TextStyle::new(11.5, palette::TEXT).mono().medium(),
            );
            if ui.hovered(r_swatch) {
                ui.hot = true;
            }
            if ui.clicked(r_swatch) {
                self.copy_text(&hex, &hex);
            }
        }
    }
}

fn sample_cursor_rgb() -> Option<(u8, u8, u8)> {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return None;
        }
        let hdc = GetDC(None);
        if hdc.is_invalid() {
            return None;
        }
        let colorref = GetPixel(hdc, pt.x, pt.y);
        let _ = ReleaseDC(None, hdc);
        if colorref.0 == u32::MAX {
            return None;
        }
        let r = (colorref.0 & 0xFF) as u8;
        let g = ((colorref.0 >> 8) & 0xFF) as u8;
        let b = ((colorref.0 >> 16) & 0xFF) as u8;
        Some((r, g, b))
    }
}

fn rand_u64() -> u64 {
    let s = RandomState::new();
    let mut h = s.build_hasher();
    h.write_u64(0x9E37_79B9_7F4A_7C15);
    h.finish()
}

fn gen_password(len: usize) -> String {
    const CHARSET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789!@#$%&*_-";
    let mut out = String::with_capacity(len);
    let mut pool = rand_u64();
    for i in 0..len {
        if i % 8 == 0 {
            pool = rand_u64();
        }
        let idx = (pool as usize) % CHARSET.len();
        out.push(CHARSET[idx] as char);
        pool = pool.rotate_right(9) ^ 0xA5A5_5A5A_1234_5678;
    }
    out
}

fn gen_uuid_v4() -> String {
    let a = rand_u64();
    let b = rand_u64();
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&a.to_le_bytes());
    bytes[8..].copy_from_slice(&b.to_le_bytes());
    bytes[6] = (bytes[6] & 0x0F) | 0x40;
    bytes[8] = (bytes[8] & 0x3F) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

// ---------------------------------------------------------------------------
// Evaluator: Unit/Base Conversions + Pure Rust Math Parser
// ---------------------------------------------------------------------------

pub fn evaluate_query(raw: &str) -> Option<String> {
    let q = raw.trim();
    if q.is_empty() {
        return None;
    }
    if let Some(conv) = eval_conversion(q) {
        return Some(conv);
    }
    // Single prefixed radix literal (e.g. "0xff" or "0b101010")
    if let Some(v) = parse_int_literal(q) {
        if q.starts_with("0x")
            || q.starts_with("0X")
            || q.starts_with("0b")
            || q.starts_with("0B")
            || q.starts_with("0o")
            || q.starts_with("0O")
        {
            return Some(format!("{v}  ·  0x{v:X}"));
        }
    }
    let val = eval_math(q)?;
    Some(fmt_num(val))
}

fn eval_conversion(q: &str) -> Option<String> {
    let lower = q.to_ascii_lowercase();
    let (lhs, rhs) = lower.split_once(" to ").or_else(|| lower.split_once(" in "))?;
    let lhs = lhs.trim();
    let to = rhs.trim();

    // Number base conversions
    if matches!(to, "hex" | "bin" | "oct" | "dec") {
        let n = parse_int_literal(lhs).or_else(|| eval_math(lhs).map(|f| f.round() as i64))?;
        return Some(match to {
            "hex" => format!("0x{n:X}"),
            "bin" => format!("0b{n:b}"),
            "oct" => format!("0o{n:o}"),
            _ => format!("{n}"),
        });
    }

    // Split numeric prefix + source unit (supports `72f to c` or `72 f to c`)
    let split_at = lhs
        .char_indices()
        .find(|(i, c)| *i > 0 && !matches!(c, '0'..='9' | '.' | '-' | '+' | ' ' | '_'))
        .map(|(i, _)| i)?;
    let num_str = lhs[..split_at].trim().replace('_', "");
    let from = lhs[split_at..].trim();
    let val: f64 = num_str.parse().ok()?;

    // Temperature
    let temp = match (from, to) {
        ("c" | "degc" | "celsius", "f" | "degf" | "fahrenheit") => Some((val * 9.0 / 5.0 + 32.0, "°F")),
        ("f" | "degf" | "fahrenheit", "c" | "degc" | "celsius") => Some(((val - 32.0) * 5.0 / 9.0, "°C")),
        ("c" | "degc" | "celsius", "k" | "kelvin") => Some((val + 273.15, "K")),
        ("k" | "kelvin", "c" | "degc" | "celsius") => Some((val - 273.15, "°C")),
        ("f" | "degf" | "fahrenheit", "k" | "kelvin") => Some(((val - 32.0) * 5.0 / 9.0 + 273.15, "K")),
        ("k" | "kelvin", "f" | "degf" | "fahrenheit") => Some(((val - 273.15) * 9.0 / 5.0 + 32.0, "°F")),
        _ => None,
    };
    if let Some((out, suf)) = temp {
        return Some(format!("{} {suf}", fmt_num(out)));
    }

    // Ratio table conversions
    if let (Some((f_cat, f_scale, _)), Some((t_cat, t_scale, t_lbl))) = (unit_scale(from), unit_scale(to)) {
        if f_cat == t_cat {
            let out = val * f_scale / t_scale;
            return Some(format!("{} {t_lbl}", fmt_num(out)));
        }
    }
    None
}

fn unit_scale(u: &str) -> Option<(u8, f64, &'static str)> {
    // 0 = length (meters)
    match u {
        "mm" => Some((0, 0.001, "mm")),
        "cm" => Some((0, 0.01, "cm")),
        "m" | "meter" | "meters" => Some((0, 1.0, "m")),
        "km" => Some((0, 1000.0, "km")),
        "in" | "inch" | "inches" => Some((0, 0.0254, "in")),
        "ft" | "foot" | "feet" => Some((0, 0.3048, "ft")),
        "yd" | "yard" | "yards" => Some((0, 0.9144, "yd")),
        "mi" | "mile" | "miles" => Some((0, 1609.344, "mi")),
        // 1 = mass (grams)
        "mg" => Some((1, 0.001, "mg")),
        "g" => Some((1, 1.0, "g")),
        "kg" => Some((1, 1000.0, "kg")),
        "oz" => Some((1, 28.349_523_125, "oz")),
        "lb" | "lbs" => Some((1, 453.592_37, "lb")),
        // 2 = data (bytes, SI decimal)
        "b" | "byte" | "bytes" => Some((2, 1.0, "B")),
        "kb" => Some((2, 1_000.0, "KB")),
        "mb" => Some((2, 1_000_000.0, "MB")),
        "gb" => Some((2, 1_000_000_000.0, "GB")),
        "tb" => Some((2, 1_000_000_000_000.0, "TB")),
        "kib" => Some((2, 1024.0, "KiB")),
        "mib" => Some((2, 1_048_576.0, "MiB")),
        "gib" => Some((2, 1_073_741_824.0, "GiB")),
        // 3 = time (seconds)
        "ms" => Some((3, 0.001, "ms")),
        "s" | "sec" | "secs" => Some((3, 1.0, "s")),
        "min" | "mins" => Some((3, 60.0, "min")),
        "h" | "hr" | "hrs" => Some((3, 3600.0, "h")),
        "d" | "day" | "days" => Some((3, 86400.0, "d")),
        _ => None,
    }
}

fn parse_int_literal(s: &str) -> Option<i64> {
    let t = s.trim().replace('_', "");
    if let Some(rest) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i64::from_str_radix(rest, 16).ok()
    } else if let Some(rest) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        i64::from_str_radix(rest, 2).ok()
    } else if let Some(rest) = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")) {
        i64::from_str_radix(rest, 8).ok()
    } else {
        t.parse::<i64>().ok()
    }
}

fn fmt_num(v: f64) -> String {
    if !v.is_finite() {
        return "Undefined".into();
    }
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        return format!("{}", v.round() as i64);
    }
    let s = format!("{v:.6}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.src.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        while let Some(op) = self.peek() {
            if op != b'+' && op != b'-' {
                break;
            }
            self.pos += 1;
            let rhs = self.parse_term()?;
            lhs = if op == b'+' { lhs + rhs } else { lhs - rhs };
        }
        Some(lhs)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_power()?;
        while let Some(op) = self.peek() {
            if op != b'*' && op != b'/' && op != b'%' {
                break;
            }
            self.pos += 1;
            let rhs = self.parse_power()?;
            lhs = match op {
                b'*' => lhs * rhs,
                b'/' => lhs / rhs,
                _ => lhs % rhs,
            };
        }
        Some(lhs)
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_power()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'+' => {
                self.pos += 1;
                self.parse_unary()
            }
            b'-' => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            _ => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Option<f64> {
        let mut v = self.parse_primary()?;
        if self.peek() == Some(b'%') {
            self.pos += 1;
            v *= 0.01;
        }
        Some(v)
    }

    fn parse_primary(&mut self) -> Option<f64> {
        let ch = self.peek()?;
        if ch == b'(' {
            self.pos += 1;
            let v = self.parse_expr()?;
            if self.peek()? != b')' {
                return None;
            }
            self.pos += 1;
            return Some(v);
        }
        if ch.is_ascii_alphabetic() {
            let start = self.pos;
            while self.pos < self.src.len() && self.src[self.pos].is_ascii_alphanumeric() {
                self.pos += 1;
            }
            let ident = std::str::from_utf8(&self.src[start..self.pos]).ok()?.to_ascii_lowercase();
            if self.peek() == Some(b'(') {
                self.pos += 1;
                let arg = self.parse_expr()?;
                if self.peek()? != b')' {
                    return None;
                }
                self.pos += 1;
                return match ident.as_str() {
                    "sqrt" => Some(arg.sqrt()),
                    "abs" => Some(arg.abs()),
                    "round" => Some(arg.round()),
                    "floor" => Some(arg.floor()),
                    "ceil" => Some(arg.ceil()),
                    "sin" => Some(arg.to_radians().sin()),
                    "cos" => Some(arg.to_radians().cos()),
                    "tan" => Some(arg.to_radians().tan()),
                    "ln" => Some(arg.ln()),
                    "log" => Some(arg.log10()),
                    _ => None,
                };
            }
            return match ident.as_str() {
                "pi" => Some(std::f64::consts::PI),
                "e" => Some(std::f64::consts::E),
                _ => None,
            };
        }
        let start = self.pos;
        while self.pos < self.src.len() && (self.src[self.pos].is_ascii_digit() || self.src[self.pos] == b'.') {
            self.pos += 1;
        }
        if self.pos == start {
            return None;
        }
        let s = std::str::from_utf8(&self.src[start..self.pos]).ok()?;
        s.parse::<f64>().ok()
    }
}

fn eval_math(expr: &str) -> Option<f64> {
    let mut p = Parser { src: expr.as_bytes(), pos: 0 };
    let v = p.parse_expr()?;
    if p.peek().is_some() {
        return None;
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn math_expressions() {
        assert_eq!(evaluate_query("125 * 4.5 + 10").as_deref(), Some("572.5"));
        assert_eq!(evaluate_query("(100 + 20) / 3").as_deref(), Some("40"));
        assert_eq!(evaluate_query("sqrt(144) + 2^3").as_deref(), Some("20"));
        assert_eq!(evaluate_query("15% * 200").as_deref(), Some("30"));
    }

    #[test]
    fn unit_and_base_conversions() {
        assert_eq!(evaluate_query("72 f to c").as_deref(), Some("22.222222 °C"));
        assert_eq!(evaluate_query("10 km to m").as_deref(), Some("10000 m"));
        assert_eq!(evaluate_query("2 gib to mib").as_deref(), Some("2048 MiB"));
        assert_eq!(evaluate_query("255 to hex").as_deref(), Some("0xFF"));
        assert_eq!(evaluate_query("0xff to dec").as_deref(), Some("255"));
    }

    #[test]
    fn generators() {
        assert_eq!(gen_password(16).len(), 16);
        let u = gen_uuid_v4();
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
    }
}
