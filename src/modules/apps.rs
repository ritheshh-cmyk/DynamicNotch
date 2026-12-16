//! Universal active-application context, live call activity, and quick window switcher.
//!
//! Uses an out-of-context `SetWinEventHook` on a dedicated `"apps-watch"` thread
//! blocked inside `GetMessageW` — zero polling and zero idle CPU. Window list
//! snapshots are refreshed lazily only when the notch expands.

use std::any::Any;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Threading::{
    GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EnumWindows, GetClassNameW, GetForegroundWindow, GetMessageW, GetWindow, GetWindowLongW,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PeekMessageW,
    PostThreadMessageW, SetForegroundWindow, ShowWindow, TranslateMessage, CHILDID_SELF, EVENT_OBJECT_NAMECHANGE,
    EVENT_SYSTEM_FOREGROUND, GWL_EXSTYLE, GW_OWNER, MSG, OBJID_WINDOW, PM_NOREMOVE, SW_RESTORE, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_QUIT, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

use super::{Activity, CardSize, Cx, Module, ModuleId, Slot, SystemEvent};
use crate::bus::Bus;
use crate::gfx::{Icon, TextStyle};
use crate::sys::clip;
use crate::ui::{ButtonStyle, Ui};
use crate::util::{one_line, palette, truncate_chars, Color, Rect, SendHwnd};

const ID: ModuleId = "apps";
const MAX_WINDOWS: usize = 8;
const ROW_H: f32 = 34.0;
const COPIED_BADGE_TTL: Duration = Duration::from_millis(1500);

static SELF_HWND: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

struct HookState {
    bus: Bus,
    last_hwnd: isize,
    last_title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppKind {
    Ide,
    Browser,
    Meeting,
    Media,
    Terminal,
    Design,
    Explorer,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppInfo {
    pub hwnd: isize,
    pub exe: String,
    pub name: String,
    pub title: String,
    pub kind: AppKind,
    pub context: String,
}

enum AppsMsg {
    Foreground(AppInfo),
}

pub struct Apps {
    hwnd: SendHwnd,
    current: Option<AppInfo>,
    windows: Vec<AppInfo>,
    scroll: f32,
    copied_at: Option<Instant>,
    thread_id: Arc<AtomicU32>,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Apps {
    pub fn new() -> Self {
        Self {
            hwnd: SendHwnd::new(Default::default()),
            current: None,
            windows: Vec::new(),
            scroll: 0.0,
            copied_at: None,
            thread_id: Arc::new(AtomicU32::new(0)),
            stopped: Arc::new(AtomicBool::new(false)),
            thread: None,
        }
    }

    fn refresh_windows(&mut self) {
        self.windows = enum_switchable_windows(self.hwnd.0);
        if self.current.is_none() {
            self.current = foreground_app(self.hwnd.0).or_else(|| self.windows.first().cloned());
        }
    }
}

impl Drop for Apps {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Module for Apps {
    fn id(&self) -> ModuleId {
        ID
    }

    fn title(&self) -> &str {
        "Apps"
    }

    fn icon(&self) -> Icon {
        Icon::Mouse
    }

    fn start(&mut self, cx: &mut Cx) {
        self.stop();
        self.hwnd = cx.hwnd;
        SELF_HWND.store(cx.hwnd.0, Ordering::Release);
        self.stopped.store(false, Ordering::SeqCst);

        // Seed current external foreground window once so the card isn't blank on boot.
        self.current = foreground_app(cx.hwnd.0);

        let bus = cx.bus.clone();
        let tid_slot = Arc::clone(&self.thread_id);
        let stopped = Arc::clone(&self.stopped);
        let initial = self.current.clone();

        self.thread = std::thread::Builder::new()
            .name("apps-watch".into())
            .spawn(move || unsafe {
                // Force creation of the thread message queue before publishing thread_id.
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                let tid = GetCurrentThreadId();
                tid_slot.store(tid, Ordering::SeqCst);
                if stopped.load(Ordering::SeqCst) {
                    tid_slot.store(0, Ordering::SeqCst);
                    return;
                }

                let (last_hwnd, last_title) =
                    initial.as_ref().map(|a| (a.hwnd, a.title.clone())).unwrap_or((0, String::new()));

                HOOK_STATE.with(|cell| {
                    *cell.borrow_mut() = Some(HookState { bus, last_hwnd, last_title });
                });

                // A single range between these IDs also subscribes to thousands
                // of unrelated accessibility events across the whole desktop.
                let hooks = [EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_NAMECHANGE].map(|event| {
                    SetWinEventHook(
                        event,
                        event,
                        None,
                        Some(win_event_cb),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    )
                });

                if hooks.iter().any(|hook| !hook.is_invalid()) {
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    for hook in hooks.into_iter().filter(|h| !h.is_invalid()) {
                        let _ = UnhookWinEvent(hook);
                    }
                }

                HOOK_STATE.with(|cell| {
                    *cell.borrow_mut() = None;
                });
                tid_slot.store(0, Ordering::SeqCst);
            })
            .ok();
    }

    fn stop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        let tid = self.thread_id.swap(0, Ordering::SeqCst);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }

    fn on_message(&mut self, msg: Box<dyn Any + Send>, cx: &mut Cx) {
        let Ok(m) = msg.downcast::<AppsMsg>() else { return };
        match *m {
            AppsMsg::Foreground(info) => {
                let changed = self
                    .current
                    .as_ref()
                    .is_none_or(|c| c.hwnd != info.hwnd || c.title != info.title || c.kind != info.kind);
                if changed {
                    self.current = Some(info);
                    cx.fx.redraw = true;
                }
            }
        }
    }

    fn on_system(&mut self, ev: &SystemEvent, _cx: &mut Cx) {
        if let SystemEvent::Page(Some(ID)) = ev {
            self.refresh_windows();
        }
    }

    fn next_tick(&self) -> Option<Instant> {
        self.copied_at.map(|t| t + COPIED_BADGE_TTL)
    }
    fn on_tick(&mut self, cx: &mut Cx) {
        if self.next_tick().is_some_and(|t| t <= cx.now) {
            self.copied_at = None;
        }
    }

    fn activity(&self) -> Option<Activity> {
        let app = self.current.as_ref()?;
        if app.kind != AppKind::Meeting {
            return None;
        }
        let short_app = meeting_short_name(&app.exe, &app.name, &app.title);
        Some(Activity {
            priority: 15,
            left: Slot::Icon(Icon::Phone, palette::GREEN),
            right: Slot::Text(format!("Call · {short_app}"), palette::GREEN),
            wing: 1.4,
            page: Some(ID),
        })
    }

    fn card(&self) -> Option<CardSize> {
        self.current.as_ref().map(|_| CardSize::Small)
    }

    fn draw_card(&mut self, ui: &mut Ui, r: Rect) {
        if ui.card(r, true) {
            ui.fx.open_page = Some(ID);
        }
        let Some(app) = &self.current else { return };
        let inner = r.inset_xy(12.0, 0.0);
        let (icon, color) = kind_style(app.kind);
        ui.p.icon(icon, Rect::new(inner.x, r.cy() - 9.0, 18.0, 18.0), color);
        let label = if app.context.is_empty() {
            app.name.clone()
        } else {
            format!("{}: {}", app.name, truncate_chars(&app.context, 16))
        };
        ui.p.text(
            &label,
            Rect::new(inner.x + 26.0, r.y, (inner.w - 26.0).max(10.0), r.h),
            &TextStyle::new(12.5, palette::TEXT).medium(),
        );
    }

    fn has_page(&self) -> bool {
        true
    }

    fn page_height(&self, _w: f32) -> f32 {
        108.0 + 3.0 * (ROW_H + 4.0) - 4.0
    }

    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {
        let (banner, rest) = r.split_top(78.0, 6.0);
        ui.p.fill_rounded(banner, 14.0, palette::CARD);

        let copied_active = self.copied_at.is_some_and(|t| t.elapsed() < COPIED_BADGE_TTL);

        if let Some(app) = self.current.clone() {
            let (icon, accent) = kind_style(app.kind);
            ui.p.stroke_rounded(banner.inset(0.5), 14.0, 1.0, accent.with_a(0.32));

            let inner = banner.inset_xy(10.0, 8.0);
            let badge_r = Rect::new(inner.x, inner.y, 32.0, 32.0);
            ui.p.fill_rounded(badge_r, 9.0, accent.with_a(0.18));
            ui.p.icon(icon, badge_r.center_square(18.0), accent);

            let kind_tag_w = 68.0;
            let tag_r = Rect::new(inner.right() - kind_tag_w, inner.y + 2.0, kind_tag_w, 18.0);
            ui.p.fill_rounded(tag_r, 9.0, accent.with_a(0.18));
            ui.p.text(kind_label(app.kind), tag_r, &TextStyle::new(10.5, accent).semibold().center());

            let tx = inner.x + 40.0;
            let name_w = (tag_r.x - tx - 6.0).max(20.0);
            ui.p.text(&app.name, Rect::new(tx, inner.y, name_w, 18.0), &TextStyle::new(13.0, palette::TEXT).semibold());

            let ctx_src = if app.context.is_empty() { &app.title } else { &app.context };
            let ctx_text = truncate_chars(&one_line(ctx_src), 56);
            ui.p.text(
                &ctx_text,
                Rect::new(tx, inner.y + 18.0, (inner.right() - tx).max(20.0), 16.0),
                &TextStyle::new(11.5, palette::TEXT_DIM),
            );

            // Quick Action pills
            let pill_y = banner.y + 46.0;
            let pill_h = 24.0;
            let ctx_pill = contextual_action(app.kind);
            let pill_count = if ctx_pill.is_some() { 3.0 } else { 2.0 };
            let gap = 6.0;
            let pw = ((inner.w - (pill_count - 1.0) * gap) / pill_count).max(70.0);

            let r_copy = Rect::new(inner.x, pill_y, pw, pill_h);
            let r_focus = Rect::new(r_copy.right() + gap, pill_y, pw, pill_h);

            let (cp_lbl, cp_ic, cp_style) = if copied_active {
                ("Copied", Icon::Check, ButtonStyle::filled(palette::GREEN.with_a(0.22)).fg(palette::GREEN))
            } else {
                ("Copy Title", Icon::Copy, ButtonStyle::filled(Color::white(0.09)).fg(palette::TEXT))
            };
            if ui.pill_button(r_copy, cp_lbl, Some(cp_ic), cp_style) && clip::set_text(self.hwnd.hwnd(), &app.title) {
                self.copied_at = Some(Instant::now());
            }

            if ui.pill_button(
                r_focus,
                "Focus App",
                Some(Icon::Link),
                ButtonStyle::filled(accent.with_a(0.18)).fg(accent),
            ) {
                focus_window(app.hwnd);
                ui.fx.collapse = true;
            }

            if let Some((lbl, ic, col)) = ctx_pill {
                let r_ctx = Rect::new(r_focus.right() + gap, pill_y, pw, pill_h);
                if ui.pill_button(r_ctx, lbl, Some(ic), ButtonStyle::filled(col.with_a(0.20)).fg(col)) {
                    match app.kind {
                        AppKind::Ide | AppKind::Terminal => {
                            ui.fx.commands.push(("ask".into(), vec!["explain".into()]));
                        }
                        AppKind::Browser => {
                            ui.fx.commands.push(("ask".into(), vec!["summarize".into()]));
                        }
                        AppKind::Meeting => {
                            ui.fx.commands.push(("controls".into(), vec!["mic".into(), "toggle".into()]));
                        }
                        AppKind::Media => {
                            ui.fx.open_page = Some("media");
                        }
                        _ => {}
                    }
                }
            }
        } else {
            ui.p.icon(Icon::Mouse, Rect::new(banner.x + 14.0, banner.cy() - 10.0, 20.0, 20.0), palette::TEXT_FAINT);
            ui.p.text(
                "Switch to any app to see live context & quick actions",
                Rect::new(banner.x + 42.0, banner.y, (banner.w - 54.0).max(20.0), banner.h),
                &TextStyle::new(12.0, palette::TEXT_DIM),
            );
        }

        // Running Apps Switcher List
        let (head, list_r) = rest.split_top(20.0, 4.0);
        let hdr = if self.windows.is_empty() {
            "OPEN WINDOWS".to_string()
        } else {
            format!("OPEN WINDOWS  ·  {}", self.windows.len())
        };
        ui.caption(&hdr, Rect::new(head.x, head.y + 2.0, (head.w - 28.0).max(40.0), head.h));
        let ref_r = Rect::new(head.right() - 22.0, head.y - 1.0, 22.0, 22.0);
        if ui.icon_button(ref_r, Icon::Refresh, ButtonStyle::default().scale(0.58).fg(palette::TEXT_DIM)) {
            self.refresh_windows();
        }

        if self.windows.is_empty() {
            ui.empty_state(list_r, Icon::Mouse, "No switchable windows found");
            return;
        }

        let step = ROW_H + 4.0;
        let max_scroll = (self.windows.len() as f32 * step - 4.0 - list_r.h).max(0.0);
        let wheel = ui.wheel(list_r);
        if wheel != 0.0 {
            self.scroll = (self.scroll - wheel * step).clamp(0.0, max_scroll);
        } else {
            self.scroll = self.scroll.clamp(0.0, max_scroll);
        }

        let mut activate_hwnd: Option<isize> = None;
        ui.p.push_clip(list_r);
        for (i, win) in self.windows.iter().enumerate() {
            let ry = list_r.y + i as f32 * step - self.scroll;
            if ry + ROW_H < list_r.y || ry > list_r.bottom() {
                continue;
            }
            let row = Rect::new(list_r.x, ry, list_r.w, ROW_H);
            let vis_top = row.y.max(list_r.y);
            let vis_bot = row.bottom().min(list_r.bottom());
            let row_hit = Rect::new(row.x, vis_top, row.w, (vis_bot - vis_top).max(0.0));

            let is_cur = self.current.as_ref().is_some_and(|c| c.hwnd == win.hwnd);
            let hovered = ui.hovered(row_hit);
            if hovered {
                ui.hot = true;
            }
            let (w_icon, w_accent) = kind_style(win.kind);
            let bg = if is_cur {
                w_accent.with_a(if hovered { 0.22 } else { 0.14 })
            } else if hovered {
                palette::CARD_HOVER
            } else {
                palette::CARD
            };
            ui.p.fill_rounded(row, 10.0, bg);
            ui.p.icon(w_icon, Rect::new(row.x + 10.0, row.cy() - 8.0, 16.0, 16.0), w_accent);

            let sw_r = Rect::new(row.right() - 62.0, row.cy() - 11.0, 54.0, 22.0);
            let tx = row.x + 34.0;
            let tw = (sw_r.x - tx - 8.0).max(20.0);
            ui.p.text(&win.name, Rect::new(tx, row.y + 3.0, tw, 15.0), &TextStyle::new(12.0, palette::TEXT).semibold());
            let title_line = truncate_chars(&one_line(&win.title), 54);
            ui.p.text(&title_line, Rect::new(tx, row.y + 17.0, tw, 14.0), &TextStyle::new(11.0, palette::TEXT_DIM));

            let sw_style = ButtonStyle::filled(if is_cur { w_accent.with_a(0.22) } else { Color::white(0.09) })
                .fg(if is_cur { w_accent } else { palette::TEXT });
            let sw_clicked = ui.pill_button(sw_r, "Switch", None, sw_style);
            if sw_clicked || ui.clicked(row_hit) {
                activate_hwnd = Some(win.hwnd);
            }
        }
        ui.p.pop_clip();

        if let Some(target) = activate_hwnd {
            focus_window(target);
            ui.fx.collapse = true;
        }
    }
}

// ---------------------------------------------------------------------------
// Classification & context extraction (pure logic)
// ---------------------------------------------------------------------------

pub fn classify_app(exe_name: &str, title: &str) -> (AppKind, String) {
    let exe = normalize_exe(exe_name);
    let title = title.trim();

    if is_browser_exe(&exe) {
        let tab = strip_browser_suffix(title);
        if is_meeting_title(tab) {
            return (AppKind::Meeting, non_empty_or(tab, title));
        }
        return (AppKind::Browser, non_empty_or(tab, &pretty_app_name(&exe, title)));
    }

    if is_meeting_exe(&exe) {
        let ctx = strip_any_suffix(title, &[" | Microsoft Teams", " - Microsoft Teams", " - Zoom", " - Discord"]);
        return (AppKind::Meeting, non_empty_or(ctx, &pretty_app_name(&exe, title)));
    }

    if exe == "slack.exe" && is_meeting_title(title) {
        let ctx = strip_any_suffix(title, &[" - Slack", " | Slack"]);
        return (AppKind::Meeting, non_empty_or(ctx, "Slack"));
    }

    if is_ide_exe(&exe) {
        return (AppKind::Ide, extract_ide_context(&exe, title));
    }

    if is_terminal_exe(&exe) {
        let ctx = title.strip_prefix("Administrator: ").unwrap_or(title).trim();
        return (AppKind::Terminal, non_empty_or(ctx, &pretty_app_name(&exe, title)));
    }

    if is_media_exe(&exe) {
        let ctx = match title {
            "" | "Spotify" | "Spotify Free" | "Spotify Premium" => "",
            _ => title,
        };
        return (AppKind::Media, ctx.to_string());
    }

    if is_design_exe(&exe) {
        let ctx = strip_any_suffix(
            title,
            &[" – Figma", " - Figma", " - Adobe Photoshop", " - Blender", " - Inkscape", " - GIMP", " - Paint"],
        );
        return (AppKind::Design, non_empty_or(ctx, &pretty_app_name(&exe, title)));
    }

    if exe == "explorer.exe" {
        let ctx = strip_any_suffix(title, &[" - File Explorer", " - Windows Explorer"]);
        return (AppKind::Explorer, non_empty_or(ctx, "File Explorer"));
    }

    (AppKind::Other, title.to_string())
}

fn normalize_exe(exe_name: &str) -> String {
    let base = exe_name.rsplit(['\\', '/']).next().unwrap_or(exe_name).trim();
    base.to_ascii_lowercase()
}

fn is_browser_exe(exe: &str) -> bool {
    matches!(
        exe,
        "msedge.exe"
            | "chrome.exe"
            | "brave.exe"
            | "firefox.exe"
            | "arc.exe"
            | "opera.exe"
            | "vivaldi.exe"
            | "zen.exe"
            | "waterfox.exe"
            | "iexplore.exe"
    )
}

fn is_meeting_exe(exe: &str) -> bool {
    matches!(
        exe,
        "teams.exe"
            | "ms-teams.exe"
            | "msteams.exe"
            | "zoom.exe"
            | "cpthost.exe"
            | "discord.exe"
            | "discordptb.exe"
            | "discordcanary.exe"
            | "webex.exe"
            | "ciscocollabhost.exe"
            | "skype.exe"
    )
}

fn is_ide_exe(exe: &str) -> bool {
    matches!(
        exe,
        "code.exe"
            | "code - insiders.exe"
            | "cursor.exe"
            | "windsurf.exe"
            | "zed.exe"
            | "devenv.exe"
            | "idea64.exe"
            | "clion64.exe"
            | "rustrover64.exe"
            | "pycharm64.exe"
            | "webstorm64.exe"
            | "goland64.exe"
            | "rider64.exe"
            | "sublime_text.exe"
            | "notepad++.exe"
            | "antigravity.exe"
    )
}

fn is_terminal_exe(exe: &str) -> bool {
    matches!(
        exe,
        "windowsterminal.exe"
            | "wt.exe"
            | "powershell.exe"
            | "pwsh.exe"
            | "cmd.exe"
            | "wezterm-gui.exe"
            | "alacritty.exe"
            | "kitty.exe"
            | "mintty.exe"
            | "conhost.exe"
            | "hyper.exe"
            | "tabby.exe"
    )
}

fn is_media_exe(exe: &str) -> bool {
    matches!(
        exe,
        "spotify.exe"
            | "vlc.exe"
            | "foobar2000.exe"
            | "musicbee.exe"
            | "itunes.exe"
            | "applemusic.exe"
            | "wmplayer.exe"
            | "mpc-hc64.exe"
            | "mpv.exe"
            | "potplayermini64.exe"
            | "audacity.exe"
            | "tidal.exe"
    )
}

fn is_design_exe(exe: &str) -> bool {
    matches!(
        exe,
        "figma.exe"
            | "photoshop.exe"
            | "illustrator.exe"
            | "xd.exe"
            | "blender.exe"
            | "gimp.exe"
            | "gimp-2.10.exe"
            | "krita.exe"
            | "inkscape.exe"
            | "affinity.exe"
            | "canva.exe"
            | "paintdotnet.exe"
            | "mspaint.exe"
    )
}

fn is_meeting_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    if lower.contains("google meet") || lower.contains("zoom meeting") || lower.contains("microsoft teams") {
        return true;
    }
    lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|tok| matches!(tok, "meet" | "zoom" | "huddle"))
}

fn strip_any_suffix<'a>(title: &'a str, suffixes: &[&str]) -> &'a str {
    for s in suffixes {
        if let Some(stripped) = title.strip_suffix(s) {
            return stripped.trim();
        }
    }
    title.trim()
}

