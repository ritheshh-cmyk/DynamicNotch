//! Unified Agents & AI Hub: integrates Antigravity brain sessions, Claude Code
//! hooks/history/daemon status, In-App Ask AI telemetry, and live agent events.
//!
//! Zero idle CPU: the background watcher blocks on Win32 directory change
//! handles (`FindFirstChangeNotificationW`) + a manual-reset quit event via
//! `WaitForMultipleObjects(..., INFINITE)`. `next_tick()` returns `None` once
//! the 10-second post-event activity pill expires.
//!
//! Security: never reads or logs `.credentials.json`, `.env`, or `settings.json`
//! `env` / `ANTHROPIC_AUTH_TOKEN` values.

use std::any::Any;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
};
use windows::Win32::System::Threading::{
    CreateEventW, SetEvent, WaitForMultipleObjects, WaitForSingleObject, INFINITE,
};

use super::{Activity, CardSize, Cx, Module, ModuleId, Peek, Slot, SystemEvent};
use crate::bus::Bus;
use crate::gfx::{Icon, TextStyle};
use crate::sys::{activate_window, shell_open};
use crate::ui::{ButtonStyle, Ui};
use crate::util::{one_line, palette, truncate_chars, wide, Color, Rect, SendHwnd};

const ID: ModuleId = "agents";
const PAGE_HEIGHT: f32 = 212.0;
const FEED_ROW_H: f32 = 36.0;
const FEED_STEP: f32 = 40.0;
const MAX_FEED_ITEMS: usize = 32;
const ACTIVITY_TTL: Duration = Duration::from_secs(10);
const FULL_TRANSCRIPT_LIMIT: u64 = 2 * 1024 * 1024;
const TAIL_READ_BYTES: u64 = 128 * 1024;
const CLAUDE_CORAL: Color = Color::hex(0xD97757);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentSource {
    Antigravity,
    Claude,
    AskAi,
    Cli,
}

