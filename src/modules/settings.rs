//! In-app Settings tab: interactive boolean switches, numeric sliders, and
//! theme preset selectors that persist directly to `%APPDATA%\DynamicNotch\config.toml`
//! while preserving user comments (`config::set_value`).

mod more;
mod update;
use super::{Cx, Key, Module, ModuleId, SystemEvent};
use crate::config::Material;
use crate::gfx::{Icon, TextStyle};
use crate::ui::{ButtonStyle, Ui};
use crate::util::{palette, Color, Rect};

const ID: ModuleId = "settings";
pub struct Settings {
    tab: usize,
    extra: more::Extra,
    glass: Option<GlassSettings>,
}

impl Settings {
    pub fn new() -> Self {
        Self { tab: 0, extra: Default::default(), glass: None }
    }
}

impl Module for Settings {
    fn id(&self) -> ModuleId {
        ID
    }
    fn title(&self) -> &str {
        "Settings"
    }
    fn icon(&self) -> Icon {
        Icon::Settings
    }

    fn start(&mut self, cx: &mut Cx) {
        self.extra.check(cx, false);
    }
    fn on_message(&mut self, msg: Box<dyn std::any::Any + Send>, cx: &mut Cx) {
        self.extra.message(msg, cx);
    }
    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {
        if matches!(ev, SystemEvent::Exiting) {
            self.extra.exit(&cx.cfg.general);
        }
        if let SystemEvent::Command { verb, .. } = ev {
            if verb == "check-release" {
                self.extra.check(cx, true);
            }
            if verb == "welcome" {
                self.tab = 5;
                self.extra.open("Welcome");
                cx.fx.redraw = true;
            }
        }
        if let SystemEvent::Page(page) = ev {
            self.extra.visible = *page == Some(ID);
            if !self.extra.visible {
                self.extra.edit = None;
            }
        }
        if matches!(ev, SystemEvent::ConfigReloaded) {
            self.extra.check(cx, false);
        }
    }
    fn next_tick(&self) -> Option<std::time::Instant> {
        self.extra.tick(self.tab == 5)
    }
    fn on_tick(&mut self, cx: &mut Cx) {
        self.extra.sample(cx);
    }
    fn wants_keyboard(&self) -> bool {
        self.tab == 5 && self.extra.edit.is_some()
    }
    fn on_key(&mut self, k: Key, cx: &mut Cx) {
        self.extra.key(k, cx);
    }
    fn has_page(&self) -> bool {
        true
    }