fn strip_browser_suffix(title: &str) -> &str {
    let mut t = strip_any_suffix(
        title,
        &[
            " - Microsoft Edge",
            " - Google Chrome",
            " - Brave",
            " — Mozilla Firefox",
            " - Mozilla Firefox",
            " - Arc",
            " - Opera",
            " - Vivaldi",
            " - Zen Browser",
        ],
    );
    // Strip common Edge/Chrome profile tags such as " - Work" or " - Personal".
    for profile in [" - Work", " - Personal", " - Guest"] {
        if let Some(stripped) = t.strip_suffix(profile) {
            t = stripped.trim();
            break;
        }
    }
    t
}

fn extract_ide_context(exe: &str, title: &str) -> String {
    let stripped = strip_any_suffix(
        title,
        &[
            " - Visual Studio Code - Insiders",
            " - Visual Studio Code",
            " - Cursor",
            " - Windsurf",
            " - Antigravity",
            " - Microsoft Visual Studio",
            " - Sublime Text",
            " - Notepad++",
        ],
    );

    if matches!(
        exe,
        "idea64.exe"
            | "clion64.exe"
            | "rustrover64.exe"
            | "pycharm64.exe"
            | "webstorm64.exe"
            | "goland64.exe"
            | "rider64.exe"
    ) {
        if let Some((proj, _)) = stripped.split_once(" – ") {
            return proj.trim().to_string();
        }
    }

    if let Some((_, workspace)) = stripped.rsplit_once(" - ") {
        let ws = workspace.trim();
        if !ws.is_empty() {
            return ws.to_string();
        }
    }

    stripped.to_string()
}