impl AgentSource {
    fn badge(self) -> &'static str {
        match self {
            Self::Antigravity => "AG",
            Self::Claude => "CC",
            Self::AskAi => "AI",
            Self::Cli => "CLI",
        }
    }

    fn color(self) -> Color {
        match self {
            Self::Antigravity => palette::TEAL,
            Self::Claude => CLAUDE_CORAL,
            Self::AskAi => palette::PURPLE,
            Self::Cli => palette::BLUE,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptStats {
    pub user_turns: usize,
    pub planner_replies: usize,
    pub tool_calls: usize,
    pub last_status: String,
    pub last_type: String,
    pub last_created_at: String,
    pub last_user_prompt: String,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct AntigravityConvSummary {
    pub id: String,
    pub dir: PathBuf,
    pub stats: TranscriptStats,
    pub mtime: Option<SystemTime>,
    pub active: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug, Default)]
pub struct AntigravitySnapshot {
    pub total_convs: usize,
    pub active_convs: usize,
    pub user_turns: usize,
    pub planner_replies: usize,
    pub tool_calls: usize,
    pub newest_dir: Option<PathBuf>,
    pub conversations: Vec<AntigravityConvSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeHistoryEntry {
    pub display: String,
    pub timestamp: u64,
    pub project: String,
    pub session_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaudeHistorySummary {
    pub total_prompts: usize,
    pub distinct_sessions: usize,
    pub recent: Vec<ClaudeHistoryEntry>,
}

#[derive(Clone, Debug, Default)]
pub struct ClaudeSnapshot {
    pub history: ClaudeHistorySummary,
    pub supervisor_pid: Option<u64>,
    pub active_workers: usize,
    pub model: Option<String>,
    pub hooks_installed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct HubSnapshot {
    pub antigravity: AntigravitySnapshot,
    pub claude: ClaudeSnapshot,
}

#[derive(Clone, Debug)]
struct AgentEvent {
    source: AgentSource,
    badge: String,
    title: String,
    detail: String,
    timestamp_label: String,
    created_at: Instant,
    hwnd: isize,
    open_path: Option<PathBuf>,
    needs_attention: bool,
}

enum AgentMsg {
    Initial(HubSnapshot),
    Snapshot(HubSnapshot),
}

pub struct Agents {
    antigravity: AntigravitySnapshot,
    claude: ClaudeSnapshot,
    known_ag: HashMap<String, (String, usize)>,
    feed: VecDeque<AgentEvent>,
    scroll: f32,
    last_activity: Option<(Instant, AgentSource, String, bool)>,
    quit_event: Option<isize>,
    worker: Option<std::thread::JoinHandle<()>>,
    hwnd: SendHwnd,
    bus: Option<Bus>,
}

impl Agents {
    pub fn new() -> Self {
        Self {
            antigravity: AntigravitySnapshot::default(),
            claude: ClaudeSnapshot::default(),
            known_ag: HashMap::new(),
            feed: VecDeque::new(),
            scroll: 0.0,
            last_activity: None,
            quit_event: None,
            worker: None,
            hwnd: SendHwnd::new(Default::default()),
            bus: None,
        }
    }

    fn push_feed(&mut self, ev: AgentEvent) {
        self.feed.push_front(ev);
        while self.feed.len() > MAX_FEED_ITEMS {
            self.feed.pop_back();
        }
    }

    fn apply_snapshot(&mut self, snap: HubSnapshot, is_startup: bool, cx: &mut Cx) {
        for conv in &snap.antigravity.conversations {
            let cur = (conv.stats.last_status.clone(), conv.stats.planner_replies);
            if is_startup {
                self.known_ag.insert(conv.id.clone(), cur);
                continue;
            }
            let finished_now = match self.known_ag.get(&conv.id) {
                Some((prev_status, prev_replies)) => {
                    conv.stats.last_status == "DONE"
                        && (prev_status != "DONE" || conv.stats.planner_replies > *prev_replies)
                }
                None => conv.stats.last_status == "DONE" && conv.stats.planner_replies > 0,
            };
            self.known_ag.insert(conv.id.clone(), cur);

            if finished_now {
                let short_id = truncate_chars(&conv.id, 8);
                let detail = if !conv.stats.last_user_prompt.is_empty() {
                    conv.stats.last_user_prompt.clone()
                } else {
                    format!("{short_id} · {} turns · {} tools", conv.stats.user_turns, conv.stats.tool_calls)
                };
                self.push_feed(AgentEvent {
                    source: AgentSource::Antigravity,
                    badge: AgentSource::Antigravity.badge().into(),
                    title: "Antigravity finished".into(),
                    detail: detail.clone(),
                    timestamp_label: short_time(&conv.stats.last_created_at),
                    created_at: cx.now,
                    hwnd: 0,
                    open_path: Some(conv.dir.clone()),
                    needs_attention: false,
                });
                self.last_activity = Some((cx.now, AgentSource::Antigravity, "AG done".into(), false));
                cx.fx.peek(
                    Peek::new(Icon::Sparkle, palette::TEAL, "Antigravity finished", detail)
                        .key("antigravity")
                        .duration_ms(4200)
                        .page(ID),
                );
            }
        }

        if is_startup {
            self.seed_initial_feed(&snap, cx.now);
        }

        self.antigravity = snap.antigravity;
        self.claude = snap.claude;
        cx.fx.redraw = true;
    }

    fn seed_initial_feed(&mut self, snap: &HubSnapshot, now: Instant) {
        if !self.feed.is_empty() {
            return;
        }
        for conv in snap.antigravity.conversations.iter().take(2) {
            let short_id = truncate_chars(&conv.id, 8);
            let detail = if !conv.stats.last_user_prompt.is_empty() {
                conv.stats.last_user_prompt.clone()
            } else {
                format!(
                    "{short_id} · {} turns · {}",
                    conv.stats.user_turns,
                    if conv.stats.last_status.is_empty() { "idle" } else { &conv.stats.last_status }
                )
            };
            self.push_feed(AgentEvent {
                source: AgentSource::Antigravity,
                badge: AgentSource::Antigravity.badge().into(),
                title: format!("Session {short_id}"),
                detail,
                timestamp_label: short_time(&conv.stats.last_created_at),
                created_at: now,
                hwnd: 0,
                open_path: Some(conv.dir.clone()),
                needs_attention: false,
            });
        }
        for entry in snap.claude.history.recent.iter().rev().take(2) {
            let proj = folder_name(&entry.project);
            let title = if proj.is_empty() { "Claude prompt".into() } else { proj };
            self.push_feed(AgentEvent {
                source: AgentSource::Claude,
                badge: AgentSource::Claude.badge().into(),
                title,
                detail: truncate_chars(&one_line(&entry.display), 90),
                timestamp_label: format_unix_ms_hhmm(entry.timestamp),
                created_at: now,
                hwnd: 0,
                open_path: Some(claude_dir()),
                needs_attention: false,
            });
        }
    }

    fn refresh_claude_sync(&mut self) {
        self.claude = scan_claude(&claude_dir());
    }

    fn open_brain_dir(&self) {
        let target = self.antigravity.newest_dir.clone().unwrap_or_else(antigravity_brain_dir);
        let _ = std::fs::create_dir_all(&target);
        shell_open(&target.to_string_lossy());
    }
}

impl Drop for Agents {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Module for Agents {
    fn id(&self) -> ModuleId {
        ID
    }
    fn title(&self) -> &str {
        "Agents"
    }
    fn icon(&self) -> Icon {
        Icon::Pulse
    }

    fn start(&mut self, cx: &mut Cx) {
        self.hwnd = cx.hwnd;
        self.bus = Some(cx.bus.clone());

        // The worker reads history off the UI thread after registering its watches.
        let brain = antigravity_brain_dir();
        let claude = claude_dir();

        if self.quit_event.is_some() || self.worker.is_some() {
            return;
        }
        let Ok(ev) = (unsafe { CreateEventW(None, true, false, None) }) else {
            crate::log!("agents: CreateEventW failed");
            return;
        };
        let ev_raw = ev.0 as isize;
        self.quit_event = Some(ev_raw);
        let bus = cx.bus.clone();
        match std::thread::Builder::new()
            .name("agents-watch".into())
            .spawn(move || watch_worker(brain, claude, ev_raw, bus))
        {
            Ok(handle) => {
                self.worker = Some(handle);
            }
            Err(_) => {
                self.quit_event = None;
                unsafe {
                    let _ = CloseHandle(ev);
                }
            }
        }
    }

    fn stop(&mut self) {
        if let Some(raw) = self.quit_event.take() {
            let ev = HANDLE(raw as *mut _);
            unsafe {
                let _ = SetEvent(ev);
            }
            if let Some(handle) = self.worker.take() {
                let _ = handle.join();
            }
            unsafe {
                let _ = CloseHandle(ev);
            }
        }
    }

    fn on_message(&mut self, msg: Box<dyn Any + Send>, cx: &mut Cx) {
        let Ok(m) = msg.downcast::<AgentMsg>() else {
            return;
        };
        match *m {
            AgentMsg::Initial(snap) => self.apply_snapshot(snap, true, cx),
            AgentMsg::Snapshot(snap) => self.apply_snapshot(snap, false, cx),
        }
    }

    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {
        let SystemEvent::Command { verb, args } = ev else {
            return;
        };
        if verb == "agent" {
            let source_str = args.first().map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or("agent");
            let event_str = args.get(1).map(|s| s.trim()).unwrap_or("done");
            let title = args.get(2).map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or("Agent update").to_string();
            let detail = args.get(3..).map(|s| s.join(" ")).unwrap_or_default();

            let src_lower = source_str.to_ascii_lowercase();
            let source = match src_lower.as_str() {
                "antigravity" | "ag" => AgentSource::Antigravity,
                "claude" | "cc" => AgentSource::Claude,
                "ai" | "ask" => AgentSource::AskAi,
                _ => AgentSource::Cli,
            };
            let badge = if matches!(source, AgentSource::Cli) {
                truncate_chars(&source_str.to_ascii_uppercase(), 3)
            } else {
                source.badge().to_string()
            };
            let ev_lower = event_str.to_ascii_lowercase();
            let needs_attention =
                matches!(ev_lower.as_str(), "attention" | "notification" | "permission" | "needs_input" | "warn");
            let is_error = matches!(ev_lower.as_str(), "error" | "fail" | "failed");
            let (icon, accent, dur_ms) = if is_error {
                (Icon::Close, palette::RED, 5500)
            } else if needs_attention {
                (Icon::Bell, palette::ORANGE, 6000)
            } else {
                (Icon::Sparkle, source.color(), 4200)
            };

            self.push_feed(AgentEvent {
                source,
                badge: badge.clone(),
                title: title.clone(),
                detail: detail.clone(),
                timestamp_label: "now".into(),
                created_at: cx.now,
                hwnd: 0,
                open_path: None,
                needs_attention,
            });
            self.last_activity = Some((
                cx.now,
                source,
                if needs_attention { format!("{badge} !") } else { format!("{badge} done") },
                needs_attention,
            ));
            cx.fx.peek(Peek::new(icon, accent, title, detail).key("agent").duration_ms(dur_ms).page(ID));
            cx.fx.redraw = true;
        } else if verb == "claude-event" {
            // Internal bridge from `app.rs` (`claude` IPC): records event with clickable HWND
            // without duplicating or stealing Peek ownership from `app.rs`.
            let arg = |i: usize| args.get(i).map(|s| s.trim()).unwrap_or("");
            let event_lower = arg(0).to_ascii_lowercase();
            let project = arg(1);
            let message = arg(2);
            let hwnd = arg(3).parse::<isize>().unwrap_or(0);
            let needs_attention = matches!(event_lower.as_str(), "notification" | "attention" | "permission");
            let join = |a: &str, b: &str| match (a.is_empty(), b.is_empty()) {
                (false, false) => format!("{a} · {b}"),
                _ => format!("{a}{b}"),
            };
            let (title, detail) = if needs_attention {
                let msg = if message.is_empty() { "Waiting for your input" } else { message };
                ("Claude needs you".to_string(), join(project, msg))
            } else {
                let sub =
                    if project.is_empty() { "Ready for your next message".to_string() } else { project.to_string() };
                ("Claude finished".to_string(), sub)
            };

            self.push_feed(AgentEvent {
                source: AgentSource::Claude,
                badge: AgentSource::Claude.badge().into(),
                title,
                detail,
                timestamp_label: "now".into(),
                created_at: cx.now,
                hwnd,
                open_path: if hwnd == 0 { Some(claude_dir()) } else { None },
                needs_attention,
            });
            self.last_activity = Some((
                cx.now,
                AgentSource::Claude,
                if needs_attention { "CC !" } else { "CC done" }.into(),
                needs_attention,
            ));
            cx.fx.redraw = true;
        }
    }

    fn next_tick(&self) -> Option<Instant> {
        let (at, _, _, _) = self.last_activity.as_ref()?;
        let expiry = *at + ACTIVITY_TTL;
        if Instant::now() < expiry {
            Some(expiry)
        } else {
            None
        }
    }

    fn on_tick(&mut self, cx: &mut Cx) {
        if let Some((at, _, _, _)) = &self.last_activity {
            if cx.now.saturating_duration_since(*at) >= ACTIVITY_TTL {
                self.last_activity = None;
                cx.fx.redraw = true;
            }
        }
    }

    fn activity(&self) -> Option<Activity> {
        let (at, source, label, attention) = self.last_activity.as_ref()?;
        if at.elapsed() > ACTIVITY_TTL {
            return None;
        }
        let icon = if *attention { Icon::Bell } else { Icon::Sparkle };
        let color = if *attention { palette::ORANGE } else { source.color() };
        Some(Activity {
            priority: 25,
            left: Slot::Icon(icon, color),
            right: Slot::Text(label.clone(), color),
            wing: 2.0,
            page: Some(ID),
        })
    }

    fn card(&self) -> Option<CardSize> {
        Some(CardSize::Small)
    }

    fn draw_card(&mut self, ui: &mut Ui, r: Rect) {
        if ui.card(r, true) {
            ui.fx.open_page = Some(ID);
        }
        let inner = r.inset_xy(12.0, 0.0);
        let accent = if self.last_activity.as_ref().is_some_and(|(at, _, _, _)| at.elapsed() <= ACTIVITY_TTL) {
            palette::GREEN
        } else {
            palette::TEAL
        };
        ui.p.icon(Icon::Pulse, Rect::new(inner.x, r.cy() - 9.0, 18.0, 18.0), accent);
        let summary =
            format!("Agents: {}ag · {}cc", self.antigravity.active_convs, self.claude.history.distinct_sessions);
        ui.p.text(
            &summary,
            Rect::new(inner.x + 26.0, r.y, (inner.w - 26.0).max(10.0), r.h),
            &TextStyle::new(12.5, palette::TEXT).medium(),
        );
    }

    fn has_page(&self) -> bool {
        true
    }

    fn page_height(&self, _width: f32) -> f32 {
        PAGE_HEIGHT
    }

    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {
        // --- Header + 3 action buttons -------------------------------------
        let (head, rest) = r.split_top(24.0, 6.0);
        let test_w = 74.0;
        let brain_w = 84.0;
        let hook_w = if self.claude.hooks_installed { 112.0 } else { 134.0 };

        let test_btn = Rect::new(head.right() - test_w, head.y + 1.0, test_w, 22.0);
        let brain_btn = Rect::new(test_btn.x - 6.0 - brain_w, head.y + 1.0, brain_w, 22.0);
        let hook_btn = Rect::new(brain_btn.x - 6.0 - hook_w, head.y + 1.0, hook_w, 22.0);
        let cap_w = (hook_btn.x - head.x - 8.0).max(60.0);
        ui.caption(if cap_w < 100.0 { "AGENTS" } else { "AGENT & AI HUB" }, Rect::new(head.x, head.y, cap_w, head.h));

        let hook_style = if self.claude.hooks_installed {
            ButtonStyle::filled(palette::GREEN.with_a(0.22)).fg(palette::GREEN)
        } else {
            ButtonStyle::filled(CLAUDE_CORAL.with_a(0.22)).fg(CLAUDE_CORAL)
        };
        let hook_label = if self.claude.hooks_installed { "Claude Hook ✓" } else { "Install Claude Hook" };
        let hook_icon = self.claude.hooks_installed.then_some(Icon::Check);
        if ui.pill_button(hook_btn, hook_label, hook_icon, hook_style) {
            match install_claude_hooks() {
                Ok(changed) => {
                    self.refresh_claude_sync();
                    let msg = if changed {
                        "Claude Stop & Notification hooks installed"
                    } else {
                        "Claude hooks already installed"
                    };
                    self.push_feed(AgentEvent {
                        source: AgentSource::Claude,
                        badge: "CC".into(),
                        title: if changed { "Hooks installed".into() } else { "Hooks verified".into() },
                        detail: msg.into(),
                        timestamp_label: "now".into(),
                        created_at: ui.now,
                        hwnd: 0,
                        open_path: Some(claude_dir()),
                        needs_attention: false,
                    });
                    ui.fx.peek(
                        Peek::new(Icon::Check, palette::GREEN, "Claude Code Hooks", msg)
                            .key("claude-hook")
                            .duration_ms(3200)
                            .page(ID),
                    );
                }
                Err(e) => {
                    ui.fx.peek(
                        Peek::new(Icon::Close, palette::RED, "Hook install failed", e)
                            .key("claude-hook")
                            .duration_ms(4000)
                            .page(ID),
                    );
                }
            }
        }

        if ui.pill_button(
            brain_btn,
            "Open Brain",
            Some(Icon::Folder),
            ButtonStyle::filled(Color::white(0.08)).fg(palette::TEXT_DIM),
        ) {
            self.open_brain_dir();
        }

        if ui.pill_button(
            test_btn,
            "Test Peek",
            Some(Icon::Sparkle),
            ButtonStyle::filled(palette::TEAL.with_a(0.20)).fg(palette::TEAL),
        ) {
            self.push_feed(AgentEvent {
                source: AgentSource::Antigravity,
                badge: "AG".into(),
                title: "Test Agent Peek".into(),
                detail: "Agent & AI Hub live feed verified".into(),
                timestamp_label: "now".into(),
                created_at: ui.now,
                hwnd: 0,
                open_path: self.antigravity.newest_dir.clone(),
                needs_attention: false,
            });
            self.last_activity = Some((ui.now, AgentSource::Antigravity, "AG test".into(), false));
            ui.fx.peek(
                Peek::new(Icon::Sparkle, palette::TEAL, "Agent & AI Hub", "Test agent peek & live feed")
                    .key("agent")
                    .duration_ms(3200)
                    .page(ID),
            );
        }

        // --- 3 Summary Tiles across width ----------------------------------
        let (tiles_r, feed_r) = rest.split_top(58.0, 8.0);
        let gap = 8.0;
        let tw = ((tiles_r.w - 2.0 * gap) / 3.0).max(40.0);

        // Tile 1: Antigravity
        let t1 = Rect::new(tiles_r.x, tiles_r.y, tw, tiles_r.h);
        if ui.card(t1, true) {
            self.open_brain_dir();
        }
        draw_summary_tile(
            ui,
            t1,
            Icon::Sparkle,
            palette::TEAL,
            "Antigravity",
            &format!("{} active · {} convs", self.antigravity.active_convs, self.antigravity.total_convs),
            &format!("{} turns · {} tools", self.antigravity.user_turns, self.antigravity.tool_calls),
        );

        // Tile 2: Claude Code
        let t2 = Rect::new(t1.right() + gap, tiles_r.y, tw, tiles_r.h);
        if ui.card(t2, true) {
            let dir = claude_dir();
            let _ = std::fs::create_dir_all(&dir);
            shell_open(&dir.to_string_lossy());
        }
        let cc_sub = match (&self.claude.model, self.claude.active_workers) {
            (Some(m), w) if w > 0 => format!("{} · {w}w", truncate_chars(m, 14)),
            (Some(m), _) => truncate_chars(m, 22),
            (None, w) if w > 0 => format!("daemon: {w} workers"),
            (None, _) => {
                if self.claude.supervisor_pid.is_some() {
                    "daemon online".into()
                } else {
                    "no active daemon".into()
                }
            }
        };
        draw_summary_tile(
            ui,
            t2,
            Icon::Bolt,
            CLAUDE_CORAL,
            "Claude Code",
            &format!("{} sess · {} prompts", self.claude.history.distinct_sessions, self.claude.history.total_prompts),
            &cc_sub,
        );

        // Tile 3: Ask AI (telemetry from `super::ai::usage_snapshot()`)
        let t3 = Rect::new(t2.right() + gap, tiles_r.y, tw, tiles_r.h);
        if ui.card(t3, true) {
            ui.fx.open_page = Some("ai");
        }
        let (ai_reqs, ai_tokens, _) = super::ai::usage_snapshot();
        draw_summary_tile(
            ui,
            t3,
            Icon::Globe,
            palette::PURPLE,
            "Ask AI",
            &format!("{ai_reqs} reqs · ~{} tok", format_compact_count(ai_tokens)),
            "Click to open Ask AI",
        );

        // --- Scrollable Live Agent Activity Feed ---------------------------
        if self.feed.is_empty() {
            ui.empty_state(feed_r, Icon::Pulse, "No agent activity yet — run a turn or click Test Peek");
            return;
        }

        let total_h = self.feed.len() as f32 * FEED_STEP - 4.0;
        let max_scroll = (total_h - feed_r.h).max(0.0);
        let wheel = ui.wheel(feed_r);
        if wheel != 0.0 {
            self.scroll = (self.scroll - wheel * FEED_STEP).clamp(0.0, max_scroll);
        } else {
            self.scroll = self.scroll.clamp(0.0, max_scroll);
        }

        let mut focus_hwnd: Option<isize> = None;
        let mut open_target: Option<PathBuf> = None;

        ui.p.push_clip(feed_r);
        for (i, item) in self.feed.iter().enumerate() {
            let ry = feed_r.y + i as f32 * FEED_STEP - self.scroll;
            if ry + FEED_ROW_H < feed_r.y || ry > feed_r.bottom() {
                continue;
            }
            let row = Rect::new(feed_r.x, ry, feed_r.w, FEED_ROW_H);
            let clickable = item.hwnd != 0 || item.open_path.is_some();
            let hover = clickable && ui.hovered(row);
            if hover {
                ui.hot = true;
            }
            ui.p.fill_rounded(row, 10.0, if hover { palette::CARD_HOVER } else { palette::CARD });

            let src_color = if item.needs_attention { palette::ORANGE } else { item.source.color() };
            let badge_r = Rect::new(row.x + 8.0, row.cy() - 10.0, 32.0, 20.0);
            ui.p.fill_rounded(badge_r, 6.0, src_color.with_a(0.20));
            ui.p.text(&item.badge, badge_r, &TextStyle::new(10.0, src_color).semibold().center());

            let age_text = if item.timestamp_label == "now" {
                format_age(item.created_at.elapsed())
            } else {
                item.timestamp_label.clone()
            };
            let right_w = if clickable { 66.0 } else { 48.0 };
            let right_r = Rect::new(row.right() - right_w - 8.0, row.y, right_w, row.h);
            if clickable {
                let ic = if item.hwnd != 0 { Icon::Link } else { Icon::Folder };
                ui.p.icon(ic, Rect::new(row.right() - 20.0, row.cy() - 6.0, 12.0, 12.0), palette::TEXT_FAINT);
                ui.p.text(
                    &age_text,
                    Rect::new(right_r.x, row.y, right_w - 16.0, row.h),
                    &TextStyle::new(10.5, palette::TEXT_FAINT).mono().right(),
                );
            } else {
                ui.p.text(&age_text, right_r, &TextStyle::new(10.5, palette::TEXT_FAINT).mono().right());
            }

            let tx = badge_r.right() + 8.0;
            let tw = (right_r.x - tx - 8.0).max(20.0);
            let title = truncate_chars(&one_line(&item.title), 50);
            let detail = truncate_chars(&one_line(&item.detail), 75);
            if detail.is_empty() {
                ui.p.text(&title, Rect::new(tx, row.y, tw, row.h), &TextStyle::new(12.0, palette::TEXT).semibold());
            } else {
                ui.p.text(
                    &title,
                    Rect::new(tx, row.y + 3.0, tw, 15.0),
                    &TextStyle::new(12.0, palette::TEXT).semibold(),
                );
                ui.p.text(&detail, Rect::new(tx, row.y + 18.0, tw, 14.0), &TextStyle::new(11.0, palette::TEXT_DIM));
            }

            if clickable && ui.clicked(row) {
                if item.hwnd != 0 {
                    focus_hwnd = Some(item.hwnd);
                } else if let Some(path) = &item.open_path {
                    open_target = Some(path.clone());
                }
            }
        }
        ui.p.pop_clip();

        if let Some(hwnd) = focus_hwnd {
            activate_window(hwnd);
        } else if let Some(path) = open_target {
            shell_open(&path.to_string_lossy());
        }
    }
}

fn draw_summary_tile(ui: &mut Ui, r: Rect, icon: Icon, accent: Color, title: &str, line1: &str, line2: &str) {
    let inner = r.inset_xy(10.0, 7.0);
    ui.p.icon(icon, Rect::new(inner.x, inner.y + 1.0, 12.0, 12.0), accent);
    ui.p.text(
        title,
        Rect::new(inner.x + 16.0, inner.y, (inner.w - 16.0).max(10.0), 14.0),
        &TextStyle::new(11.0, accent).semibold(),
    );
    ui.p.text(line1, Rect::new(inner.x, inner.y + 16.0, inner.w, 15.0), &TextStyle::new(11.5, palette::TEXT).medium());
    ui.p.text(line2, Rect::new(inner.x, inner.y + 31.0, inner.w, 13.0), &TextStyle::new(10.5, palette::TEXT_DIM));
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

fn user_profile_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

fn antigravity_brain_dir() -> PathBuf {
    user_profile_dir().join(".gemini").join("antigravity").join("brain")
}

fn claude_dir() -> PathBuf {
    user_profile_dir().join(".claude")
}

// ---------------------------------------------------------------------------
// Zero-Idle-CPU Win32 Watcher
// ---------------------------------------------------------------------------

fn watch_worker(brain_dir: PathBuf, claude_dir: PathBuf, quit_raw: isize, bus: Bus) {
    let quit_ev = HANDLE(quit_raw as *mut _);
    let flags = FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME;

    let open_watch = |dir: &Path| -> Option<HANDLE> {
        if !dir.exists() {
            return None;
        }
        let w = wide(&dir.to_string_lossy());
        unsafe { FindFirstChangeNotificationW(PCWSTR(w.as_ptr()), true, flags).ok() }
    };

    let mut watches: Vec<HANDLE> = [&brain_dir, &claude_dir].into_iter().filter_map(|p| open_watch(p)).collect();

    let initial = HubSnapshot { antigravity: scan_antigravity(&brain_dir), claude: scan_claude(&claude_dir) };
    bus.to_module(ID, AgentMsg::Initial(initial));
    while !watches.is_empty() {
        let mut handles: Vec<HANDLE> = Vec::with_capacity(1 + watches.len());
        handles.push(quit_ev);
        handles.extend(watches.iter().copied());

        let r = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if r == WAIT_OBJECT_0 {
            break;
        }

        let idx = (r.0.saturating_sub(WAIT_OBJECT_0.0)) as usize;
        if idx >= 1 && idx <= watches.len() {
            let h = watches[idx - 1];
            // Coalesce bursty JSONL/JSON writes while staying instantly interruptible on stop().
            if unsafe { WaitForSingleObject(quit_ev, 180) } == WAIT_OBJECT_0 {
                break;
            }
            if unsafe { FindNextChangeNotification(h) }.is_err() {
                unsafe {
                    let _ = FindCloseChangeNotification(h);
                }
                watches.remove(idx - 1);
            }
            let snap = HubSnapshot { antigravity: scan_antigravity(&brain_dir), claude: scan_claude(&claude_dir) };
            bus.to_module(ID, AgentMsg::Snapshot(snap));
        } else {
            // Unexpected wait failure: exit cleanly rather than spinning.
            break;
        }
    }

    unsafe {
        for h in watches {
            let _ = FindCloseChangeNotification(h);
        }
    }
}

// ---------------------------------------------------------------------------
// Antigravity Reader
// ---------------------------------------------------------------------------

pub fn scan_antigravity(brain_dir: &Path) -> AntigravitySnapshot {
    let Ok(entries) = std::fs::read_dir(brain_dir) else {
        return AntigravitySnapshot::default();
    };

    let mut dirs: Vec<(String, PathBuf, Option<SystemTime>)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case("tempmediaStorage") || name.starts_with('.') {
            continue;
        }
        let mtime = latest_conv_mtime(&path);
        dirs.push((name, path, mtime));
    }

    dirs.sort_by_key(|a| std::cmp::Reverse(a.2));

    let total_convs = dirs.len();
    let newest_dir = dirs.first().map(|d| d.1.clone());
    let mut active_convs = 0usize;
    let mut total_user_turns = 0usize;
    let mut total_planner_replies = 0usize;
    let mut total_tool_calls = 0usize;
    let mut conversations = Vec::new();
    let now_sys = SystemTime::now();

    for (id, dir, mtime) in dirs.into_iter().take(12) {
        let tx_path = dir.join(".system_generated").join("logs").join("transcript.jsonl");
        let stats = read_transcript_bounded(&tx_path);
        let recent_mtime =
            mtime.and_then(|t| now_sys.duration_since(t).ok()).is_some_and(|d| d <= Duration::from_secs(15 * 60));
        let in_progress = !stats.last_status.is_empty() && stats.last_status != "DONE";
        let active = in_progress || recent_mtime;

        if active {
            active_convs += 1;
        }
        total_user_turns += stats.user_turns;
        total_planner_replies += stats.planner_replies;
        total_tool_calls += stats.tool_calls;

        conversations.push(AntigravityConvSummary { id, dir, stats, mtime, active });
    }

    AntigravitySnapshot {
        total_convs,
        active_convs,
        user_turns: total_user_turns,
        planner_replies: total_planner_replies,
        tool_calls: total_tool_calls,
        newest_dir,
        conversations,
    }
}

fn latest_conv_mtime(conv_dir: &Path) -> Option<SystemTime> {
    let mut best = std::fs::metadata(conv_dir).and_then(|m| m.modified()).ok();
    let tx = conv_dir.join(".system_generated").join("logs").join("transcript.jsonl");
    if let Ok(m) = std::fs::metadata(&tx).and_then(|m| m.modified()) {
        best = Some(best.map_or(m, |b| b.max(m)));
    }
    for tasks_dir in [conv_dir.join("tasks"), conv_dir.join(".system_generated").join("tasks")] {
        if let Ok(rd) = std::fs::read_dir(&tasks_dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("log")) {
                    if let Ok(m) = ent.metadata().and_then(|m| m.modified()) {
                        best = Some(best.map_or(m, |b| b.max(m)));
                    }
                }
            }
        }
    }
    best
}

fn read_transcript_bounded(path: &Path) -> TranscriptStats {
    let Ok(mut file) = File::open(path) else {
        return TranscriptStats::default();
    };
    let Ok(meta) = file.metadata() else {
        return TranscriptStats::default();
    };
    let len = meta.len();
    if len == 0 {
        return TranscriptStats::default();
    }

    let text = if len > FULL_TRANSCRIPT_LIMIT {
        let start = len.saturating_sub(TAIL_READ_BYTES);
        if file.seek(SeekFrom::Start(start)).is_err() {
            return TranscriptStats::default();
        }
        let mut buf = Vec::with_capacity(TAIL_READ_BYTES as usize);
        if file.read_to_end(&mut buf).is_err() {
            return TranscriptStats::default();
        }
        let lossy = String::from_utf8_lossy(&buf);
        // Drop the first potentially partial line when seeking into the middle of UTF-8 JSONL.
        match lossy.find('\n') {
            Some(pos) => lossy[pos + 1..].to_string(),
            None => String::new(),
        }
    } else {
        let mut buf = Vec::with_capacity(len as usize);
        if file.read_to_end(&mut buf).is_err() {
            return TranscriptStats::default();
        }
        String::from_utf8_lossy(&buf).into_owned()
    };

    parse_antigravity_transcript_tail(&text)
}

pub fn parse_antigravity_transcript_tail(content: &str) -> TranscriptStats {
    let mut stats = TranscriptStats::default();
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let step_type = v.get("type").and_then(Value::as_str).unwrap_or("");
        if !step_type.is_empty() {
            stats.last_type = step_type.to_string();
        }
        match step_type {
            "USER_INPUT" => {
                stats.user_turns += 1;
                if let Some(c) = v.get("content").and_then(Value::as_str) {
                    let clean = truncate_chars(&one_line(c), 90);
                    if !clean.is_empty() {
                        stats.last_user_prompt = clean;
                    }
                }
            }
            "PLANNER_RESPONSE" => stats.planner_replies += 1,
            _ => {}
        }
        if let Some(tc) = v.get("tool_calls") {
            match tc {
                Value::Array(arr) => stats.tool_calls += arr.len(),
                Value::Object(_) => stats.tool_calls += 1,
                Value::String(s) if !s.is_empty() => stats.tool_calls += 1,
                _ => {}
            }
        }
        if let Some(st) = v.get("status").and_then(Value::as_str) {
            if !st.is_empty() {
                stats.last_status = st.to_string();
            }
        }
        if let Some(ts) = v.get("created_at").and_then(Value::as_str) {
            if !ts.is_empty() {
                stats.last_created_at = ts.to_string();
            }
        }
    }
    stats
}

// ---------------------------------------------------------------------------
// Claude Code Reader + Hook Installer
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ClaudeHistoryAcc {
    total_prompts: usize,
    sessions: HashSet<String>,
    recent: VecDeque<ClaudeHistoryEntry>,
}

impl ClaudeHistoryAcc {
    fn push_line(&mut self, raw: &str) {
        let line = raw.trim();
        if line.is_empty() {
            return;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let display = v.get("display").and_then(Value::as_str).unwrap_or("").to_string();
        let timestamp = v.get("timestamp").and_then(Value::as_u64).unwrap_or(0);
        let project = v.get("project").and_then(Value::as_str).unwrap_or("").to_string();
        let session_id = v.get("sessionId").and_then(Value::as_str).unwrap_or("").to_string();

        self.total_prompts += 1;
        if !session_id.is_empty() {
            self.sessions.insert(session_id.clone());
        }
        self.recent.push_back(ClaudeHistoryEntry { display, timestamp, project, session_id });
        while self.recent.len() > 3 {
            self.recent.pop_front();
        }
    }

    fn finish(self) -> ClaudeHistorySummary {
        ClaudeHistorySummary {
            total_prompts: self.total_prompts,
            distinct_sessions: self.sessions.len(),
            recent: self.recent.into_iter().collect(),
        }
    }
}

#[cfg(test)]
pub fn parse_claude_history_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> ClaudeHistorySummary {
    let mut acc = ClaudeHistoryAcc::default();
    for line in lines {
        acc.push_line(line);
    }
    acc.finish()
}

pub fn scan_claude(claude_dir: &Path) -> ClaudeSnapshot {
    let mut snap = ClaudeSnapshot::default();

    // 1. history.jsonl (streamed line-by-line)
    if let Ok(file) = File::open(claude_dir.join("history.jsonl")) {
        let mut reader = BufReader::new(file);
        let mut acc = ClaudeHistoryAcc::default();
        let mut buf = String::new();
        while reader.read_line(&mut buf).unwrap_or(0) > 0 {
            acc.push_line(&buf);
            buf.clear();
        }
        snap.history = acc.finish();
    }

    // 2. daemon.status.json
    if let Ok(raw) = std::fs::read_to_string(claude_dir.join("daemon.status.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            snap.supervisor_pid = v.get("supervisorPid").and_then(Value::as_u64);
            snap.active_workers = match v.get("workers") {
                Some(Value::Object(m)) => m.len(),
                Some(Value::Array(a)) => a.len(),
                _ => 0,
            };
        }
    }

    // 3. settings.json (ONLY read `model` and `hooks`; NEVER read/log `env` or `.credentials.json`)
    if let Ok(raw) = std::fs::read_to_string(claude_dir.join("settings.json")) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            snap.model = v.get("model").and_then(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            if let Some(hooks) = v.get("hooks").and_then(Value::as_object) {
                snap.hooks_installed =
                    has_dynamic_notch_hook(hooks, "Stop") && has_dynamic_notch_hook(hooks, "Notification");
            }
        }
    }

    snap
}

fn is_dynamic_notch_command(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    if lower.contains("dynamic-notch") || lower.contains("dynamicnotch") {
        return true;
    }
    if let Some(stem) =
        std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.to_string_lossy().to_ascii_lowercase()))
    {
        if !stem.is_empty() && lower.contains(&stem) {
            return true;
        }
    }
    false
}

fn has_dynamic_notch_hook(hooks_obj: &serde_json::Map<String, Value>, event: &str) -> bool {
    let Some(arr) = hooks_obj.get(event).and_then(Value::as_array) else {
        return false;
    };
    arr.iter().any(|entry| {
        if entry.get("command").and_then(Value::as_str).is_some_and(is_dynamic_notch_command) {
            return true;
        }
        entry.get("hooks").and_then(Value::as_array).is_some_and(|inner| {
            inner.iter().any(|h| h.get("command").and_then(Value::as_str).is_some_and(is_dynamic_notch_command))
        })
    })
}

pub fn merge_claude_hooks_json(root: &mut Value, command: &str) -> Result<bool, String> {
    if root.is_null() {
        *root = json!({});
    }
    let Some(obj) = root.as_object_mut() else {
        return Err("settings.json root must be a JSON object".into());
    };
    if !obj.contains_key("hooks") || obj.get("hooks").is_some_and(Value::is_null) {
        obj.insert("hooks".into(), json!({}));
    }
    let Some(hooks_obj) = obj.get_mut("hooks").and_then(Value::as_object_mut) else {
        return Err("settings.json 'hooks' must be a JSON object".into());
    };

    let mut changed = false;
    for event in ["Stop", "Notification"] {
        if has_dynamic_notch_hook(hooks_obj, event) {
            continue;
        }
        let arr_val = hooks_obj.entry(event).or_insert_with(|| json!([]));
        let Some(arr) = arr_val.as_array_mut() else {
            return Err(format!("settings.json 'hooks.{event}' must be an array"));
        };
        arr.push(json!({
            "matcher": "",
            "hooks": [{
                "type": "command",
                "command": command
            }]
        }));
        changed = true;
    }
    Ok(changed)
}

pub fn install_claude_hooks() -> Result<bool, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let cmd = format!("\"{}\" claude", exe.display());
    install_claude_hooks_in(&claude_dir(), &cmd)
}

