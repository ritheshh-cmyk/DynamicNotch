//! Windows Notifications Mirror (`UserNotificationListener`) + Inbox tab.
//!
//! In unpackaged Win32 apps or restricted desktops where Windows denies
//! `UserNotificationListener` access, falls back cleanly without errors or
//! polling while still displaying scriptable/in-app notifications in the inbox.

use std::any::Any;
use std::collections::{HashSet, VecDeque};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use windows::Foundation::TypedEventHandler;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{
    KnownNotificationBindings, NotificationKinds, UserNotification, UserNotificationChangedEventArgs,
};

use super::{Cx, Module, ModuleId, Peek, SystemEvent};
use crate::bus::Bus;
use crate::config::NotificationsCfg;
use crate::gfx::{Icon, TextStyle};
use crate::ui::{ButtonStyle, Ui};
use crate::util::{one_line, palette, truncate_chars, Color, Rect};

const ID: ModuleId = "notifications";
const ROW_H: f32 = 44.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NotifCategory {
    All,
    Agents,
    System,
}

#[derive(Clone, Debug)]
struct NotifEntry {
    app: String,
    title: String,
    body: String,
    category: NotifCategory,
    dismissed: bool,
    at: Instant,
    hwnd: isize,
}

impl NotifEntry {
    fn new(app: String, title: String, body: String, hwnd: isize) -> Self {
        let category = classify_app(&app);
        Self { app, title, body, category, dismissed: false, at: Instant::now(), hwnd }
    }
}

fn is_ignored_app(cfg_ignored: &[String], runtime_ignored: &[String], app: &str) -> bool {
    let lower = app.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    runtime_ignored.iter().chain(cfg_ignored.iter()).any(|ig| {
        let pat = ig.trim().to_ascii_lowercase();
        !pat.is_empty() && (lower == pat || lower.contains(&pat))
    })
}

fn classify_app(app: &str) -> NotifCategory {
    let lower = app.trim().to_ascii_lowercase();
    let is_ai_word = lower.split(|c: char| !c.is_alphanumeric()).any(|w| w == "ai" || w == "openai" || w == "genai");
    if lower.contains("claude") || lower.contains("antigravity") || lower.contains("agent") || is_ai_word {
        NotifCategory::Agents
    } else {
        NotifCategory::System
    }
}

fn category_accent(cat: NotifCategory) -> Color {
    match cat {
        NotifCategory::Agents => palette::PURPLE,
        NotifCategory::All | NotifCategory::System => palette::BLUE,
    }
}

fn fmt_age_secs(secs: u64) -> String {
    if secs < 10 {
        "now".into()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86400)
    }
}

fn fmt_age(at: Instant) -> String {
    fmt_age_secs(at.elapsed().as_secs())
}

fn parse_hwnd_token(tok: &str) -> Option<isize> {
    let rest = tok.strip_prefix("hwnd:").or_else(|| tok.strip_prefix("HWND:"))?;
    if let Some(hex) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
        isize::from_str_radix(hex, 16).ok()
    } else {
        rest.parse::<isize>().ok()
    }
}

fn parse_command_entry(default_app: &str, args: &[String]) -> NotifEntry {
    let app = args.get(1).cloned().unwrap_or_else(|| default_app.into());
    let title = args.get(2).cloned().unwrap_or_else(|| "Notification".into());
    let mut hwnd = 0isize;
    let mut body_parts = Vec::new();
    for tok in args.get(3..).unwrap_or(&[]) {
        if hwnd == 0 {
            if let Some(h) = parse_hwnd_token(tok) {
                hwnd = h;
                continue;
            }
        }
        body_parts.push(tok.as_str());
    }
    NotifEntry::new(app, title, body_parts.join(" "), hwnd)
}

enum NotifMsg {
    Access(bool),
    Incoming(NotifEntry),
    Seeded(NotifEntry),
}

pub struct Notifications {
    cfg: NotificationsCfg,
    items: VecDeque<NotifEntry>,
    ignored_apps: Vec<String>,
    filter: NotifCategory,
    history: bool,
    focus_active: bool,
    listener_ready: bool,
    scroll: f32,
    quit: Option<Sender<()>>,
}

impl Notifications {
    pub fn new() -> Self {
        Self {
            cfg: NotificationsCfg::default(),
            items: VecDeque::new(),
            ignored_apps: Vec::new(),
            filter: NotifCategory::All,
            history: false,
            focus_active: false,
            listener_ready: false,
            scroll: 0.0,
            quit: None,
        }
    }