fn non_empty_or(primary: &str, fallback: &str) -> String {
    let p = primary.trim();
    if p.is_empty() {
        fallback.trim().to_string()
    } else {
        p.to_string()
    }
}

fn pretty_app_name(exe: &str, title: &str) -> String {
    match exe {
        "code.exe" | "code - insiders.exe" => "VS Code".into(),
        "cursor.exe" => "Cursor".into(),
        "windsurf.exe" => "Windsurf".into(),
        "zed.exe" => "Zed".into(),
        "devenv.exe" => "Visual Studio".into(),
        "msedge.exe" => "Edge".into(),
        "chrome.exe" => "Chrome".into(),
        "brave.exe" => "Brave".into(),
        "firefox.exe" => "Firefox".into(),
        "arc.exe" => "Arc".into(),
        "teams.exe" | "ms-teams.exe" | "msteams.exe" => "Teams".into(),
        "zoom.exe" => "Zoom".into(),
        "discord.exe" | "discordptb.exe" | "discordcanary.exe" => "Discord".into(),
        "slack.exe" => "Slack".into(),
        "spotify.exe" => "Spotify".into(),
        "windowsterminal.exe" | "wt.exe" => "Terminal".into(),
        "powershell.exe" | "pwsh.exe" => "PowerShell".into(),
        "cmd.exe" => "Command Prompt".into(),
        "explorer.exe" => "Explorer".into(),
        "figma.exe" => "Figma".into(),
        "applicationframehost.exe" => {
            let short = title.split(" - ").last().unwrap_or("Windows App").trim();
            if short.is_empty() {
                "Windows App".into()
            } else {
                truncate_chars(short, 18)
            }
        }
        _ => {
            let stem = exe.strip_suffix(".exe").unwrap_or(exe);
            let mut chars = stem.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => "App".into(),
            }
        }
    }
}

