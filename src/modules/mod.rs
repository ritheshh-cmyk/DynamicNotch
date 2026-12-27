//! Module system.
//!
//! A module is a self-contained feature (media, timer, battery, ...).  It
//! lives on the UI thread, receives messages from its own worker threads via
//! the `Bus`, and contributes UI in up to four places:
//!
//! * `activity()`    – a compact "live activity" shown inside the collapsed notch
//! * `indicators()`  – tiny status dots/icons (mic, camera, battery...)
//! * home card       – a tile on the expanded home page
//! * page            – a full tab inside the expanded notch
//!
//! Adding a module = implement `Module`, add it to `all()` below.

pub mod agents;
pub mod ai;
pub mod apps;
pub mod battery;
pub mod bluetooth;
pub mod clipboard;
pub mod controls;
pub mod downloads;
pub mod locks;
pub mod media;
pub mod network;
pub mod notes;
pub mod notifications;
pub mod osd;
pub mod ports;
pub mod privacy;
pub mod settings;
pub mod shelf;
pub mod stats;
pub mod timer;
pub mod tools;
pub mod voice;
pub mod weather;

use std::any::Any;
use std::time::{Duration, Instant};

use crate::bus::Bus;
use crate::config::Config;
use crate::gfx::{Icon, ImageData};
use crate::ui::Ui;
use crate::util::{Color, Rect, SendHwnd};

pub type ModuleId = &'static str;

/// Content for one side of the compact live activity.
#[allow(dead_code)] // part of the module API, not every variant is used yet
#[derive(Clone, Debug)]
pub enum Slot {
    Empty,
    Image {
        current: ImageData,
        outgoing: Option<ImageData>,
        blend: f32,
    },
    Icon(Icon, Color),
    Text(String, Color),
    /// Audio visualizer (animated by the compositor).
    Bars {
        title: String,
        playing: bool,
        progress: Option<f32>,
    },
    /// Circular progress 0..1 (None = indeterminate spinner).
    Ring(Option<f32>, Color),
    Battery {
        level: f32,
        charging: bool,
    },
    /// Live level meter (recent 0..1 levels, newest last), drawn across the wing.
    Wave {
        levels: Vec<f32>,
        color: Color,
    },
}

#[derive(Clone, Debug)]
pub struct Activity {
    pub priority: i32,
    pub left: Slot,
    pub right: Slot,
    /// Extra width of each side "wing" in units of notch height (1.0 = square).
    pub wing: f32,
    /// Page to open when the activity is clicked.
    pub page: Option<ModuleId>,
}

/// Small status item: shown as a colored dot inside the collapsed notch
/// (when `dot`) and as icon/label in the expanded header.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct Indicator {
    pub color: Color,
    pub icon: Option<Icon>,
    pub label: Option<String>,
    pub battery: Option<(f32, bool)>,
    pub dot: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum Trailing {
    None,
    Text(String, Color),
    Ring(f32, Color),
    Battery {
        level: f32,
        charging: bool,
    },
    /// Slider-style level bar under the title with the percentage on the
    /// right (volume / brightness). `None` text shows the percentage.
    Level {
        frac: f32,
        color: Color,
        text: Option<String>,
    },
}

/// A transient banner ("peek") the notch expands into for a few seconds.
#[derive(Clone, Debug)]
pub struct Peek {
    pub icon: Icon,
    pub accent: Color,
    pub image: Option<ImageData>,
    pub title: String,
    pub subtitle: String,
    pub trailing: Trailing,
    pub duration: Duration,
    /// Page opened when the peek is clicked.
    pub page: Option<ModuleId>,
    /// Replace any queued/visible peek with the same key instead of stacking.
    pub key: Option<&'static str>,
    /// Window brought to the front when the peek is clicked (instead of `page`).
    pub focus: Option<isize>,
    /// Show right away, pushing a visible peek back into the queue
    /// (feedback for a key press is useless when it arrives late).
    pub instant: bool,
    /// Urgent peeks (timers, alarms, critical warnings) bypass Focus Mode suppression.
    pub urgent: bool,
}