    fn is_ignored(&self, app: &str) -> bool {
        is_ignored_app(&self.cfg.ignored_apps, &self.ignored_apps, app)
    }

    fn mute_app(&mut self, app: &str) {
        let lower = app.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return;
        }
        if !self.ignored_apps.contains(&lower) {
            self.ignored_apps.push(lower);
        }
        let cfg_ig = &self.cfg.ignored_apps;
        let run_ig = &self.ignored_apps;
        self.items.retain(|e| !is_ignored_app(cfg_ig, run_ig, &e.app));
    }

    fn matches_filter(&self, entry: &NotifEntry) -> bool {
        self.history == entry.dismissed && (self.filter == NotifCategory::All || entry.category == self.filter)
    }

    fn filtered_count(&self) -> usize {
        self.items.iter().filter(|e| self.matches_filter(e)).count()
    }

    fn push_entry(&mut self, entry: NotifEntry, cx: &mut Cx, trigger_peek: bool) {
        if self.is_ignored(&entry.app) {
            return;
        }
        let max = self.cfg.max_history.clamp(1, 100);
        if trigger_peek && self.cfg.peek_on_receive {
            let sub = if entry.body.is_empty() { entry.app.clone() } else { entry.body.clone() };
            let accent = category_accent(entry.category);
            let icon = if entry.category == NotifCategory::Agents { Icon::Sparkle } else { Icon::Bell };
            cx.fx.peek(
                Peek::new(icon, accent, entry.title.clone(), sub)
                    .key("notification")
                    .duration_ms(3800)
                    .page(ID)
                    .focus(entry.hwnd),
            );
        }
        self.items.push_front(entry);
        while self.items.len() > max {
            self.items.pop_back();
        }
        cx.fx.redraw = true;
    }
}

fn extract_toast_entry(n: &UserNotification) -> Option<NotifEntry> {
    let app = n
        .AppInfo()
        .ok()
        .and_then(|ai| ai.DisplayInfo().ok())
        .and_then(|di| di.DisplayName().ok())
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Windows".to_string());
    let notif = n.Notification().ok()?;
    let visual = notif.Visual().ok()?;
    let generic = KnownNotificationBindings::ToastGeneric().ok()?;
    let binding = visual.GetBinding(&generic).ok()?;
    let elems = binding.GetTextElements().ok()?;
    let count = elems.Size().unwrap_or(0);
    if count == 0 {
        return None;
    }
    let title = elems.GetAt(0).ok().and_then(|e| e.Text().ok()).map(|s| s.to_string()).unwrap_or_default();
    let mut body_parts = Vec::new();
    for idx in 1..count.min(4) {
        if let Some(txt) = elems.GetAt(idx).ok().and_then(|e| e.Text().ok()).map(|s| s.to_string()) {
            let trimmed = txt.trim();
            if !trimmed.is_empty() {
                body_parts.push(trimmed.to_string());
            }
        }
    }
    if title.trim().is_empty() && body_parts.is_empty() {
        return None;
    }
    let (final_title, final_body) = if title.trim().is_empty() {
        (body_parts.remove(0), body_parts.join(" · "))
    } else {
        (title, body_parts.join(" · "))
    };
    Some(NotifEntry::new(app, final_title, final_body, 0))
}