fn meeting_short_name(exe: &str, name: &str, title: &str) -> String {
    let exe_l = normalize_exe(exe);
    if matches!(exe_l.as_str(), "teams.exe" | "ms-teams.exe" | "msteams.exe") {
        return "Teams".into();
    }
    if exe_l == "zoom.exe" {
        return "Zoom".into();
    }
    if exe_l.starts_with("discord") {
        return "Discord".into();
    }
    let tl = title.to_ascii_lowercase();
    if tl.contains("microsoft teams") {
        return "Teams".into();
    }
    if tl.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t == "zoom") {
        return "Zoom".into();
    }
    if tl.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t == "huddle") {
        return "Huddle".into();
    }
    if tl.split(|c: char| !c.is_ascii_alphanumeric()).any(|t| t == "meet") {
        return "Meet".into();
    }
    name.to_string()
}

fn kind_style(kind: AppKind) -> (Icon, Color) {
    match kind {
        AppKind::Ide => (Icon::Keyboard, palette::PURPLE),
        AppKind::Browser => (Icon::Globe, palette::BLUE),
        AppKind::Meeting => (Icon::Phone, palette::GREEN),
        AppKind::Media => (Icon::Music, palette::PINK),
        AppKind::Terminal => (Icon::Bolt, palette::TEAL),
        AppKind::Design => (Icon::Image, palette::ORANGE),
        AppKind::Explorer => (Icon::Folder, palette::YELLOW),
        AppKind::Other => (Icon::Mouse, palette::TEXT_DIM),
    }
}