    fn page_height(&self, _w: f32) -> f32 {
        338.0
    }

    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {
        let tabs = ["Style", "Motion", "Home", "Modules", "Display", "More"];
        let step = (r.w + 4.0) / tabs.len() as f32;
        for (i, label) in tabs.iter().enumerate() {
            let tab = Rect::new(r.x + i as f32 * step, r.y - 3.0, step - 4.0, 21.0);
            if ui.pill_button(tab, label, None, choice_style(i == self.tab, ui.accent)) && self.tab != i {
                if self.extra.edit.take().is_some() {
                    ui.fx.keyboard_focus = Some(false);
                }
                self.tab = i;
                self.glass = None;
                ui.fx.redraw = true;
            }
        }
        let body = Rect::new(r.x, r.y + 26.0, r.w, r.h - 26.0);
        match self.tab {
            1 => return draw_motion(ui, body),
            2 => return draw_widgets(ui, body),
            3 => return draw_modules(ui, body),
            4 => return draw_display(ui, body),
            5 => return self.extra.draw(ui, body),
            0 if self.glass.is_some() => {
                if self.glass.as_mut().unwrap().draw(ui, body) {
                    self.glass = None;
                    ui.fx.redraw = true;
                }
                return;
            }
            _ => {}
        }
        let ap = &ui.cfg.appearance;
        let general = &ui.cfg.general;
        draw_material(ui, Rect::new(r.x, r.y + 25., r.w, 30.));
        let toggles = [
            ("Expand on hover", "general", "expand_on_hover", general.expand_on_hover),
            ("Floating island", "appearance", "floating", ap.floating),
            ("Hide in fullscreen", "general", "hide_in_fullscreen", general.hide_in_fullscreen),
            ("Border", "general", "border", general.border),
            ("Drop shadow", "appearance", "shadow", ap.shadow),
            ("Accent glow", "appearance", "glow", ap.glow),
        ];
        let cw = (r.w - 8.0) * 0.5;
        for (i, (label, section, key, val)) in toggles.into_iter().enumerate() {
            let row = Rect::new(r.x + (i % 2) as f32 * (cw + 8.0), r.y + 61.0 + (i / 2) as f32 * 32.0, cw, 29.0);
            if draw_toggle_row(ui, row, label, val) {
                ui.fx.save_config.push((section.into(), key.into(), (!val).to_string()));
            }
        }
        for (i, (label, key, val, min, max)) in [
            ("Island top offset", "top_offset", ap.top_offset, 0.0, 48.0),
            ("Collapsed width", "notch_width", ap.notch_width, 80.0, 600.0),
        ]
        .into_iter()
        .enumerate()
        {
            let row = Rect::new(r.x, r.y + 160.0 + i as f32 * 32.0, r.w, 28.0);
            if let Some(value) = draw_slider_row(ui, row, label, val, min, max) {
                ui.fx.save_config.push(("appearance".into(), key.into(), value));
            }
        }
        let quality = match ui.cfg.glass_quality() {
            crate::config::GlassQuality::Lite => "Lite",
            crate::config::GlassQuality::Adaptive => "Adaptive",
            crate::config::GlassQuality::Premium => "Premium",
        };
        let label = if ap.material() == Material::Liquid {
            format!("Glass settings   ·   {quality}    ›")
        } else {
            "Glass settings & bounce    ›".to_owned()
        };
        if ui.pill_button(Rect::new(r.x, r.y + 224., r.w, 30.), &label, None, choice_style(true, ui.accent)) {
            self.glass = Some(GlassSettings::default());
            ui.fx.redraw = true;
        }
        ui.caption("THEME", Rect::new(r.x, r.y + 260.0, r.w, 16.0));
        let presets = ["Obsidian", "Midnight", "Frosted", "Rose", "Emerald"];
        let pw = (r.w - 20.0) / 5.0;
        for (i, label) in presets.iter().enumerate() {
            let row = Rect::new(r.x + i as f32 * (pw + 5.0), r.y + 280.0, pw, 26.0);
            let active = ap.theme.eq_ignore_ascii_case(label) || (i == 0 && ap.theme.eq_ignore_ascii_case("default"));
            if ui.pill_button(row, label, None, choice_style(active, ui.accent)) {
                ui.fx.save_config.push(("appearance".into(), "theme".into(), format!("\"{}\"", label.to_lowercase())));
            }
        }
        ui.caption("IDLE STYLE", Rect::new(r.x, r.y + 312.0, 90.0, 26.0));
        let sw = (r.w - 100.0) / 3.0;
        for (i, label) in ["Notch", "Pill", "Hidden"].iter().enumerate() {
            let row = Rect::new(r.x + 90.0 + i as f32 * (sw + 5.0), r.y + 312.0, sw, 26.0);
            if ui.pill_button(row, label, None, choice_style(general.idle_style.eq_ignore_ascii_case(label), ui.accent))
            {
                ui.fx.save_config.push((
                    "general".into(),
                    "idle_style".into(),
                    format!("\"{}\"", label.to_lowercase()),
                ));
            }
        }
    }
}

fn draw_material(ui: &mut Ui, r: Rect) {
    let ap = &ui.cfg.appearance;
    let current = ap.material();
    let lite = ui.cfg.software_renderer() && current == Material::Liquid;
    let label = if lite { "SURFACE · LITE" } else { "SURFACE" };
    ui.caption(label, Rect::new(r.x, r.y, 96., r.h));
    let group = Rect::new(r.x + 98., r.y, r.w - 98., r.h);
    ui.p.fill_rounded(group, 15., Color::black(0.21));
    let width = (group.w - 4.) / 3.;
    for (i, (kind, name)) in Material::OPTIONS.into_iter().enumerate() {
        let item = Rect::new(group.x + 2. + i as f32 * width, group.y + 2., width, group.h - 4.);
        let style = if current == kind {
            ButtonStyle::filled(palette::TEXT).fg(Color::hex(0x10131c))
        } else {
            ButtonStyle::filled(Color::white(0.)).fg(palette::TEXT)
        };
        if ui.pill_button(item, name, None, style) {
            ui.fx.save_config.extend(ap.material_changes(kind));
        }
    }
}