fn install_claude_hooks_in(dir: &Path, command: &str) -> Result<bool, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create_dir_all failed: {e}"))?;
    let settings_path = dir.join("settings.json");
    let bak_path = dir.join("settings.json.dn-bak");

    let (existed, raw) = match std::fs::read_to_string(&settings_path) {
        Ok(s) => (true, s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (false, "{}".to_string()),
        Err(e) => return Err(format!("read settings.json failed: {e}")),
    };

    let mut root: Value = serde_json::from_str(&raw).map_err(|e| format!("settings.json parse error: {e}"))?;
    let changed = merge_claude_hooks_json(&mut root, command)?;
    if !changed {
        return Ok(false);
    }

    if existed {
        std::fs::write(&bak_path, &raw).map_err(|e| format!("backup write failed: {e}"))?;
    }

    let formatted = serde_json::to_string_pretty(&root).map_err(|e| format!("serialize settings.json failed: {e}"))?;
    std::fs::write(&settings_path, format!("{formatted}\n")).map_err(|e| format!("write settings.json failed: {e}"))?;

    Ok(true)
}

// ---------------------------------------------------------------------------
// Formatting Helpers
// ---------------------------------------------------------------------------

fn folder_name(path: &str) -> String {
    let p = path.trim().trim_end_matches(['\\', '/']);
    p.rsplit(['\\', '/']).next().unwrap_or(p).to_string()
}