fn kind_label(kind: AppKind) -> &'static str {
    match kind {
        AppKind::Ide => "IDE",
        AppKind::Browser => "Browser",
        AppKind::Meeting => "Meeting",
        AppKind::Media => "Media",
        AppKind::Terminal => "Terminal",
        AppKind::Design => "Design",
        AppKind::Explorer => "Explorer",
        AppKind::Other => "App",
    }
}

fn contextual_action(kind: AppKind) -> Option<(&'static str, Icon, Color)> {
    match kind {
        AppKind::Ide | AppKind::Terminal => Some(("Ask AI", Icon::Sparkle, palette::PURPLE)),
        AppKind::Browser => Some(("Summarize", Icon::Sparkle, palette::BLUE)),
        AppKind::Meeting => Some(("Mic Mute", Icon::Mic, palette::RED)),
        AppKind::Media => Some(("Media", Icon::Music, palette::GREEN)),
        AppKind::Design | AppKind::Explorer | AppKind::Other => None,
    }
}

// ---------------------------------------------------------------------------
// Win32 inspection, hook callback, and window activation
// ---------------------------------------------------------------------------

unsafe extern "system" fn win_event_cb(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if event != EVENT_SYSTEM_FOREGROUND && event != EVENT_OBJECT_NAMECHANGE {
        return;
    }
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 {
        return;
    }
    if hwnd.is_invalid() {
        return;
    }
    let self_hwnd = SELF_HWND.load(Ordering::Acquire);
    if self_hwnd != 0 && hwnd.0 as isize == self_hwnd {
        return;
    }
    if hwnd != GetForegroundWindow() {
        return;
    }
    if is_ignored_shell_window(hwnd) {
        return;
    }
    let Some(info) = inspect_window(hwnd) else {
        return;
    };
    HOOK_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(state) = borrow.as_mut() else { return };
        if state.last_hwnd == info.hwnd && state.last_title == info.title {
            return;
        }
        state.last_hwnd = info.hwnd;
        state.last_title = info.title.clone();
        state.bus.to_module(ID, AppsMsg::Foreground(info));
    });
}