fn start_listener_worker(bus: Bus, rx: Receiver<()>) {
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let Ok(listener) = UserNotificationListener::Current() else {
        bus.to_module(ID, NotifMsg::Access(false));
        return;
    };
    let status = listener
        .RequestAccessAsync()
        .ok()
        .and_then(|op| op.join().ok())
        .or_else(|| listener.GetAccessStatus().ok())
        .unwrap_or(UserNotificationListenerAccessStatus::Denied);
    if status != UserNotificationListenerAccessStatus::Allowed {
        bus.to_module(ID, NotifMsg::Access(false));
        return;
    }
    bus.to_module(ID, NotifMsg::Access(true));

    let seen = std::sync::Arc::new(std::sync::Mutex::new(HashSet::<u32>::new()));
    let sync_toasts = {
        let listener = listener.clone();
        let bus = bus.clone();
        let seen = seen.clone();
        move |trigger_peeks: bool| {
            let Ok(op) = listener.GetNotificationsAsync(NotificationKinds::Toast) else { return };
            let Ok(list) = op.join() else { return };
            let count = list.Size().unwrap_or(0);
            // Remember only IDs still present in the Windows notification center.
            let mut live = HashSet::new();
            let Ok(mut ids) = seen.lock() else { return };
            for i in 0..count {
                let Ok(item) = list.GetAt(i) else { continue };
                let Ok(id) = item.Id() else { continue };
                if live.insert(id) && !ids.contains(&id) {
                    if let Some(entry) = extract_toast_entry(&item) {
                        if trigger_peeks {
                            bus.to_module(ID, NotifMsg::Incoming(entry));
                        } else {
                            bus.to_module(ID, NotifMsg::Seeded(entry));
                        }
                    }
                }
            }
            *ids = live;
        }
    };

    // Seed existing notifications into the inbox without triggering peeks for old items
    sync_toasts(false);

    let sync_cb = sync_toasts.clone();
    let token = listener
        .NotificationChanged(&TypedEventHandler::<UserNotificationListener, UserNotificationChangedEventArgs>::new(
            move |_, _| {
                sync_cb(true);
                Ok(())
            },
        ))
        .ok();

    // Keep the COM listener & event subscription alive until module stop() without polling CPU.
    let _ = rx.recv();
    if let Some(tok) = token {
        let _ = listener.RemoveNotificationChanged(tok);
    }
}

impl Module for Notifications {
    fn id(&self) -> ModuleId {
        ID
    }
    fn title(&self) -> &str {
        "Notifications"
    }
    fn icon(&self) -> Icon {
        Icon::Bell
    }

    fn start(&mut self, cx: &mut Cx) {
        self.cfg = cx.cfg.notifications.clone();
        self.focus_active = cx.cfg.modules.timer && cx.cfg.timer.focus_suppress_peeks;
        let (tx, rx) = mpsc::channel();
        self.quit = Some(tx);
        let bus = cx.bus.clone();
        let _ = std::thread::Builder::new().name("notif-listener".into()).spawn(move || {
            start_listener_worker(bus, rx);
        });
    }

    fn stop(&mut self) {
        if let Some(tx) = self.quit.take() {
            let _ = tx.send(());
        }
        self.listener_ready = false;
    }