fn short_time(iso: &str) -> String {
    // e.g. "2026-05-27T17:36:49Z" -> "17:36"
    if let Some(t_pos) = iso.find('T') {
        let rest = &iso[t_pos + 1..];
        if rest.len() >= 5 {
            return rest[..5].to_string();
        }
    }
    "—".into()
}

fn format_unix_ms_hhmm(ms: u64) -> String {
    if ms == 0 {
        return "—".into();
    }
    let secs = ms / 1000;
    let now_secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(secs);
    if now_secs >= secs {
        let diff = now_secs - secs;
        if diff < 60 {
            return format!("{diff}s");
        } else if diff < 3600 {
            return format!("{}m", diff / 60);
        } else if diff < 86400 {
            return format!("{}h", diff / 3600);
        } else {
            return format!("{}d", diff / 86400);
        }
    }
    "—".into()
}

fn format_age(d: Duration) -> String {
    let s = d.as_secs();
    if s < 5 {
        "now".into()
    } else if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m", s / 60)
    } else {
        format!("{}h", s / 3600)
    }
}

fn format_compact_count(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_antigravity_transcript_tail_counts_and_status() {
        let sample = [
            r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","created_at":"2026-05-27T17:36:49Z","content":"Add agents hub"}"#,
            r#"{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-05-27T17:36:56Z","tool_calls":[{"id":"1"},{"id":"2"}]}"#,
            r#"{"step_index":2,"type":"CODE_ACTION","status":"DONE","created_at":"2026-05-27T17:37:02Z","tool_calls":[{"id":"3"}]}"#,
            r#"{"step_index":3,"type":"USER_INPUT","status":"DONE","created_at":"2026-05-27T17:38:00Z","content":"Run tests"}"#,
            r#"{"step_index":4,"type":"PLANNER_RESPONSE","status":"RUNNING","created_at":"2026-05-27T17:38:05Z"}"#,
            "{partial truncated json",
        ]
        .join("\n");

        let stats = parse_antigravity_transcript_tail(&sample);
        assert_eq!(stats.user_turns, 2);
        assert_eq!(stats.planner_replies, 2);
        assert_eq!(stats.tool_calls, 3);
        assert_eq!(stats.last_status, "RUNNING");
        assert_eq!(stats.last_type, "PLANNER_RESPONSE");
        assert_eq!(stats.last_created_at, "2026-05-27T17:38:05Z");
        assert_eq!(stats.last_user_prompt, "Run tests");
    }

    #[test]
    fn parse_claude_history_lines_counts_sessions_and_recent_three() {
        let lines = [
            r#"{"display":"first","timestamp":1000,"project":"C:\\proj\\a","sessionId":"s1"}"#,
            r#"{"display":"second","timestamp":2000,"project":"C:\\proj\\a","sessionId":"s1"}"#,
            r#"{"display":"third","timestamp":3000,"project":"C:\\proj\\b","sessionId":"s2"}"#,
            r#"{"display":"fourth","timestamp":4000,"project":"C:\\proj\\c","sessionId":"s3"}"#,
            "not json",
        ];

        let summary = parse_claude_history_lines(lines);
        assert_eq!(summary.total_prompts, 4);
        assert_eq!(summary.distinct_sessions, 3);
        assert_eq!(summary.recent.len(), 3);
        assert_eq!(summary.recent[0].display, "second");
        assert_eq!(summary.recent[1].display, "third");
        assert_eq!(summary.recent[2].display, "fourth");
    }

    #[test]
    fn merge_claude_hooks_json_preserves_env_model_and_is_idempotent() {
        let mut val = json!({
            "model": "claude-sonnet-4-5",
            "env": {
                "ANTHROPIC_AUTH_TOKEN": "redacted-placeholder",
                "CUSTOM_FLAG": "1"
            },
            "hooks": {
                "PreToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "command", "command": "echo hi" }] }]
            }
        });

        let cmd = "\"C:\\Apps\\dynamic-notch.exe\" claude";
        assert_eq!(merge_claude_hooks_json(&mut val, cmd), Ok(true));
        // Second call must be a no-op (idempotent).
        assert_eq!(merge_claude_hooks_json(&mut val, cmd), Ok(false));

        assert_eq!(val.get("model").and_then(Value::as_str), Some("claude-sonnet-4-5"));
        assert_eq!(val.get("env").and_then(|e| e.get("CUSTOM_FLAG")).and_then(Value::as_str), Some("1"));
        let hooks = val.get("hooks").and_then(Value::as_object).unwrap();
        assert!(hooks.contains_key("PreToolUse"));
        assert!(has_dynamic_notch_hook(hooks, "Stop"));
        assert!(has_dynamic_notch_hook(hooks, "Notification"));
        assert_eq!(hooks["Stop"].as_array().unwrap().len(), 1);
        assert_eq!(hooks["Notification"].as_array().unwrap().len(), 1);

        // Also detect PascalCase DynamicNotch.exe commands idempotently.
        let mut pascal = json!({
            "hooks": {
                "Stop": [{ "matcher": "", "hooks": [{ "type": "command", "command": "\"C:\\Apps\\DynamicNotch.exe\" claude" }] }],
                "Notification": [{ "matcher": "", "hooks": [{ "type": "command", "command": "\"C:\\Apps\\DynamicNotch.exe\" claude" }] }]
            }
        });
        assert_eq!(merge_claude_hooks_json(&mut pascal, "\"C:\\Apps\\DynamicNotch.exe\" claude"), Ok(false));
    }
}