/// The preview follows the same spring and damping as the full island.
struct GlassSettings {
    effects: bool,
    bounce: crate::anim::Spring,
    last: std::time::Instant,
}

impl Default for GlassSettings {
    fn default() -> Self {
        Self { effects: false, bounce: crate::anim::Spring::new(0., 0.4, 1.), last: std::time::Instant::now() }
    }
}

impl GlassSettings {
    fn draw(&mut self, ui: &mut Ui, r: Rect) -> bool {
        use crate::config::{GlassFinish, GlassQuality};
        if self.effects {
            self.effects = draw_glass_effects(ui, r);
            return false;
        }
        let row = |y, h| Rect::new(r.x, r.y + y, r.w, h);
        if ui.pill_button(Rect::new(r.x, r.y, 70., 26.), "‹  Style", None, choice_style(false, ui.accent)) {
            return true;
        }
        ui.p.text(
            "Liquid Glass",
            Rect::new(r.x + 82., r.y, r.w - 200., 26.),
            &TextStyle::new(15., palette::TEXT).semibold(),
        );
        let ap = &ui.cfg.appearance;
        let liquid = ap.material() == Material::Liquid;
        let chosen = ui.cfg.glass_quality();
        let band = row(36., 34.);
        ui.p.fill_rounded(band, 17., Color::black(0.24));
        let width = (band.w - 4.) / 3.;
        for (i, (mode, label)) in GlassQuality::OPTIONS.into_iter().enumerate() {
            let rect = Rect::new(r.x + 2. + i as f32 * width, band.y + 2., width - 1., 30.);
            let style = if liquid && mode == chosen {
                ButtonStyle::filled(palette::TEXT).fg(Color::hex(0x10131c))
            } else {
                ButtonStyle::filled(Color::white(0.)).fg(palette::TEXT)
            };
            if ui.pill_button(rect, label, None, style) {
                ui.fx.save_config.extend(ap.material_changes(Material::Liquid));
                ui.fx.save_config.push((
                    "appearance".into(),
                    "glass_quality".into(),
                    format!("{:?}", label.to_ascii_lowercase()),
                ));
            }
        }
        let step = (r.w + 4.) / GlassFinish::ALL.len() as f32;
        for (i, finish) in GlassFinish::ALL.into_iter().enumerate() {
            let rect = Rect::new(r.x + i as f32 * step, r.y + 74., step - 4., 24.);
            let active = liquid && finish.matches(ap);
            if ui.pill_button(rect, finish.0, None, choice_style(active, ui.accent)) && !active {
                ui.fx.save_config.extend(finish.changes(ap));
            }
        }
        let mut preview =
            super::GlassPreview { blur: ap.glass_blur, opacity: ap.expanded_opacity, reflections: ap.reflections };
        let mut spring = ap.bounce;
        let mut previewing = false;
        for (i, (label, key, value, min, max)) in [
            ("Blur radius", "glass_blur", &mut preview.blur, 1., 16.),
            ("Opacity", "expanded_opacity", &mut preview.opacity, 0.2, 1.),
            ("Reflections", "reflections", &mut preview.reflections, 0., 1.),
            ("Spring bounce", "bounce", &mut spring, 0., 1.),
        ]
        .into_iter()
        .enumerate()
        {
            let rr = row(102. + i as f32 * 36., 31.);
            if let Some(v) = slider_value(ui, rr, label, *value, min, max) {
                *value = v;
                if ui.input.click.is_some() {
                    ui.fx.save_config.push(("appearance".into(), key.into(), format!("{v:.2}")));
                } else if i < 3 {
                    previewing = true;
                }
            }
        }
        if previewing {
            ui.fx.glass_preview = Some(preview);
        }
        let moved = if ap.reduced_motion {
            self.bounce.snap(0.);
            false
        } else {
            self.bounce.set_params(0.4 / ap.animation_speed, 1. - 0.32 * spring);
            self.bounce.set_target(if spring != ap.bounce { 1. } else { 0. });
            self.bounce.step(ui.now.saturating_duration_since(self.last).as_secs_f32().min(1. / 30.))
        };
        ui.fx.animate |= moved;
        self.last = ui.now;
        let w = 48. + 42. * self.bounce.value;
        let mini = Rect::new(r.right() - 53. - w * 0.5, r.y + 5., w, 16.);
        ui.p.fill_rounded(mini, 8., Color::black(0.55));
        ui.p.glass_edge(mini, 8., 0.9);
        ui.p.fill_circle(mini.cx(), mini.cy(), 2.5, ui.accent);
        let split = r.w * 0.57;
        if draw_toggle_row(ui, Rect::new(r.x, r.y + 247., split - 4., 32.), "Follow pointer", ap.pointer_light) {
            ui.fx.save_config.push(("appearance".into(), "pointer_light".into(), (!ap.pointer_light).to_string()));
        }
        if ui.pill_button(
            Rect::new(r.x + split + 4., r.y + 247., r.w - split - 4., 32.),
            "Effects    ›",
            None,
            choice_style(false, ui.accent),
        ) {
            self.effects = true;
            self.bounce.snap(0.);
        }
        let help = if ap.reduced_motion { "Reduce motion pauses pointer and spring effects." } else { ui.glass_status };
        ui.p.text(help, row(284., 23.), &TextStyle::new(11.5, palette::TEXT_DIM).center());
        false
    }
}

