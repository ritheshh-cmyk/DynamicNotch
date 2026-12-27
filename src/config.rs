//! User configuration: `%APPDATA%\DynamicNotch\config.toml`.
//!
//! Every field has a default, so partial files are fine.  The file is watched
//! and hot-reloaded on save.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::util::app_dir;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub appearance: Appearance,
    pub hotkeys: Hotkeys,
    pub modules: Modules,
    pub media: MediaCfg,
    pub timer: TimerCfg,
    pub clipboard: ClipboardCfg,
    pub downloads: DownloadsCfg,
    pub battery: BatteryCfg,
    pub ai: AiCfg,
    pub locks: LocksCfg,
    pub shelf: ShelfCfg,
    pub ports: PortsCfg,
    pub voice: VoiceCfg,
    pub osd: OsdCfg,
    pub bluetooth: BluetoothCfg,
    pub controls: ControlsCfg,
    pub notes: NotesCfg,
    pub weather: WeatherCfg,
    pub notifications: NotificationsCfg,
    pub network: NetworkCfg,
    pub settings: SettingsCfg,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    /// "primary", "active" (follows the focused window) or a 1-based monitor number.
    pub monitor: String,
    /// Horizontal offset in DIPs by one-based Windows monitor number.
    pub monitor_offsets: std::collections::BTreeMap<String, f32>,
    pub lightweight: bool,
    pub border: bool,
    pub shape: String,
    pub auto_theme: bool,
    pub wallpaper: bool,
    pub gradient: String,
    pub quiet_hours: bool,
    pub quiet_start: u16,
    pub quiet_end: u16,
    pub quiet_capture: bool,
    pub private_apps: Vec<String>,
    pub presentation: bool,
    pub layout: String,
    pub favorites: Vec<String>,
    pub gestures: bool,
    pub check_updates: bool,
    pub install_updates: bool,
    pub battery_saver: bool,
    pub ultra_light: bool,
    pub smart_expand: bool,
    pub home_order: Vec<String>,
    pub expand_on_hover: bool,
    pub hover_delay_ms: u32,
    pub collapse_delay_ms: u32,
    pub hide_in_fullscreen: bool,
    /// "notch" (always visible), "pill" (thin line when idle) or "hidden" (only on activity/hover).
    pub idle_style: String,
    pub start_with_windows: bool,
}

pub const HOME_WIDGETS: [(&str, &str); 10] = [
    ("timer", "Timer"),
    ("downloads", "Downloads"),
    ("notes", "Notes"),
    ("controls", "Controls"),
    ("stats", "System stats"),
    ("clipboard", "Clipboard"),
    ("shelf", "File shelf"),
    ("agents", "Agents"),
    ("apps", "Apps"),
    ("ports", "Dev servers"),
];

impl General {
    pub fn widget_order(&self) -> Vec<&'static str> {
        let mut ids: Vec<_> = HOME_WIDGETS.iter().map(|&(id, _)| id).collect();
        ids.sort_by_key(|id| self.home_order.iter().position(|key| key == id).unwrap_or(usize::MAX));
        ids
    }
}