unsafe fn is_ignored_shell_window(hwnd: HWND) -> bool {
    let mut cls = [0u16; 64];
    let n = GetClassNameW(hwnd, &mut cls);
    if n <= 0 {
        return false;
    }
    let class = String::from_utf16_lossy(&cls[..n as usize]);
    matches!(
        class.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "XamlExplorerHostIslandWindow"
            | "Windows.UI.Core.CoreWindow"
            | "MultitaskingViewFrame"
            | "TaskSwitcherWnd"
            | "ForegroundStaging"
            | "TopLevelWindowForOverflowXamlIsland"
    )
}

fn foreground_app(self_hwnd: isize) -> Option<AppInfo> {
    let fg = unsafe { GetForegroundWindow() };
    if fg.is_invalid() || (self_hwnd != 0 && fg.0 as isize == self_hwnd) || unsafe { is_ignored_shell_window(fg) } {
        return None;
    }
    inspect_window(fg)
}

fn inspect_window(hwnd: HWND) -> Option<AppInfo> {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize + 1];
        let read = GetWindowTextW(hwnd, &mut buf);
        if read <= 0 {
            return None;
        }
        let title = String::from_utf16_lossy(&buf[..(read as usize).min(buf.len())]).trim().to_string();
        if title.is_empty() {
            return None;
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let exe = process_exe_name(pid).unwrap_or_default();
        let exe_norm = normalize_exe(&exe);
        let (kind, context) = classify_app(&exe_norm, &title);
        let name = pretty_app_name(&exe_norm, &title);

        Some(AppInfo { hwnd: hwnd.0 as isize, exe: exe_norm, name, title, kind, context })
    }
}