fn draw_glass_effects(ui: &mut Ui, r: Rect) -> bool {
    if ui.pill_button(Rect::new(r.x, r.y, 76., 26.), "‹  Glass", None, choice_style(false, ui.accent)) {
        return false;
    }
    ui.p.text(
        "Glass effects",
        Rect::new(r.x + 88., r.y, r.w - 98., 26.),
        &TextStyle::new(15., palette::TEXT).semibold(),
    );
    let ap = &ui.cfg.appearance;
    let (contrast, edge) = ui.glass_effects;
    for (i, (label, key, on, note)) in [
        (
            "Adaptive contrast",
            "auto_contrast",
            ap.auto_contrast,
            if ap.auto_contrast && !contrast {
                "Uses the darker tint when filtering is unavailable."
            } else {
                "Softens bright desktop colors behind the text."
            },
        ),
        (
            "Curved edge",
            "lens",
            ap.lens,
            if ap.lens && !edge {
                "The clear edge requires live blur."
            } else {
                "A clearer band follows the light along the rim."
            },
        ),
        (
            "Magnetic controls",
            "magnetic_controls",
            ap.magnetic_controls,
            "Buttons lean toward the pointer. Click targets stay fixed.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let rect = Rect::new(r.x, r.y + 42. + i as f32 * 78., r.w, 32.);
        if draw_toggle_row(ui, rect, label, on) {
            ui.fx.save_config.push(("appearance".into(), key.into(), (!on).to_string()));
        }
        ui.p.text(
            note,
            Rect::new(rect.x + 10., rect.bottom() + 2., rect.w - 18., 32.),
            &TextStyle::new(11.8, palette::TEXT_DIM).wrap(),
        );
    }
    let help = if ap.reduced_motion { "Reduce motion pauses magnetic controls." } else { ui.glass_status };
    ui.p.text(help, Rect::new(r.x, r.y + 280., r.w, 24.), &TextStyle::new(11.5, palette::TEXT_DIM).center());
    true
}

fn draw_motion(ui: &mut Ui, r: Rect) {
    let ap = &ui.cfg.appearance;
    let general = &ui.cfg.general;
    for (i, (label, help, section, key, on)) in [
        (
            "Lightweight mode",
            "Limits effects and sampling. Glass settings can override blur.",
            "general",
            "lightweight",
            general.lightweight,
        ),
        (
            "Reduce motion",
            "Switch pages instantly and hide animated music bars.",
            "appearance",
            "reduced_motion",
            ap.reduced_motion,
        ),
        (
            "Open active task",
            "When off, opening the notch takes you to Home.",
            "general",
            "smart_expand",
            general.smart_expand,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let row = Rect::new(r.x, r.y + i as f32 * 65.0, r.w, 34.0);
        if draw_toggle_row(ui, row, label, on) {
            ui.fx.save_config.push((section.into(), key.into(), (!on).to_string()));
        }
        ui.p.text(
            help,
            Rect::new(r.x + 10.0, row.bottom(), r.w - 14.0, 24.0),
            &TextStyle::new(11.5, palette::TEXT_DIM),
        );
    }
    if let Some(value) =
        draw_slider_row(ui, Rect::new(r.x, r.y + 198.0, r.w, 32.0), "Animation speed", ap.animation_speed, 0.25, 4.0)
    {
        ui.fx.save_config.push(("appearance".into(), "animation_speed".into(), value));
    }
    ui.caption("KEYBOARD", Rect::new(r.x, r.y + 246.0, r.w, 20.0));
    let shortcut = &ui.cfg.hotkeys.toggle;
    let text = if shortcut.is_empty() {
        "Set the toggle shortcut in config.toml.".into()
    } else {
        format!("Open with {shortcut} and use Ctrl + Tab to switch pages.")
    };
    ui.p.text(&text, Rect::new(r.x, r.y + 267.0, r.w, 26.0), &TextStyle::new(12.0, palette::TEXT_DIM));
}

fn draw_widgets(ui: &mut Ui, r: Rect) {
    use crate::config::HOME_WIDGETS;
    ui.caption("DRAG TO REORDER", Rect::new(r.x, r.y, r.w - 80.0, 26.0));
    if ui.pill_button(Rect::new(r.right() - 68.0, r.y, 68.0, 26.0), "Reset", None, choice_style(false, ui.accent)) {
        ui.fx.save_config.push(("general".into(), "home_order".into(), "[]".into()));
    }
    ui.p.text(
        "Home shows the first four available widgets.",
        Rect::new(r.x, r.y + 27.0, r.w, 22.0),
        &TextStyle::new(12.0, palette::TEXT_DIM),
    );
    let order = &ui.cfg.general.home_order;
    let step = (r.w + 8.0) * 0.5;
    let row = |i: usize| Rect::new(r.x + (i % 2) as f32 * step, r.y + 57.0 + (i / 2) as f32 * 50.0, step - 8.0, 42.0);
    let hit = |(x, y): (f32, f32)| (0..order.len()).find(|&i| row(i).contains(x, y));
    let drag = if ui.interactive {
        ui.input.click.or_else(|| Some((ui.input.down?, ui.input.mouse?))).and_then(|(a, b)| Some((hit(a)?, hit(b)?)))
    } else {
        None
    };
    for (i, id) in order.iter().enumerate() {
        let slot = row(i);
        let Some((_, label)) = HOME_WIDGETS.iter().find(|(k, _)| *k == id) else { continue };
        let hover = ui.hovered(slot);
        ui.hot |= hover;
        let color = if drag.is_some_and(|(from, to)| i == to || i == from) {
            ui.accent.with_a(0.26)
        } else if hover {
            palette::CARD_HOVER
        } else {
            palette::CARD
        };
        ui.p.fill_rounded(slot, 11.0, color);
        let enabled = ui.cfg.modules.is_enabled(id);
        ui.p.text(
            &(i + 1).to_string(),
            Rect::new(slot.x, slot.y, 36.0, slot.h),
            &TextStyle::new(11.0, ui.accent).center().semibold(),
        );
        ui.p.text(
            label,
            Rect::new(slot.x + 36.0, slot.y, slot.w - 68.0, slot.h),
            &TextStyle::new(12.5, if enabled { palette::TEXT } else { palette::TEXT_FAINT }).medium(),
        );
        for x in [slot.right() - 20.0, slot.right() - 15.0] {
            for y in [-5.0, 0.0, 5.0] {
                ui.p.fill_circle(x, slot.cy() + y, 1.3, palette::TEXT_DIM);
            }
        }
    }
    if let Some((from, to)) = drag {
        if from != to && ui.input.click.is_some() {
            let mut ids = order.clone();
            let id = ids.remove(from);
            ids.insert(to, id);
            ui.fx.save_config.push(("general".into(), "home_order".into(), serde_json::to_string(&ids).unwrap()));
        }
    }
}

fn draw_modules(ui: &mut Ui, r: Rect) {
    let entries = [
        ("media", "Music"),
        ("timer", "Timer"),
        ("notes", "Notes"),
        ("clipboard", "Clipboard"),
        ("downloads", "Downloads"),
        ("shelf", "File shelf"),
        ("voice", "Dictation"),
        ("tools", "Tools"),
        ("controls", "Controls"),
        ("notifications", "Notifications"),
        ("agents", "Agents"),
        ("ai", "AI assistant"),
        ("weather", "Weather"),
        ("battery", "Battery"),
        ("stats", "System stats"),
        ("network", "Network"),
        ("apps", "Apps"),
        ("ports", "Dev servers"),
        ("privacy", "Mic & camera"),
        ("locks", "Lock keys"),
        ("osd", "Volume & light"),
        ("bluetooth", "Bluetooth"),
    ];
    let step = (r.w + 8.0) * 0.5;
    for (i, (id, label)) in entries.into_iter().enumerate() {
        let row = Rect::new(r.x + (i % 2) as f32 * step, r.y + (i / 2) as f32 * 28.5, step - 8.0, 25.5);
        if ui.cfg.general.ultra_light && !crate::config::essential(id) {
            ui.p.text(&format!("{label}  (paused)"), row.inset_xy(8.0, 0.0), &TextStyle::new(11.5, palette::TEXT_DIM));
            continue;
        }
        let on = ui.cfg.modules.is_enabled(id);
        if draw_toggle_row(ui, row, label, on) {
            ui.fx.save_config.push(("modules".into(), id.into(), (!on).to_string()));
        }
    }
}

fn draw_display(ui: &mut Ui, r: Rect) {
    let general = &ui.cfg.general;
    let (current, count) = ui.display;
    let number = current.to_string();
    ui.caption("PLACEMENT", Rect::new(r.x, r.y, r.w, 20.0));
    let step = (r.w + 6.0) / 3.0;
    let next = general.monitor.parse::<usize>().map_or(current, |n| n % count + 1);
    let fixed = general.monitor.parse::<usize>().is_ok();
    for (i, (label, value, on)) in [
        ("Primary".into(), "primary".into(), general.monitor == "primary"),
        ("Follow focus".into(), "active".into(), general.monitor == "active"),
        (format!("Display {current}"), next.to_string(), fixed),
    ]
    .into_iter()
    .enumerate()
    {
        if ui.pill_button(
            Rect::new(r.x + i as f32 * step, r.y + 24.0, step - 6.0, 29.0),
            &label,
            None,
            choice_style(on, ui.accent),
        ) {
            ui.fx.save_config.push(("general".into(), "monitor".into(), format!(r#""{value}""#)));
        }
    }
    let ap = &ui.cfg.appearance;
    let offset = general.monitor_offsets.get(&number).copied().unwrap_or_default();
    let vals = [
        ("Horizontal offset", offset, -1000.0, 1000.0, "general.monitor_offsets", number.as_str()),
        ("Expanded width", ap.expanded_width, 420.0, 1000.0, "appearance", "expanded_width"),
        ("UI scale", ap.scale, 0.5, 2.5, "appearance", "scale"),
    ];
    let mut preview = [offset, ap.expanded_width, ap.scale];
    for (i, (label, val, min, max, section, key)) in vals.into_iter().enumerate() {
        let row = Rect::new(r.x, r.y + 69.0 + i as f32 * 38.0, r.w, 32.0);
        if let Some(value) = draw_slider_row(ui, row, label, val, min, max) {
            ui.fx.save_config.push((section.into(), key.into(), value));
        }
        if let Some(f) = ui.slider_fraction(Rect::new(row.x + 132.0, row.y, row.w - 198.0, row.h)) {
            preview[i] = min + (max - min) * f;
        }
    }
    let screen = Rect::new(r.x, r.y + 195.0, r.w, 74.0);
    ui.p.fill_rounded(screen, 12.0, Color::white(0.09));
    let width = (screen.w * preview[1] * preview[2] / 2000.0).clamp(38.0, screen.w - 16.0);
    let x = (screen.cx() - width * 0.5 + preview[0] * screen.w / 2000.0)
        .clamp(screen.x + 8.0, screen.right() - width - 8.0);
    ui.p.fill_rounded(Rect::new(x, screen.y + 5.0, width, 24.0), 10.0, ui.accent.with_a(0.8));
    ui.p.text(
        &format!("Display {current} of {count}  ·  Offset saved per display"),
        Rect::new(screen.x, screen.y + 36.0, screen.w, 24.0),
        &TextStyle::new(11.5, palette::TEXT_DIM).center(),
    );
    if ui.pill_button(
        Rect::new(r.cx() - 65.0, r.bottom() - 31.0, 130.0, 28.0),
        "Center on display",
        None,
        choice_style(false, ui.accent),
    ) {
        ui.fx.save_config.push(("general.monitor_offsets".into(), number, "0".into()));
    }
}

fn choice_style(active: bool, accent: Color) -> ButtonStyle {
    if active {
        ButtonStyle::filled(accent.with_a(0.26)).fg(palette::TEXT)
    } else {
        ButtonStyle::filled(Color::white(0.08)).fg(palette::TEXT_DIM)
    }
}

fn draw_toggle_row(ui: &mut Ui, row: Rect, label: &str, on: bool) -> bool {
    let hover = ui.hovered(row);
    if hover {
        ui.hot = true;
    }
    ui.p.fill_rounded(row, 10.0, if hover { palette::CARD_HOVER } else { palette::CARD });
    ui.p.text(
        label,
        Rect::new(row.x + 12.0, row.y, row.w - 66.0, row.h),
        &TextStyle::new(12.5, palette::TEXT).medium(),
    );

    let sw = Rect::new(row.right() - 48.0, row.cy() - 10.0, 36.0, 20.0);
    let bg = if on { palette::GREEN.with_a(0.85) } else { Color::white(0.16) };
    ui.p.fill_rounded(sw, 10.0, bg);
    let knob_x = if on { sw.right() - 10.0 } else { sw.x + 10.0 };
    ui.p.fill_circle(knob_x, sw.cy(), 7.0, Color::white(0.96));

    ui.clicked(row)
}

fn draw_slider_row(ui: &mut Ui, row: Rect, label: &str, val: f32, min: f32, max: f32) -> Option<String> {
    let value = slider_value(ui, row, label, val, min, max)?;
    ui.input.click.map(|_| if max <= 4. { format!("{value:.2}") } else { format!("{value:.0}") })
}

fn slider_value(ui: &mut Ui, row: Rect, label: &str, val: f32, min: f32, max: f32) -> Option<f32> {
    let track = Rect::new(row.x + 132.0, row.cy() - 2.5, row.w - 198.0, 5.0);
    let update = ui.slider_fraction(Rect::new(track.x, row.y, track.w, row.h));
    let frac = update.unwrap_or((val - min) / (max - min)).clamp(0.0, 1.0);
    let shown = min + frac * (max - min);
    let text = if max <= 4.0 { format!("{shown:.2}") } else { format!("{shown:.0}") };
    ui.p.fill_rounded(row, 9.0, palette::CARD);
    ui.p.text(label, Rect::new(row.x + 12.0, row.y, 114.0, row.h), &TextStyle::new(12.5, palette::TEXT).medium());
    ui.progress(track, frac, ui.accent);
    ui.p.fill_circle(track.x + track.w * frac, track.cy(), 5.0, palette::TEXT);
    ui.p.text(
        &text,
        Rect::new(row.right() - 56.0, row.y, 44.0, row.h),
        &TextStyle::new(12.0, palette::TEXT_DIM).mono().right(),
    );
    update.map(|_| if max <= 4. { (shown * 100.).round() / 100. } else { shown.round() })
}