    fn on_message(&mut self, msg: Box<dyn Any + Send>, cx: &mut Cx) {
        let Ok(m) = msg.downcast::<NotifMsg>() else { return };
        match *m {
            NotifMsg::Access(ok) => {
                self.listener_ready = ok;
                cx.fx.redraw = true;
            }
            NotifMsg::Incoming(entry) => {
                self.push_entry(entry, cx, true);
            }
            NotifMsg::Seeded(entry) => {
                self.push_entry(entry, cx, false);
            }
        }
    }

    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {
        match ev {
            SystemEvent::ConfigReloaded => {
                self.cfg = cx.cfg.notifications.clone();
                let cfg_ig = &self.cfg.ignored_apps;
                let run_ig = &self.ignored_apps;
                self.items.retain(|e| !is_ignored_app(cfg_ig, run_ig, &e.app));
                let max = self.cfg.max_history.clamp(1, 100);
                while self.items.len() > max {
                    self.items.pop_back();
                }
            }
            SystemEvent::Command { verb, args } if verb == "focus-state" => {
                let arg = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                self.focus_active = matches!(arg.as_str(), "on" | "1" | "true");
                cx.fx.redraw = true;
            }
            SystemEvent::Command { verb, args } if verb == "focus" => {
                let arg = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "toggle".into());
                self.focus_active = match arg.as_str() {
                    "on" | "1" | "true" => true,
                    "off" | "0" | "false" => false,
                    _ => !self.focus_active,
                };
                cx.fx.redraw = true;
            }
            SystemEvent::Command { verb, args } if verb == "notifications" => {
                let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
                match sub.as_str() {
                    "clear" => {
                        self.history = false;
                        self.items.clear();
                        self.scroll = 0.0;
                        cx.fx.layout_changed = true;
                    }
                    "push" | "add" => {
                        let entry = parse_command_entry("System", args);
                        self.push_entry(entry, cx, true);
                    }
                    "record" => {
                        let entry = parse_command_entry("CLI", args);
                        self.push_entry(entry, cx, false);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn has_page(&self) -> bool {
        true
    }

    fn page_height(&self, w: f32) -> f32 {
        let count = self.filtered_count();
        let height = if count == 0 { 116.0 } else { 30.0 + count.min(4) as f32 * (ROW_H + 4.0) };
        if w < 480.0 {
            height + 28.0
        } else {
            height
        }
    }

    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {
        let narrow = r.w < 480.0;
        let (head, body) = r.split_top(if narrow { 52.0 } else { 24.0 }, 6.0);
        let status_tag = if self.history {
            "DISMISSED"
        } else if self.listener_ready {
            "INBOX · LIVE"
        } else {
            "INBOX"
        };
        let tag_style = TextStyle::new(11.0, palette::TEXT_DIM).semibold();
        let (tag_w, _) = ui.p.measure(status_tag, &tag_style);
        ui.p.text(status_tag, Rect::new(head.x, head.y + 4.0, tag_w + 4.0, 20.0), &tag_style);

        let mut fx_x = head.x + if narrow { 0.0 } else { tag_w + 10.0 };
        for (cat, label, w) in [
            (NotifCategory::All, "All", 34.0),
            (NotifCategory::Agents, "Agents", 54.0),
            (NotifCategory::System, "System", 56.0),
        ] {
            let pr = Rect::new(fx_x, head.bottom() - 23.0, w, 22.0);
            let active = self.filter == cat;
            let accent = category_accent(cat);
            let style = if active {
                ButtonStyle::filled(accent.with_a(0.24)).fg(accent)
            } else {
                ButtonStyle::filled(Color::white(0.06)).fg(palette::TEXT_DIM)
            };
            if ui.pill_button(pr, label, None, style) && !active {
                self.filter = cat;
                self.scroll = 0.0;
                ui.fx.layout_changed = true;
            }
            fx_x += w + 4.0;
        }

        let clr = Rect::new(head.right() - 48.0, head.y + 1.0, 48.0, 22.0);
        if ui.pill_button(clr, "Clear", None, ButtonStyle::filled(Color::white(0.08)).fg(palette::TEXT_DIM)) {
            let history = self.history;
            let filter = self.filter;
            self.items.retain(|e| e.dismissed != history || (filter != NotifCategory::All && filter != e.category));
            self.scroll = 0.0;
            ui.fx.layout_changed = true;
        }
        let test_btn = Rect::new(clr.x - 62.0, head.y + 1.0, 58.0, 22.0);
        if self.history || self.items.iter().any(|e| e.dismissed) {
            let label = if self.history { "Inbox" } else { "History" };
            if ui.pill_button(test_btn, label, None, ButtonStyle::filled(palette::BLUE.with_a(0.2)).fg(palette::BLUE)) {
                self.history = !self.history;
                self.filter = NotifCategory::All;
                self.scroll = 0.0;
                ui.fx.layout_changed = true;
            }
        } else if ui.pill_button(
            test_btn,
            "Test",
            Some(Icon::Bell),
            ButtonStyle::filled(palette::BLUE.with_a(0.22)).fg(palette::BLUE),
        ) {
            let n = self.items.len() + 1;
            let entry = NotifEntry::new(
                "Dynamic Notch".into(),
                format!("Test notification #{n}"),
                "Notifications inbox & peek banner verified".into(),
                0,
            );
            ui.fx.peek(
                Peek::new(Icon::Bell, palette::BLUE, entry.title.clone(), entry.body.clone())
                    .key("notification")
                    .duration_ms(3200)
                    .page(ID),
            );
            self.items.push_front(entry);
            let max = self.cfg.max_history.clamp(1, 100);
            while self.items.len() > max {
                self.items.pop_back();
            }
            ui.fx.layout_changed = true;
        }
        let focus_btn = Rect::new(test_btn.x - 76.0, head.y + 1.0, 72.0, 22.0);
        let focus_style = if self.focus_active {
            ButtonStyle::filled(palette::ORANGE.with_a(0.24)).fg(palette::ORANGE)
        } else {
            ButtonStyle::filled(Color::white(0.07)).fg(palette::TEXT_DIM)
        };
        let focus_label = if self.focus_active { "Focus ON" } else { "Focus" };
        if ui.pill_button(focus_btn, focus_label, None, focus_style) {
            ui.fx.commands.push(("focus".into(), vec!["toggle".into()]));
        }

        let visible_count = self.filtered_count();
        if visible_count == 0 {
            let msg = if self.history {
                "No dismissed notifications in this view"
            } else if self.items.is_empty() {
                "No recent notifications in inbox"
            } else {
                match self.filter {
                    NotifCategory::Agents => "No agent notifications",
                    NotifCategory::System => "No system notifications",
                    NotifCategory::All => "No recent notifications in inbox",
                }
            };
            ui.empty_state(body, Icon::Bell, msg);
            return;
        }

        let step = ROW_H + 4.0;
        let max_scroll = (visible_count as f32 * step - body.h).max(0.0);
        let wheel = ui.wheel(body);
        if wheel != 0.0 {
            self.scroll = (self.scroll - wheel * step).clamp(0.0, max_scroll);
        } else {
            self.scroll = self.scroll.clamp(0.0, max_scroll);
        }

        ui.p.push_clip(body);
        let mut vis_idx = 0usize;
        let mut remove_idx: Option<usize> = None;
        let mut mute_app: Option<String> = None;
        let mut focus_hwnd: Option<isize> = None;

        for (orig_idx, item) in self.items.iter().enumerate() {
            if !self.matches_filter(item) {
                continue;
            }
            let ry = body.y + vis_idx as f32 * step - self.scroll;
            vis_idx += 1;
            if ry + ROW_H < body.y || ry > body.bottom() {
                continue;
            }
            let row = Rect::new(body.x, ry, body.w, ROW_H);
            let del_r = Rect::new(row.right() - 26.0, row.cy() - 10.0, 20.0, 20.0);
            let mute_r = Rect::new(del_r.x - 22.0, row.cy() - 10.0, 20.0, 20.0);
            let click_r = Rect::new(row.x, row.y, (mute_r.x - row.x - 2.0).max(0.0), row.h);

            let row_hover = item.hwnd != 0 && ui.hovered(click_r);
            if row_hover {
                ui.hot = true;
            }
            ui.p.fill_rounded(row, 10.0, if row_hover { palette::CARD_HOVER } else { palette::CARD });

            let accent = category_accent(item.category);
            ui.p.fill_rounded(Rect::new(row.x + 5.0, row.y + 9.0, 3.0, row.h - 18.0), 1.5, accent);

            let icon = if item.category == NotifCategory::Agents { Icon::Sparkle } else { Icon::Bell };
            ui.p.icon(icon, Rect::new(row.x + 15.0, row.cy() - 8.5, 17.0, 17.0), accent);

            let mute_clicked =
                ui.icon_button(mute_r, Icon::Minus, ButtonStyle::default().scale(0.55).fg(palette::TEXT_FAINT));
            let del_clicked = ui.icon_button(
                del_r,
                if self.history { Icon::Plus } else { Icon::Close },
                ButtonStyle::default().scale(0.5).fg(palette::TEXT_FAINT),
            );

            if mute_clicked {
                mute_app = Some(item.app.clone());
            } else if del_clicked {
                remove_idx = Some(orig_idx);
            } else if item.hwnd != 0 && ui.clicked(click_r) {
                focus_hwnd = Some(item.hwnd);
            }

            let tx = row.x + 40.0;
            let tw = (mute_r.x - tx - 6.0).max(10.0);
            let age = fmt_age(item.at);
            let age_style = TextStyle::new(10.5, palette::TEXT_FAINT).medium().right();
            let (age_w, _) = ui.p.measure(&age, &age_style);
            let age_w = (age_w + 4.0).min(tw * 0.35);

            let title = truncate_chars(&one_line(&item.title), 70);
            let sub_raw =
                if item.body.is_empty() { item.app.clone() } else { format!("{} · {}", item.app, item.body) };
            let sub = truncate_chars(&one_line(&sub_raw), 90);
            ui.p.text(
                &title,
                Rect::new(tx, row.y + 5.0, (tw - age_w - 6.0).max(10.0), 17.0),
                &TextStyle::new(12.5, palette::TEXT).semibold(),
            );
            ui.p.text(&age, Rect::new(tx + tw - age_w, row.y + 6.0, age_w, 16.0), &age_style);
            ui.p.text(&sub, Rect::new(tx, row.y + 23.0, tw, 16.0), &TextStyle::new(11.5, palette::TEXT_DIM));
        }
        ui.p.pop_clip();

        if let Some(app) = mute_app {
            self.mute_app(&app);
            ui.fx.layout_changed = true;
        } else if let Some(i) = remove_idx {
            self.items[i].dismissed = !self.history;
            ui.fx.layout_changed = true;
        }

        if let Some(hwnd) = focus_hwnd {
            crate::sys::activate_window(hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn dismissed_entries_are_restorable_and_share_the_history_limit() {
        let mut inbox = Notifications::new();
        inbox.items.push_front(NotifEntry::new("CLI".into(), "Title".into(), String::new(), 0));
        inbox.items[0].dismissed = true;
        assert_eq!(inbox.filtered_count(), 0);
        inbox.history = true;
        assert_eq!(inbox.filtered_count(), 1);
        inbox.items[0].dismissed = false;
        assert_eq!(inbox.filtered_count(), 0);
        inbox.history = false;
        assert_eq!(inbox.filtered_count(), 1);
    }

    #[test]
    fn classify_app_routes_agents_and_system() {
        assert_eq!(classify_app("Claude"), NotifCategory::Agents);
        assert_eq!(classify_app("Claude Code"), NotifCategory::Agents);
        assert_eq!(classify_app("Antigravity"), NotifCategory::Agents);
        assert_eq!(classify_app("Coding Agent"), NotifCategory::Agents);
        assert_eq!(classify_app("AI"), NotifCategory::Agents);
        assert_eq!(classify_app("OpenAI"), NotifCategory::Agents);
        assert_eq!(classify_app("ai-helper"), NotifCategory::Agents);

        assert_eq!(classify_app("Windows"), NotifCategory::System);
        assert_eq!(classify_app("System"), NotifCategory::System);
        assert_eq!(classify_app("Mail"), NotifCategory::System);
        assert_eq!(classify_app("Gmail"), NotifCategory::System);
        assert_eq!(classify_app("Dynamic Notch"), NotifCategory::System);
        assert_eq!(classify_app(""), NotifCategory::System);
    }

    #[test]
    fn fmt_age_boundaries() {
        assert_eq!(fmt_age(Instant::now()), "now");
        assert_eq!(fmt_age_secs(0), "now");
        assert_eq!(fmt_age_secs(9), "now");
        assert_eq!(fmt_age_secs(10), "10s");
        assert_eq!(fmt_age_secs(45), "45s");
        assert_eq!(fmt_age_secs(59), "59s");
        assert_eq!(fmt_age_secs(60), "1m");
        assert_eq!(fmt_age_secs(180), "3m");
        assert_eq!(fmt_age_secs(3599), "59m");
        assert_eq!(fmt_age_secs(3600), "1h");
        assert_eq!(fmt_age_secs(7200), "2h");
        assert_eq!(fmt_age_secs(86400), "1d");
        if let Some(past) = Instant::now().checked_sub(Duration::from_secs(45)) {
            assert_eq!(fmt_age(past), "45s");
        }
    }

    #[test]
    fn runtime_mute_filtering() {
        let mut n = Notifications::new();
        n.items.push_back(NotifEntry::new("Slack".into(), "Ping".into(), "Hi".into(), 0));
        n.items.push_back(NotifEntry::new("Claude Code".into(), "Done".into(), "OK".into(), 0));
        assert!(!n.is_ignored("Slack"));
        assert!(!n.is_ignored("Claude Code"));

        n.mute_app("Slack");
        assert!(n.is_ignored("Slack"));
        assert!(n.is_ignored("  slack  "));
        assert!(!n.is_ignored("Claude Code"));
        assert_eq!(n.items.len(), 1);
        assert_eq!(n.items[0].app, "Claude Code");

        n.cfg.ignored_apps.push("Discord".into());
        assert!(n.is_ignored("discord"));
    }

    #[test]
    fn record_command_parses_optional_hwnd_backward_compatibly() {
        let legacy = parse_command_entry(
            "CLI",
            &["record".into(), "Claude".into(), "Finished".into(), "Build".into(), "green".into()],
        );
        assert_eq!(legacy.app, "Claude");
        assert_eq!(legacy.title, "Finished");
        assert_eq!(legacy.body, "Build green");
        assert_eq!(legacy.hwnd, 0);
        assert_eq!(legacy.category, NotifCategory::Agents);

        let with_hwnd = parse_command_entry(
            "CLI",
            &["record".into(), "Claude".into(), "Finished".into(), "hwnd:12345".into(), "Build".into(), "green".into()],
        );
        assert_eq!(with_hwnd.hwnd, 12345);
        assert_eq!(with_hwnd.body, "Build green");
        assert_eq!(with_hwnd.category, NotifCategory::Agents);

        let hex_hwnd =
            parse_command_entry("CLI", &["record".into(), "Windows".into(), "Update".into(), "hwnd:0x2A".into()]);
        assert_eq!(hex_hwnd.hwnd, 42);
        assert_eq!(hex_hwnd.body, "");
        assert_eq!(hex_hwnd.category, NotifCategory::System);
    }
}