fn process_exe_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 520];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if !ok || len == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/']).next().map(str::to_string)
    }
}

fn enum_switchable_windows(self_hwnd: isize) -> Vec<AppInfo> {
    struct EnumCtx {
        self_hwnd: isize,
        out: Vec<AppInfo>,
    }

    unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut EnumCtx);
        if ctx.out.len() >= MAX_WINDOWS {
            return BOOL(0);
        }
        if hwnd.is_invalid() || (ctx.self_hwnd != 0 && hwnd.0 as isize == ctx.self_hwnd) {
            return BOOL(1);
        }
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }
        let is_app_window = (ex & WS_EX_APPWINDOW.0) != 0;
        let has_owner = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if has_owner && !is_app_window {
            return BOOL(1);
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }
        if is_ignored_shell_window(hwnd) {
            return BOOL(1);
        }
        if let Some(info) = inspect_window(hwnd) {
            ctx.out.push(info);
        }
        BOOL(1)
    }

    let mut ctx = EnumCtx { self_hwnd, out: Vec::with_capacity(MAX_WINDOWS) };
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut EnumCtx as isize));
    }
    ctx.out
}

fn focus_window(hwnd: isize) {
    let h = HWND(hwnd as *mut _);
    unsafe {
        if !IsWindow(Some(h)).as_bool() {
            return;
        }
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        let _ = SetForegroundWindow(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_vscode_workspace() {
        let (kind, ctx) = classify_app("Code.exe", "main.rs - DynamicNotch - Visual Studio Code");
        assert_eq!(kind, AppKind::Ide);
        assert_eq!(ctx, "DynamicNotch");
    }

    #[test]
    fn classify_edge_meeting_tab() {
        let (kind, ctx) = classify_app("msedge.exe", "Meet - abc-defg-hij - Work - Microsoft Edge");
        assert_eq!(kind, AppKind::Meeting);
        assert_eq!(ctx, "Meet - abc-defg-hij");
    }

    #[test]
    fn classify_spotify_track() {
        let (kind, ctx) = classify_app("Spotify.exe", "Bohemian Rhapsody - Queen");
        assert_eq!(kind, AppKind::Media);
        assert_eq!(ctx, "Bohemian Rhapsody - Queen");
    }

    #[test]
    fn classify_regular_browser_and_explorer() {
        let (b_kind, b_ctx) = classify_app("chrome.exe", "Rust Documentation - Google Chrome");
        assert_eq!(b_kind, AppKind::Browser);
        assert_eq!(b_ctx, "Rust Documentation");

        let (e_kind, e_ctx) = classify_app("explorer.exe", "Downloads - File Explorer");
        assert_eq!(e_kind, AppKind::Explorer);
        assert_eq!(e_ctx, "Downloads");
    }

    #[test]
    fn meeting_short_name_detection() {
        assert_eq!(meeting_short_name("msedge.exe", "Edge", "Meet - abc-defg-hij - Work - Microsoft Edge"), "Meet");
        assert_eq!(meeting_short_name("Discord.exe", "Discord", "#general - Discord"), "Discord");
        assert_eq!(meeting_short_name("ms-teams.exe", "Teams", "Daily Standup | Microsoft Teams"), "Teams");
    }
}