impl Peek {
    pub fn new(icon: Icon, accent: Color, title: impl Into<String>, subtitle: impl Into<String>) -> Self {
        Self {
            icon,
            accent,
            image: None,
            title: title.into(),
            subtitle: subtitle.into(),
            trailing: Trailing::None,
            duration: Duration::from_millis(3200),
            page: None,
            key: None,
            focus: None,
            instant: false,
            urgent: false,
        }
    }
    pub fn instant(mut self) -> Self {
        self.instant = true;
        self
    }
    pub fn urgent(mut self) -> Self {
        self.urgent = true;
        self
    }
    pub fn focus(mut self, hwnd: isize) -> Self {
        self.focus = (hwnd != 0).then_some(hwnd);
        self
    }
    pub fn trailing(mut self, t: Trailing) -> Self {
        self.trailing = t;
        self
    }
    pub fn duration_ms(mut self, ms: u64) -> Self {
        self.duration = Duration::from_millis(ms);
        self
    }
    pub fn page(mut self, p: ModuleId) -> Self {
        self.page = Some(p);
        self
    }
    pub fn key(mut self, k: &'static str) -> Self {
        self.key = Some(k);
        self
    }
    pub fn image(mut self, img: Option<ImageData>) -> Self {
        self.image = img;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardSize {
    /// Big tile on the left of the home page (media player).
    Large,
    /// One row in the right-hand column.
    Small,
}

/// In-memory slider values. Persist only on pointer release.
#[derive(Clone, Copy, PartialEq)]
pub struct GlassPreview {
    pub blur: f32,
    pub opacity: f32,
    pub reflections: f32,
}

/// Requests a module (or the UI) makes to the app shell.
#[derive(Default)]
pub struct Effects {
    pub stats_visible: bool,
    pub glass_preview: Option<GlassPreview>,
    pub reload: bool,
    pub peeks: Vec<Peek>,
    pub open_page: Option<ModuleId>,
    pub expand: bool,
    pub collapse: bool,
    pub toggle_pin: bool,
    pub redraw: bool,
    /// Need another frame right away (caret blink, spinners...).
    pub animate: bool,
    pub keyboard_focus: Option<bool>,
    pub layout_changed: bool,
    pub save_config: Vec<(String, String, String)>,
    /// Start an OLE drag of these files out of the notch.
    pub drag_files: Option<Vec<String>>,
    /// Update Focus Mode peek-suppression state.
    pub focus_mode: Option<bool>,
    pub snooze_minutes: Option<u16>,
    pub capture_active: Option<bool>,
    /// Cross-module commands queued for the shell to dispatch (`(verb, args)`).
    pub commands: Vec<(String, Vec<String>)>,
}

impl Effects {
    pub fn peek(&mut self, p: Peek) {
        self.peeks.push(p);
    }
}

/// Context passed to non-drawing callbacks.
pub struct Cx<'a> {
    pub bus: &'a Bus,
    pub cfg: &'a Config,
    pub fx: &'a mut Effects,
    pub hwnd: SendHwnd,
    pub now: Instant,
}

/// Events the shell forwards to every module.
#[derive(Clone, Debug)]
pub enum SystemEvent {
    Exiting,
    ClipboardChanged,
    PowerChanged,
    DrivesChanged,
    ConfigReloaded,
    /// The expanded notch opened/closed.
    Expanded(bool),
    /// Visible page changed, or the panel closed.
    Page(Option<ModuleId>),
    /// A watched key went down/up anywhere in the system (raw input). Only
    /// lock keys and the dictation hotkey's key are forwarded; repeats are dropped.
    RawKey {
        vk: u16,
        down: bool,
    },
    /// Files are being dragged over the notch (true) or left it (false).
    DragHover(bool),
    /// Files were dropped onto the notch.
    Dropped(Vec<String>),
    /// A drag out of the notch ended (files may have moved).
    DragOutDone,
    /// A global hotkey a module registered on the notch window (`cx.hwnd`)
    /// fired. Ids 0x4E00..0x4F00 belong to the shell's own hotkeys.
    Hotkey(i32),
    /// Whether a peek pushed now would be seen changed (notch hidden,
    /// fullscreen app, or the notch is open). See `app::peeks_shown`.
    PeeksShown(bool),
    /// Text from the command line / IPC addressed to a module.
    Command {
        verb: String,
        args: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter { shift: bool },
    Backspace,
    Delete,
    Left,
    Right,
    Home,
    End,
    Up,
    Down,
    Escape,
    Tab,
    SelectAll,
    Copy,
    Paste,
    Cut,
}

#[allow(unused_variables)]
pub trait Module {
    fn player_skin(&self, now: Instant, reduced: bool) -> Option<media::Skin> {
        None
    }
    fn music_window(&mut self, visible: bool, low: bool, compact: bool) {}
    fn draw_widget(&mut self, ui: &mut Ui, r: Rect) {}
    fn widget_text(&self) -> String {
        String::new()
    }
    fn id(&self) -> ModuleId;
    fn title(&self) -> &str;
    fn icon(&self) -> Icon;

    /// Called once after creation (spawn workers here).
    fn start(&mut self, cx: &mut Cx) {}
    /// Called on shutdown or when the module gets disabled.
    fn stop(&mut self) {}

    /// Message from this module's own worker threads.
    fn on_message(&mut self, msg: Box<dyn Any + Send>, cx: &mut Cx) {}
    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {}

    /// Next instant this module wants `on_tick` (timers, countdowns...).
    fn next_tick(&self) -> Option<Instant> {
        None
    }
    fn on_tick(&mut self, cx: &mut Cx) {}

    fn activity(&self) -> Option<Activity> {
        None
    }
    fn indicators(&self, out: &mut Vec<Indicator>) {}

    fn set_card_visible(&mut self, _visible: bool, _bus: &Bus, _lightweight: bool) {}

    fn card(&self) -> Option<CardSize> {
        None
    }
    fn draw_card(&mut self, ui: &mut Ui, r: Rect) {}