pub fn essential(id: &str) -> bool {
    matches!(id, "media" | "timer" | "battery" | "notes" | "tools" | "settings")
}
impl Default for General {
    fn default() -> Self {
        Self {
            monitor: "primary".into(),
            monitor_offsets: Default::default(),
            lightweight: false,
            border: false,
            shape: "Notch".into(),
            auto_theme: false,
            wallpaper: false,
            gradient: String::new(),
            quiet_hours: false,
            quiet_start: 22,
            quiet_end: 7,
            quiet_capture: false,
            private_apps: Vec::new(),
            presentation: false,
            layout: "Default".into(),
            favorites: vec![],
            gestures: false,
            check_updates: false,
            install_updates: false,
            battery_saver: true,
            ultra_light: false,
            smart_expand: true,
            home_order: HOME_WIDGETS.iter().map(|&(id, _)| id.to_string()).collect(),
            expand_on_hover: true,
            hover_delay_ms: 140,
            collapse_delay_ms: 60,
            hide_in_fullscreen: true,
            idle_style: "notch".into(),
            start_with_windows: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub notch_width: f32,
    pub notch_height: f32,
    pub expanded_width: f32,
    /// Background opacity when collapsed (1.0 = solid black like a real notch).
    pub collapsed_opacity: f32,
    /// Background opacity when expanded (lower = more glass).
    pub expanded_opacity: f32,
    /// Blur what is behind the expanded notch.
    pub blur: bool,
    /// Select the liquid rim and clearer glass while blur is enabled.
    pub liquid_glass: bool,
    /// Older configurations inherit the renderer preference until a profile is chosen.
    pub glass_quality: Option<GlassQuality>,
    pub glass_blur: f32,
    pub reflections: f32,
    pub pointer_light: bool,
    pub auto_contrast: bool,
    pub lens: bool,
    pub magnetic_controls: bool,
    pub shadow: bool,
    /// 0 = no overshoot, 1 = very bouncy.
    pub bounce: f32,
    /// Animation speed multiplier (2.0 = twice as fast).
    pub animation_speed: f32,
    pub reduced_motion: bool,
    /// "auto" (from album art) or "#RRGGBB".
    pub accent: String,
    /// Extra UI scale on top of the monitor DPI.
    pub scale: f32,
    /// Detached floating "Dynamic Island" pill offset from the top bezel.
    #[serde(alias = "island")]
    pub floating: bool,
    /// Vertical offset in DIPs when `floating = true` (clamped 0..48).
    #[serde(alias = "offset_y", alias = "floating_offset")]
    pub top_offset: f32,
    /// Draw a subtle accent glow border around the notch/island.
    #[serde(alias = "accent_glow")]
    pub glow: bool,
    /// Opacity of the accent glow (0..1).
    pub glow_opacity: f32,
    /// Theme preset: "obsidian", "midnight", "frosted", "rose", "emerald".
    #[serde(alias = "preset")]
    pub theme: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Material {
    Solid,
    Frosted,
    Liquid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GlassQuality {
    Lite,
    Adaptive,
    Premium,
}

impl GlassQuality {
    pub const OPTIONS: [(Self, &'static str); 3] =
        [(Self::Lite, "Lite"), (Self::Adaptive, "Adaptive"), (Self::Premium, "Premium")];

    pub fn powered(self, on_battery: bool, saving: bool) -> Self {
        if saving {
            Self::Lite
        } else if on_battery && self == Self::Premium {
            Self::Adaptive
        } else {
            self
        }
    }

    pub fn live_amount(self, reveal: f32) -> f32 {
        match self {
            Self::Lite => 0.,
            Self::Adaptive => crate::anim::smoothstep(0., 0.85, reveal),
            Self::Premium => 1.,
        }
    }
}

impl Config {
    pub fn glass_quality(&self) -> GlassQuality {
        self.appearance.glass_quality.unwrap_or(if self.general.lightweight {
            GlassQuality::Lite
        } else {
            GlassQuality::Adaptive
        })
    }

    pub fn start_in_software(&self) -> bool {
        self.software_renderer()
            || (self.appearance.material() == Material::Liquid
                && self.glass_quality() == GlassQuality::Adaptive
                && self.general.idle_style == "hidden")
    }

    pub fn software_renderer(&self) -> bool {
        if self.appearance.material() == Material::Liquid {
            self.glass_quality() == GlassQuality::Lite
        } else {
            self.general.lightweight
        }
    }
}

impl Material {
    pub const OPTIONS: [(Self, &'static str); 3] =
        [(Self::Solid, "Solid"), (Self::Frosted, "Frosted"), (Self::Liquid, "Liquid Glass")];
}

/// A finish is a snapshot of existing sliders. Moving a slider immediately
/// creates a custom finish without a second source of truth in the config.
#[derive(Clone, Copy)]
pub struct GlassFinish(pub &'static str, pub f32, pub f32, pub f32);

impl GlassFinish {
    pub const ALL: [Self; 5] = [
        Self("Crystal", 5., 0.75, 0.70),
        Self("Frost", 15., 0.70, 0.48),
        Self("Smoky", 8., 0.88, 0.36),
        Self("Obsidian", 11., 1., 0.20),
        Self("Transparent", 2., 0.24, 0.84),
    ];
    pub fn matches(self, ap: &Appearance) -> bool {
        ap.glass_blur == self.1
            && (ap.expanded_opacity - self.2).abs() < 0.005
            && (ap.reflections - self.3).abs() < 0.005
    }
    pub fn changes(self, ap: &Appearance) -> Vec<(String, String, String)> {
        let mut changes = ap.material_changes(Material::Liquid);
        for (k, v) in [("glass_blur", self.1), ("expanded_opacity", self.2), ("reflections", self.3)] {
            changes.push(("appearance".into(), k.into(), format!("{v:.2}")));
        }
        changes
    }
}

impl Appearance {
    pub fn material(&self) -> Material {
        match (self.blur, self.liquid_glass) {
            (false, _) => Material::Solid,
            (true, false) => Material::Frosted,
            (true, true) => Material::Liquid,
        }
    }

    pub fn material_changes(&self, next: Material) -> Vec<(String, String, String)> {
        let mut changes = Vec::new();
        // Set the finish before enabling blur when switching from Solid.
        if next != Material::Solid && self.liquid_glass != (next == Material::Liquid) {
            changes.push(("appearance".into(), "liquid_glass".into(), (next == Material::Liquid).to_string()));
        }
        if self.blur != (next != Material::Solid) {
            changes.push(("appearance".into(), "blur".into(), (next != Material::Solid).to_string()));
        }
        changes
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            notch_width: 188.0,
            notch_height: 32.0,
            expanded_width: 600.0,
            collapsed_opacity: 1.0,
            expanded_opacity: 0.82,
            blur: true,
            liquid_glass: false,
            glass_quality: None,
            glass_blur: 5.,
            reflections: 0.7,
            pointer_light: true,
            auto_contrast: true,
            lens: true,
            magnetic_controls: true,
            shadow: false,
            bounce: 0.3,
            animation_speed: 1.0,
            reduced_motion: false,
            accent: "auto".into(),
            scale: 1.0,
            floating: false,
            top_offset: 10.0,
            glow: false,
            glow_opacity: 0.45,
            theme: "obsidian".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub toggle: String,
    pub pin: String,
    pub selection: String,
    pub ai: String,
    pub timer: String,
    pub clipboard: String,
    pub play_pause: String,
    /// Voice dictation: tap to start/stop, or hold to talk and release to finish.
    pub dictate: String,
    /// Quick Notes & To-Do tab hotkey (optional, e.g. "Ctrl+Alt+J").
    pub notes: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            toggle: "Ctrl+Alt+N".into(),
            pin: String::new(),
            selection: String::new(),
            ai: "Ctrl+Alt+Space".into(),
            timer: "Ctrl+Alt+T".into(),
            clipboard: "Ctrl+Alt+V".into(),
            play_pause: String::new(),
            dictate: "Ctrl+Alt+D".into(),
            notes: String::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Modules {
    pub media: bool,
    pub timer: bool,
    pub downloads: bool,
    pub privacy: bool,
    pub clipboard: bool,
    pub battery: bool,
    pub ai: bool,
    pub agents: bool,
    pub apps: bool,
    pub voice: bool,
    pub shelf: bool,
    pub ports: bool,
    pub locks: bool,
    pub osd: bool,
    pub bluetooth: bool,
    pub stats: bool,
    pub controls: bool,
    pub notes: bool,
    pub weather: bool,
    pub notifications: bool,
    pub network: bool,
    pub tools: bool,
    pub settings: bool,
}

impl Default for Modules {
    fn default() -> Self {
        Self {
            media: true,
            timer: true,
            downloads: true,
            privacy: true,
            clipboard: true,
            battery: true,
            ai: true,
            agents: true,
            apps: true,
            voice: true,
            shelf: true,
            ports: true,
            locks: true,
            osd: true,
            bluetooth: true,
            stats: true,
            controls: true,
            notes: true,
            weather: true,
            notifications: true,
            network: true,
            tools: true,
            settings: true,
        }
    }
}

impl Modules {
    pub fn is_enabled(&self, id: &str) -> bool {
        match id {
            "media" => self.media,
            "timer" => self.timer,
            "downloads" => self.downloads,
            "privacy" => self.privacy,
            "clipboard" => self.clipboard,
            "battery" => self.battery,
            "ai" => self.ai,
            "agents" => self.agents,
            "apps" => self.apps,
            "voice" => self.voice,
            "shelf" => self.shelf,
            "ports" => self.ports,
            "locks" => self.locks,
            "osd" => self.osd,
            "bluetooth" => self.bluetooth,
            "stats" => self.stats,
            "controls" => self.controls,
            "notes" => self.notes,
            "weather" => self.weather,
            "notifications" => self.notifications,
            "network" => self.network,
            "tools" => self.tools,
            "settings" => self.settings,
            _ => true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaCfg {
    pub visualizer: bool,
    /// Opt-in analysis of a matched player process tree while the player is visible.
    pub spectrum: bool,
    /// Show a peek when the track changes.
    pub peek_on_track_change: bool,
    /// Keep the live activity this many seconds after playback pauses.
    pub linger_after_pause_secs: u32,
}

impl Default for MediaCfg {
    fn default() -> Self {
        Self { visualizer: true, spectrum: false, peek_on_track_change: true, linger_after_pause_secs: 20 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TimerCfg {
    pub presets_min: Vec<u32>,
    pub sound: bool,
    /// Gain applied to the "done" chime (1.0 = as recorded).
    pub sound_volume: f32,
    #[serde(alias = "work_min", alias = "focus_min")]
    pub pomodoro_work_min: f32,
    #[serde(alias = "break_min", alias = "short_break_min")]
    pub pomodoro_break_min: f32,
    #[serde(alias = "long_break_min")]
    pub pomodoro_long_break_min: f32,
    #[serde(alias = "cycles")]
    pub pomodoro_cycles: u32,
    #[serde(alias = "focus_mode", alias = "suppress_peeks")]
    pub focus_suppress_peeks: bool,
}

impl Default for TimerCfg {
    fn default() -> Self {
        Self {
            presets_min: vec![1, 3, 5, 10, 15, 25, 45],
            sound: true,
            sound_volume: 1.6,
            pomodoro_work_min: 25.0,
            pomodoro_break_min: 5.0,
            pomodoro_long_break_min: 15.0,
            pomodoro_cycles: 4,
            focus_suppress_peeks: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardCfg {
    pub history: usize,
    pub flash_on_copy: bool,
}

impl Default for ClipboardCfg {
    fn default() -> Self {
        Self { history: 8, flash_on_copy: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadsCfg {
    /// Extra folders to watch (the user's Downloads folder is always watched).
    pub folders: Vec<String>,
    pub peek_on_complete: bool,
}

impl Default for DownloadsCfg {
    fn default() -> Self {
        Self { folders: Vec::new(), peek_on_complete: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BatteryCfg {
    pub low_threshold: u8,
    pub peek_on_plug: bool,
}

impl Default for BatteryCfg {
    fn default() -> Self {
        Self { low_threshold: 20, peek_on_plug: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AiCfg {
    /// Provider: "openrouter", "gemini", or "local" (keyless OpenAI-compatible such as Ollama).
    #[serde(alias = "backend", alias = "api_provider")]
    pub provider: String,
    /// Optional env variable name override for API key (never the key itself).
    #[serde(alias = "key_env")]
    pub api_key_env: String,
    /// Model id. The API key is never stored here: it is read from environment
    /// or a git-ignored `.env` file.
    pub model: String,
    /// Chat completions or Gemini streamGenerateContent endpoint.
    pub endpoint: String,
    pub max_tokens: u32,
    pub system_prompt: String,
}

impl Default for AiCfg {
    fn default() -> Self {
        Self {
            provider: "openrouter".into(),
            api_key_env: String::new(),
            model: "google/gemini-3.1-flash-lite".into(),
            endpoint: "https://openrouter.ai/api/v1/chat/completions".into(),
            max_tokens: 4096,
            system_prompt: "You are a quick assistant living in a small desktop notch. \
                Answer concisely: prefer a few short sentences or a compact list. Plain text, no markdown headings."
                .into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LocksCfg {
    /// Peek when Caps Lock / Num Lock / Scroll Lock is toggled.
    pub caps: bool,
    pub num: bool,
    pub scroll: bool,
}

impl Default for LocksCfg {
    fn default() -> Self {
        Self { caps: true, num: true, scroll: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ShelfCfg {
    /// Keep parked files across restarts (only the paths are stored).
    pub remember: bool,
}

impl Default for ShelfCfg {
    fn default() -> Self {
        Self { remember: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PortsCfg {
    /// Peek when a dev server starts listening.
    pub peek_on_start: bool,
    /// Always show these ports, whatever process owns them.
    pub extra_ports: Vec<u16>,
    /// Never show these ports.
    pub ignore_ports: Vec<u16>,
    /// Extra process names that count as dev servers (e.g. "myserver.exe").
    pub extra_processes: Vec<String>,
}

impl Default for PortsCfg {
    fn default() -> Self {
        Self { peek_on_start: true, extra_ports: Vec::new(), ignore_ports: Vec::new(), extra_processes: Vec::new() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceCfg {
    /// Groq speech-to-text model. The API key is never stored here: it is read
    /// from GROQ_API_KEY (environment or a git-ignored `.env` file).
    pub model: String,
    /// OpenAI-compatible API base URL.
    pub endpoint: String,
    /// "" = detect automatically, or an ISO code like "en" / "de".
    pub language: String,
    /// Names and terms the transcription should spell correctly.
    pub vocabulary: Vec<String>,
    /// LLM pass after transcription: "light" (fillers, punctuation),
    /// "medium" (also light rephrasing) or "off".
    pub cleanup: String,
    pub cleanup_model: String,
    /// Paste into the focused app; otherwise the text is only copied.
    pub auto_paste: bool,
    /// Recording stops automatically after this long.
    pub max_seconds: u32,
}

impl Default for VoiceCfg {
    fn default() -> Self {
        Self {
            model: "whisper-large-v3-turbo".into(),
            endpoint: "https://api.groq.com/openai/v1".into(),
            language: String::new(),
            vocabulary: Vec::new(),
            cleanup: "light".into(),
            cleanup_model: "llama-3.1-8b-instant".into(),
            auto_paste: true,
            max_seconds: 300,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct OsdCfg {
    /// Peek when the output volume or mute state changes.
    pub volume: bool,
    /// Handle the volume keys ourselves so Windows' own flyout stays hidden
    /// (falls back to the Windows flyout while the notch is hidden or open).
    pub replace_system_flyout: bool,
    /// Volume change per key press, in percent.
    pub volume_step: u32,
    /// Peek when the built-in display's brightness changes.
    pub brightness: bool,
}

impl Default for OsdCfg {
    fn default() -> Self {
        Self { volume: true, replace_system_flyout: true, volume_step: 2, brightness: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct BluetoothCfg {
    pub peek_on_connect: bool,
    pub peek_on_disconnect: bool,
    /// Warn once when a connected device's battery drops to this percentage.
    pub low_battery: u8,
}

impl Default for BluetoothCfg {
    fn default() -> Self {
        Self { peek_on_connect: true, peek_on_disconnect: true, low_battery: 15 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ControlsCfg {
    pub keep_awake_default: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct NotesCfg {
    pub max_items: usize,
}

impl Default for NotesCfg {
    fn default() -> Self {
        Self { max_items: 100 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct WeatherCfg {
    #[serde(alias = "url", alias = "api_url")]
    pub endpoint: String,
    pub latitude: f64,
    pub longitude: f64,
    #[serde(alias = "temperature_unit", alias = "unit")]
    pub units: String,
    #[serde(alias = "refresh_minutes", alias = "interval_mins")]
    pub refresh_mins: u32,
}

impl Default for WeatherCfg {
    fn default() -> Self {
        Self {
            endpoint: "https://api.open-meteo.com/v1/forecast".into(),
            latitude: 52.52,
            longitude: 13.41,
            units: "celsius".into(),
            refresh_mins: 30,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsCfg {
    #[serde(alias = "peek")]
    pub peek_on_receive: bool,
    #[serde(alias = "blocked_apps", alias = "muted_apps")]
    pub ignored_apps: Vec<String>,
    #[serde(alias = "history")]
    pub max_history: usize,
}

impl Default for NotificationsCfg {
    fn default() -> Self {
        Self { peek_on_receive: true, ignored_apps: Vec::new(), max_history: 25 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct NetworkCfg {
    #[serde(alias = "peek_disconnect")]
    pub peek_on_disconnect: bool,
    #[serde(alias = "heavy_threshold", alias = "threshold_kbps")]
    pub heavy_threshold_kbps: u64,
}

impl Default for NetworkCfg {
    fn default() -> Self {
        Self { peek_on_disconnect: true, heavy_threshold_kbps: 5000 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsCfg {
    pub show_advanced: bool,
}

impl Default for SettingsCfg {
    fn default() -> Self {
        Self { show_advanced: true }
    }
}

pub fn config_path() -> PathBuf {
    app_dir().join("config.toml")
}

// returned once per load and unpacked right away; boxing would buy nothing
#[allow(clippy::large_enum_variant)]
pub enum LoadResult {
    Ok(Config),
    /// File had errors; defaults (or last good config) should be kept.
    Invalid(String),
}

pub fn load() -> LoadResult {
    let path = config_path();
    match std::fs::read_to_string(&path) {
        Ok(text) => match toml::from_str::<Config>(&text) {
            Ok(c) => LoadResult::Ok(c.sanitized()),
            Err(e) => LoadResult::Invalid(e.message().to_string()),
        },
        Err(_) => {
            let _ = std::fs::write(&path, DEFAULT_TEMPLATE);
            LoadResult::Ok(Config::default())
        }
    }
}

/// Persist a single `[section] key = value` change while keeping the user's
/// comments and formatting intact.
pub fn set_value(section: &str, key: &str, value: &str) {
    set_values(&[(section.to_string(), key.to_string(), value.to_string())]);
}

/// One write per gesture so the watcher only sees the final style.
pub fn set_values(changes: &[(String, String, String)]) {
    if changes.is_empty() {
        return;
    }
    let path = config_path();
    let mut text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DEFAULT_TEMPLATE.to_string(),
        Err(e) => {
            crate::log!("config read failed: {e}");
            return;
        }
    };
    for (section, key, value) in changes {
        text = replace_value(&text, section, key, value);
    }
    if let Err(e) = std::fs::write(&path, text) {
        crate::log!("config write failed: {e}");
    }
}

fn replace_value(text: &str, section: &str, key: &str, value: &str) -> String {
    let mut out = Vec::new();
    let mut in_section = false;
    let mut done = false;
    let mut section_seen = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            if in_section && !done {
                out.push(format!("{key} = {value}"));
                done = true;
            }
            in_section = &t[1..t.len() - 1] == section;
            section_seen |= in_section;
        } else if in_section && !done {
            let k = t.split('=').next().unwrap_or("").trim();
            if k == key && !t.starts_with('#') {
                out.push(format!("{key} = {value}"));
                done = true;
                continue;
            }
        }
        out.push(line.to_string());
    }
    if !done {
        if !section_seen {
            out.push(String::new());
            out.push(format!("[{section}]"));
        }
        out.push(format!("{key} = {value}"));
    }
    out.join("\n") + "\n"
}

impl Config {
    pub fn sanitized(mut self) -> Self {
        if self.general.ultra_light {
            self.general.lightweight = true;
        }
        let g = &mut self.general;
        if g.quiet_start > 23 || g.quiet_end > 23 || g.quiet_start == g.quiet_end {
            (g.quiet_start, g.quiet_end) = (22, 7);
        }
        let mut seen = std::collections::HashSet::new();
        g.private_apps.retain(|app| {
            app.len() <= 1024
                && app.to_ascii_lowercase().ends_with(".exe")
                && !app.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?'))
                && seen.insert(app.to_ascii_lowercase())
        });
        g.private_apps.truncate(32);
        self.general.favorites.truncate(6);
        self.general.home_order = self.general.widget_order().into_iter().map(String::from).collect();
        let a = &mut self.appearance;
        a.notch_width = a.notch_width.clamp(80.0, 600.0);
        a.notch_height = a.notch_height.clamp(18.0, 64.0);
        a.expanded_width = a.expanded_width.clamp(420.0, 1000.0);
        a.collapsed_opacity = a.collapsed_opacity.clamp(0.2, 1.0);
        a.expanded_opacity = a.expanded_opacity.clamp(0.2, 1.0);
        a.glass_blur = if a.glass_blur.is_finite() { a.glass_blur.clamp(1., 16.).round() } else { 5. };
        a.reflections = if a.reflections.is_finite() { a.reflections.clamp(0., 1.) } else { 0.7 };
        a.bounce = a.bounce.clamp(0.0, 1.0);
        a.animation_speed = a.animation_speed.clamp(0.25, 4.0);
        a.scale = a.scale.clamp(0.5, 2.5);
        a.top_offset = a.top_offset.clamp(0.0, 48.0);
        a.glow_opacity = a.glow_opacity.clamp(0.0, 1.0);
        self.clipboard.history = self.clipboard.history.clamp(1, 30);
        self.voice.max_seconds = self.voice.max_seconds.clamp(5, 780);
        self.osd.volume_step = self.osd.volume_step.clamp(1, 25);
        self.bluetooth.low_battery = self.bluetooth.low_battery.min(100);
        self.timer.pomodoro_work_min = self.timer.pomodoro_work_min.clamp(0.01, 240.0);
        self.timer.pomodoro_break_min = self.timer.pomodoro_break_min.clamp(0.01, 120.0);
        self.timer.pomodoro_long_break_min = self.timer.pomodoro_long_break_min.clamp(0.01, 180.0);
        self.timer.pomodoro_cycles = self.timer.pomodoro_cycles.clamp(1, 16);
        self.weather.latitude = self.weather.latitude.clamp(-90.0, 90.0);
        self.weather.longitude = self.weather.longitude.clamp(-180.0, 180.0);
        self.weather.refresh_mins = self.weather.refresh_mins.clamp(1, 360);
        self.notifications.max_history = self.notifications.max_history.clamp(1, 100);
        self.network.heavy_threshold_kbps = self.network.heavy_threshold_kbps.clamp(10, 10_000_000);
        self.notes.max_items = self.notes.max_items.clamp(1, 500);
        self
    }
}

pub const DEFAULT_TEMPLATE: &str = r##"# Dynamic Notch configuration
# Saved changes are applied immediately (hot reload).

[general]
lightweight = false
ultra_light = false
battery_saver = true
check_updates = false
install_updates = false
quiet_hours = false
quiet_start = 22
quiet_end = 7
quiet_capture = false
private_apps = []
presentation = false
gestures = false
auto_theme = false
wallpaper = false
gradient = ""
border = false
shape = "Notch"
layout = "Default"
favorites = []
smart_expand = true
# home_order = ["timer", "downloads", "notes", "controls", "stats"]
# "primary", "active" (follow the focused window) or a monitor number (1, 2, ...)
monitor = "primary"
expand_on_hover = true
hover_delay_ms = 140
collapse_delay_ms = 60
hide_in_fullscreen = true
# "notch" = always visible, "pill" = slim line when idle, "hidden" = only on activity/hover
idle_style = "notch"
start_with_windows = false

[appearance]
notch_width = 188
notch_height = 32
expanded_width = 600
collapsed_opacity = 1.0
expanded_opacity = 0.82
blur = true
liquid_glass = false
# Explicit quality applies only to Liquid Glass. Choose lite, adaptive or premium.
# glass_quality = "adaptive"
glass_blur = 5
reflections = 0.7
pointer_light = true
auto_contrast = true
lens = true
magnetic_controls = true
shadow = false
# 0 = no overshoot ... 1 = very bouncy
bounce = 0.3
reduced_motion = false
animation_speed = 1.0
# "auto" picks the accent from album art, or use "#RRGGBB"
accent = "auto"
scale = 1.0
# Floating Dynamic Island style (detached from top bezel)
floating = false
top_offset = 10.0
glow = false
glow_opacity = 0.45
# Theme preset: "obsidian", "midnight", "frosted", "rose", "emerald"
theme = "obsidian"

[hotkeys]
pin = ""
# Modifiers: Ctrl, Alt, Shift, Win. Keys: A-Z, 0-9, F1-F24, Space, Enter, Tab, Esc,
# Up/Down/Left/Right, Home, End, PageUp, PageDown, Insert, Delete, `, -, =, [, ], ;, ', ",", ., /
# Leave empty to disable.
toggle = "Ctrl+Alt+N"
ai = "Ctrl+Alt+Space"
timer = "Ctrl+Alt+T"
clipboard = "Ctrl+Alt+V"
play_pause = ""
# Voice dictation: tap to start/stop, or hold to talk and release to finish.
dictate = "Ctrl+Alt+D"
notes = ""

[modules]
media = true
timer = true
downloads = true
privacy = true
clipboard = true
battery = true
ai = true
agents = true
apps = true
voice = true
shelf = true
ports = true
locks = true
osd = true
bluetooth = true
stats = true
controls = true
notes = true
weather = true
notifications = true
network = true
tools = true
settings = true

[media]
visualizer = true
spectrum = false
peek_on_track_change = true
linger_after_pause_secs = 20

[timer]
presets_min = [1, 3, 5, 10, 15, 25, 45]
sound = true
# loudness of the "done" chime; 1.0 = system default, capped before it would clip
sound_volume = 1.6
pomodoro_work_min = 25
pomodoro_break_min = 5
pomodoro_long_break_min = 15
pomodoro_cycles = 4
focus_suppress_peeks = false

[clipboard]
history = 8
flash_on_copy = true

[downloads]
# Extra folders to watch; your Downloads folder is always watched.
folders = []
peek_on_complete = true

[battery]
low_threshold = 20
peek_on_plug = true

[ai]
# Provider: "openrouter", "gemini", or "local" (keyless OpenAI-compatible such as Ollama)
provider = "openrouter"
api_key_env = ""
# The API key is NOT stored here. Put it in a .env file:
#   OPENROUTER_API_KEY=sk-or-...  or  GEMINI_API_KEY=...
# (searched next to the exe, in the project folder and in %APPDATA%\DynamicNotch)
model = "google/gemini-3.1-flash-lite"
endpoint = "https://openrouter.ai/api/v1/chat/completions"
max_tokens = 4096
system_prompt = "You are a quick assistant living in a small desktop notch. Answer concisely: prefer a few short sentences or a compact list. Plain text, no markdown headings."

[voice]
# Speech to text with Groq. The API key is NOT stored here. Put it in a .env file:
#   GROQ_API_KEY=gsk_...
# (same places as OPENROUTER_API_KEY). Get one at https://console.groq.com/keys
model = "whisper-large-v3-turbo"
endpoint = "https://api.groq.com/openai/v1"
# "" = detect the language automatically, or e.g. "en", "de"
language = ""
# Names and terms to spell correctly, e.g. ["Groq", "DynamicNotch"]
vocabulary = []
# Clean-up pass after transcription: "light" (fillers, punctuation), "medium" (also light rephrasing) or "off"
cleanup = "light"
cleanup_model = "llama-3.1-8b-instant"
# Paste into the focused app; when false the text is only copied
auto_paste = true
max_seconds = 300

[locks]
# Peek when a lock key is toggled
caps = true
num = true
scroll = false

[shelf]
# Keep parked files across restarts (only the paths are stored)
remember = true

[ports]
# Peek when a dev server starts listening
peek_on_start = true
# Always show / never show these ports
extra_ports = []
ignore_ports = []
# Extra process names that count as dev servers, e.g. ["myserver.exe"]
extra_processes = []

[osd]
# Volume / brightness peeks
volume = true
# Take over the volume keys so the Windows flyout stays hidden
# (the Windows flyout still shows while the notch is hidden or open)
replace_system_flyout = true
# Percent per volume key press
volume_step = 2
# Built-in display only; Windows may still show its own brightness flyout
brightness = true

[bluetooth]
peek_on_connect = true
peek_on_disconnect = true
# Warn once when a connected device's battery drops to this percentage (0 = off)
low_battery = 15

[controls]
keep_awake_default = false

[notes]
max_items = 100

[weather]
endpoint = "https://api.open-meteo.com/v1/forecast"
latitude = 52.52
longitude = 13.41
units = "celsius"
refresh_mins = 30

[notifications]
peek_on_receive = true
ignored_apps = []
max_history = 25

[network]
peek_on_disconnect = true
heavy_threshold_kbps = 5000

[settings]
show_advanced = true
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_preserves_module_limits_and_legacy_preferences() {
        use GlassQuality::*;
        let mut c = Config::default();
        c.appearance.liquid_glass = true;
        assert_eq!(c.glass_quality(), Adaptive);
        c.general.ultra_light = true;
        c.general.idle_style = "hidden".into();
        c = c.sanitized();
        assert_eq!(c.glass_quality(), Lite);
        for (q, _) in GlassQuality::OPTIONS {
            c.appearance.glass_quality = Some(q);
            let restored: Config = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
            assert!(restored.general.ultra_light && restored.general.lightweight);
            assert_eq!(restored.glass_quality(), q);
            assert_eq!(restored.software_renderer(), q == Lite);
            assert_eq!(restored.start_in_software(), q != Premium);
        }
        c.appearance.liquid_glass = false;
        assert!(c.software_renderer());
    }

    #[test]
    fn quality_reduces_on_battery_and_releases_live_blur_at_idle() {
        use GlassQuality::*;
        for (q, _) in GlassQuality::OPTIONS {
            assert_eq!(q.powered(false, false), q);
            assert_eq!(q.powered(true, true), Lite);
        }
        assert_eq!(Premium.powered(true, false), Adaptive);
        assert_eq!(Lite.powered(true, false), Lite);
        assert_eq!(Lite.live_amount(1.), 0.);
        assert_eq!(Premium.live_amount(0.), 1.);
        assert_eq!(Adaptive.live_amount(0.), 0.);
        assert_eq!(Adaptive.live_amount(1.), 1.);
        let samples: Vec<_> = (0..=100).map(|i| Adaptive.live_amount(i as f32 / 100.)).collect();
        assert!(samples.windows(2).all(|s| (0.0..0.02).contains(&(s[1] - s[0]))));
        assert_eq!(samples[100], 1.);
    }

    #[test]
    fn glass_controls_bound_invalid_values() {
        let c: Config = toml::from_str("[appearance]\nglass_blur=100\nreflections=-0.1").unwrap();
        let ap = c.sanitized().appearance;
        assert_eq!((ap.glass_blur, ap.reflections), (16., 0.));
    }

    #[test]
    fn surface_works_with_old_configs_and_preserves_themes() {
        for (prefs, expected) in [
            ("", Material::Frosted),
            ("blur = false", Material::Solid),
            ("liquid_glass = true", Material::Liquid),
            ("blur = false\nliquid_glass = true", Material::Solid),
        ] {
            let c: Config = toml::from_str(&format!("[appearance]\ntheme = 'rose'\n{prefs}")).unwrap();
            assert_eq!(c.appearance.material(), expected);
            assert!(c.appearance.material_changes(expected).is_empty());
            for (next, _) in Material::OPTIONS {
                let mut doc = toml::Value::try_from(&c).unwrap();
                for (group, k, value) in c.appearance.material_changes(next) {
                    doc[&group].as_table_mut().unwrap().insert(k, toml::Value::Boolean(value == "true"));
                }
                let config: Config = doc.try_into().unwrap();
                assert_eq!(config.appearance.material(), next);
                assert_eq!(config.appearance.theme, "rose");
            }
        }
    }

    #[test]
    fn each_glass_finish_round_trips_and_preserves_other_preferences() {
        let original="[general]\nultra_light = true\n# preserve this\n[appearance]\nblur = false\nlens = false\nglass_quality = \"premium\"\n";
        let cfg: Config = toml::from_str(original).unwrap();
        for finish in GlassFinish::ALL {
            let mut text = original.to_string();
            for (group, key, value) in finish.changes(&cfg.appearance) {
                text = replace_value(&text, &group, &key, &value);
            }
            assert!(text.contains("# preserve this"));
            let c: Config = toml::from_str(&text).unwrap();
            assert!(c.general.ultra_light && !c.appearance.lens);
            assert_eq!(c.glass_quality(), GlassQuality::Premium);
            assert_eq!(c.appearance.material(), Material::Liquid);
            assert!(finish.matches(&c.appearance));
            assert_eq!(GlassFinish::ALL.iter().filter(|f| f.matches(&c.appearance)).count(), 1);
        }
    }

    #[test]
    fn template_parses_to_defaults() {
        let c: Config = toml::from_str(DEFAULT_TEMPLATE).expect("template must parse");
        let d = Config::default();
        assert_eq!(c.general.monitor, d.general.monitor);
        assert_eq!(c.appearance.notch_width, d.appearance.notch_width);
        assert_eq!(c.appearance.floating, d.appearance.floating);
        assert_eq!(c.appearance.top_offset, d.appearance.top_offset);
        assert_eq!(c.appearance.theme, d.appearance.theme);
        assert_eq!(c.appearance.material(), Material::Frosted);
        assert_eq!(c.hotkeys.ai, d.hotkeys.ai);
        assert_eq!(c.hotkeys.notes, d.hotkeys.notes);
        assert_eq!(c.ai.model, d.ai.model);
        assert_eq!(c.ai.provider, d.ai.provider);
        assert_eq!(c.timer.presets_min, d.timer.presets_min);
        assert_eq!(c.timer.pomodoro_work_min, d.timer.pomodoro_work_min);
        assert_eq!(c.hotkeys.dictate, d.hotkeys.dictate);
        assert_eq!(c.voice.model, d.voice.model);
        assert_eq!(c.voice.cleanup, d.voice.cleanup);
        assert_eq!(c.locks.caps, d.locks.caps);
        assert_eq!(c.ports.peek_on_start, d.ports.peek_on_start);
        assert!(c.modules.voice && c.modules.shelf && c.modules.ports && c.modules.locks);
        assert!(c.modules.osd && c.modules.bluetooth && c.modules.stats);
        assert!(
            c.modules.controls
                && c.modules.notes
                && c.modules.weather
                && c.modules.notifications
                && c.modules.network
                && c.modules.settings
        );
        assert_eq!(c.osd.volume_step, d.osd.volume_step);
        assert_eq!(c.osd.replace_system_flyout, d.osd.replace_system_flyout);
        assert_eq!(c.bluetooth.low_battery, d.bluetooth.low_battery);
        assert_eq!(c.weather.refresh_mins, d.weather.refresh_mins);
        assert_eq!(c.notifications.max_history, d.notifications.max_history);
        assert_eq!(c.network.heavy_threshold_kbps, d.network.heavy_threshold_kbps);
    }

    #[test]
    fn dashboard_order_is_complete_and_unique() {
        let c: Config = toml::from_str(
            r#"[general]
home_order = ["stats", "unknown", "notes", "stats"]
[general.monitor_offsets]
2 = -120"#,
        )
        .unwrap();
        let c = c.sanitized();
        assert_eq!(&c.general.home_order[..3], ["stats", "notes", "timer"]);
        assert_eq!(c.general.home_order.len(), HOME_WIDGETS.len());
        assert_eq!(c.general.monitor_offsets["2"], -120.0);
        assert!(!c.general.lightweight);
        assert!(c.general.smart_expand);
    }

    #[test]
    fn smart_desktop_rejects_invalid_rules_and_keeps_existing_defaults() {
        let mut cfg = Config::default();
        cfg.general.quiet_start = 24;
        cfg.general.quiet_end = 24;
        cfg.general.private_apps =
            ["Demo.exe", "DEMO.EXE", "*", "path/to/demo.exe", "*.exe", "other.exe"].map(String::from).into();
        let cfg = cfg.sanitized();
        assert_eq!((cfg.general.quiet_start, cfg.general.quiet_end), (22, 7));
        assert_eq!(cfg.general.private_apps, ["Demo.exe", "other.exe"]);
        assert!(!cfg.general.quiet_capture && !cfg.general.quiet_hours && !cfg.media.spectrum);
    }

    #[test]
    fn partial_config() {
        let c: Config = toml::from_str("[appearance]\nblur = false\nfloating = true\ntop_offset = 999\n").unwrap();
        let c = c.sanitized();
        assert!(!c.appearance.blur);
        assert!(c.appearance.floating);
        assert_eq!(c.appearance.top_offset, 48.0);
        assert_eq!(c.general.monitor, "primary");
    }
}