    fn has_page(&self) -> bool {
        false
    }
    /// Preferred page content height for the given width.
    fn page_height(&self, width: f32) -> f32 {
        150.0
    }
    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {}

    /// Keyboard input while this module's page has focus.
    fn wants_keyboard(&self) -> bool {
        false
    }
    fn on_key(&mut self, key: Key, cx: &mut Cx) {}
}

/// Factory for all built-in modules, in tab order.
pub fn all() -> Vec<Box<dyn Module>> {
    vec![
        Box::new(media::Media::new()),
        Box::new(timer::Timer::new()),
        // right after the timer so its home tile isn't crowded out
        Box::new(stats::Stats::new()),
        Box::new(controls::Controls::new()),
        Box::new(notes::Notes::new()),
        Box::new(voice::Voice::new()),
        Box::new(clipboard::Clipboard::new()),
        Box::new(downloads::Downloads::new()),
        Box::new(shelf::Shelf::new()),
        Box::new(ports::Ports::new()),
        Box::new(ai::Ai::new()),
        Box::new(agents::Agents::new()),
        Box::new(notifications::Notifications::new()),
        Box::new(network::Network::new()),
        Box::new(weather::Weather::new()),
        Box::new(tools::Tools::new()),
        Box::new(apps::Apps::new()),
        Box::new(settings::Settings::new()),
        Box::new(privacy::Privacy::new()),
        Box::new(battery::Battery::new()),
        Box::new(locks::Locks::new()),
        Box::new(osd::Osd::new()),
        Box::new(bluetooth::Bluetooth::new()),
    ]
}

/// A manual-reset event shared by the UI and a blocking watcher. The event
/// outlives any pending wait, even if the module is immediately enabled again.
struct WatchStop(isize);

impl WatchStop {
    fn new() -> Option<std::sync::Arc<Self>> {
        let ev = unsafe { windows::Win32::System::Threading::CreateEventW(None, true, false, None).ok()? };
        Some(std::sync::Arc::new(Self(ev.0 as isize)))
    }

    fn handle(&self) -> windows::Win32::Foundation::HANDLE {
        windows::Win32::Foundation::HANDLE(self.0 as _)
    }

    fn signal(&self) {
        unsafe {
            let _ = windows::Win32::System::Threading::SetEvent(self.handle());
        }
    }
}

impl Drop for WatchStop {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.handle());
        }
    }
}

/// Serialize thumbnail decoding on one short-lived COM apartment. The last
/// job retires the worker under the queue lock, so a new job cannot be lost.
fn thumbnail_job(job: impl FnOnce() + Send + 'static) {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    type Job = Box<dyn FnOnce() + Send>;
    static QUEUE: Mutex<Option<VecDeque<Job>>> = Mutex::new(None);
    let Ok(mut slot) = QUEUE.lock() else { return };
    if let Some(queue) = slot.as_mut() {
        if queue.len() >= 4 {
            queue.pop_front();
        }
        queue.push_back(Box::new(job));
        return;
    }
    *slot = Some(VecDeque::new());
    let result = std::thread::Builder::new().name("thumbnails".into()).spawn(move || {
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let mut current: Job = Box::new(job);
        loop {
            current();
            let Ok(mut slot) = QUEUE.lock() else { break };
            if let Some(next) = slot.as_mut().and_then(VecDeque::pop_front) {
                current = next;
            } else {
                *slot = None;
                break;
            }
        }
        if initialized {
            unsafe { CoUninitialize() };
        }
    });
    if result.is_err() {
        *slot = None;
    }
}

/// Serialize short, optional jobs and let the worker retire when idle.
pub fn background(job: impl FnOnce() + Send + 'static) -> bool {
    use std::sync::{
        mpsc::{sync_channel, SyncSender, TrySendError},
        Mutex,
    };
    type Work = Box<dyn FnOnce() + Send>;
    static POOL: Mutex<Option<SyncSender<Work>>> = Mutex::new(None);
    let Ok(mut pool) = POOL.lock() else { return false };
    let mut work: Work = Box::new(job);
    if let Some(tx) = pool.as_ref() {
        match tx.try_send(work) {
            Ok(()) => return true,
            Err(TrySendError::Full(_)) => return false,
            Err(TrySendError::Disconnected(w)) => work = w,
        }
    }
    let (tx, rx) = sync_channel::<Work>(6);
    let ok = std::thread::Builder::new()
        .name("on-demand".into())
        .spawn(move || {
            work();
            loop {
                if let Ok(next) = rx.recv_timeout(Duration::from_secs(2)) {
                    next();
                    continue;
                }
                // Serialize retirement with enqueue so no accepted job is stranded.
                let Ok(mut lock) = POOL.lock() else { break };
                if let Ok(next) = rx.try_recv() {
                    drop(lock);
                    next();
                } else {
                    *lock = None;
                    break;
                }
            }
        })
        .is_ok();
    *pool = ok.then_some(tx);
    ok
}
