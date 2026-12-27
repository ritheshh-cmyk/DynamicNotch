"""Centralized opaque-box contract definitions for DynamicNotch E2E tests.

Derived from ORIGINAL_REQUEST.md, PROJECT.md, TEST_INFRA.md, and baseline
source contracts (v0.1.0 + Waves A, B, C). Zero dependency on Rust internals.
"""

from __future__ import annotations

import json
import os
import re
from dataclasses import dataclass
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parent.parent
TESTS_DIR = Path(__file__).resolve().parent

RELEASE_EXE = REPO_ROOT / "target" / "release" / "dynamic-notch.exe"
DEBUG_EXE = REPO_ROOT / "target" / "debug" / "dynamic-notch.exe"
PREBUILT_EXE = (
    REPO_ROOT
    / "target"
    / "prebuilt"
    / "app"
    / "dynamic-notch-v0.1.0-windows-x64"
    / "dynamic-notch.exe"
)

# Win32 / IPC constants
MUTEX_NAME = "Local\\DynamicNotch.SingleInstance"
WINDOW_CLASS = "DynamicNotch.Window"
SIDECAR = os.environ.get("DN_E2E_SIDECAR") == "1"
if SIDECAR:
    # Fail closed on older binaries that only know the desktop instance.
    MUTEX_NAME = "Local\\DynamicNotch.TestInstance"
    WINDOW_CLASS = "DynamicNotch.TestWindow"
    data = Path(os.environ["DN_E2E_EXE"]).read_bytes()
    if any(name.encode("utf-16le") not in data for name in (MUTEX_NAME, WINDOW_CLASS)):
        raise RuntimeError("This binary does not support isolated window and mutex names")
    del data
WINDOW_TITLE = "Dynamic Notch"
COPYDATA_MAGIC = 0x4E4F_5443  # "NOTC"

WS_EX_TOOLWINDOW = 0x00000080
WS_EX_TOPMOST = 0x00000008
WS_EX_NOACTIVATE = 0x08000000
WS_EX_NOREDIRECTIONBITMAP = 0x00200000

# Logical DIP window bounds
WIN_H_DIP = 520.0
DEFAULT_NOTCH_W = 188.0
DEFAULT_NOTCH_H = 32.0
DEFAULT_EXPANDED_W = 600.0
HOME_TILES_BUDGET = 4

# CLI / IPC contracts
HELP_FLAGS = ("-h", "--help", "help", "/?")
HELP_EXPECTED_TOKENS = (
    "Dynamic Notch",
    "USAGE:",
    "notify",
    "progress",
    "timer",
    "ask",
    "claude",
    "toggle",
    "expand",
    "collapse",
    "ai",
    "reload",
    "quit",
)

CORE_IPC_VERBS = (
    "toggle",
    "expand",
    "show",
    "open",
    "collapse",
    "close",
    "ai",
    "reload",
    "notify",
    "claude",
    "quit",
    "exit",
    "progress",
    "timer",
    "ask",
    "playpause",
    "play",
    "pause",
    "next",
    "prev",
    "previous",
    "dictate",
)

CORE_PAGES = (
    "media",
    "timer",
    "clipboard",
    "downloads",
    "ai",
    "voice",
    "shelf",
    "ports",
    "home",
)
WAVE_A_PAGES = ("controls", "notes")
WAVE_B_PAGES = ("notifications", "network")
WAVE_C_PAGES = ("settings",)
ALL_PAGES = CORE_PAGES + WAVE_A_PAGES + WAVE_B_PAGES + WAVE_C_PAGES

# Config modules & bounds
MODULES_CORE = (
    "media",
    "timer",
    "downloads",
    "privacy",
    "clipboard",
    "battery",
    "ai",
    "voice",
    "shelf",
    "ports",
    "locks",
    "osd",
    "bluetooth",
    "stats",
)
MODULES_WAVE_A = ("controls", "notes")
MODULES_WAVE_B = ("weather", "notifications", "network")
MODULES_WAVE_C = ("settings",)

CLAMP_BOUNDS: dict[tuple[str, str], tuple[float, float]] = {
    ("appearance", "notch_width"): (80.0, 600.0),
    ("appearance", "notch_height"): (18.0, 64.0),
    ("appearance", "expanded_width"): (420.0, 1000.0),
    ("appearance", "collapsed_opacity"): (0.2, 1.0),
    ("appearance", "expanded_opacity"): (0.2, 1.0),
    ("appearance", "bounce"): (0.0, 1.0),
    ("appearance", "animation_speed"): (0.25, 4.0),
    ("appearance", "scale"): (0.5, 2.5),
    ("appearance", "top_offset"): (0.0, 48.0),
    ("appearance", "glow_opacity"): (0.0, 1.0),
    ("clipboard", "history"): (1, 30),
    ("voice", "max_seconds"): (5, 780),
    ("osd", "volume_step"): (1, 25),
    ("bluetooth", "low_battery"): (0, 100),
}

HOTKEY_KEYS_CORE = ("toggle", "ai", "timer", "clipboard", "play_pause", "dictate")
HOTKEY_KEYS_ALL = HOTKEY_KEYS_CORE + ("notes",)

DOTENV_SECRET_KEYS = (
    "OPENROUTER_API_KEY",
    "GEMINI_API_KEY",
    "GROQ_API_KEY",
    "OPENAI_API_KEY",
)

THEME_PRESETS = ("obsidian", "default", "midnight", "frosted", "rose", "emerald")

LOG_ROTATE_BYTES = 512 * 1024  # 524,288 bytes

LOG_MARKERS = {
    "started": "started:",
    "ipc": "ipc:",
    "config_reloaded": "config reloaded",
    "config_error": "config error:",
    "hotkey_problems": "hotkey problems:",
    "timer_done": "timer done",
    "panic": "PANIC:",
    "fatal": "fatal:",
}

# Candidate config key aliases for Wave A/B/C tolerance across implementations
CONFIG_KEY_ALIASES: dict[tuple[str, str], tuple[str, ...]] = {
    ("ai", "provider"): ("provider", "backend", "api_provider"),
    ("ai", "api_key_env"): ("api_key_env", "key_env"),
    ("timer", "pomodoro_work_min"): ("pomodoro_work_min", "work_min", "focus_min"),
    ("timer", "pomodoro_break_min"): ("pomodoro_break_min", "break_min", "short_break_min"),
    ("timer", "pomodoro_long_break_min"): ("pomodoro_long_break_min", "long_break_min"),
    ("timer", "pomodoro_cycles"): ("pomodoro_cycles", "cycles"),
    ("timer", "focus_suppress_peeks"): ("focus_suppress_peeks", "focus_mode", "suppress_peeks"),
    ("weather", "endpoint"): ("endpoint", "url", "api_url"),
    ("weather", "units"): ("units", "temperature_unit", "unit"),
    ("weather", "refresh_mins"): ("refresh_mins", "refresh_minutes", "interval_mins"),
    ("notifications", "peek_on_receive"): ("peek_on_receive", "peek"),
    ("notifications", "ignored_apps"): ("ignored_apps", "blocked_apps", "muted_apps"),
    ("notifications", "max_history"): ("max_history", "history"),
    ("network", "peek_on_disconnect"): ("peek_on_disconnect", "peek_disconnect"),
    ("network", "heavy_threshold_kbps"): (
        "heavy_threshold_kbps",
        "heavy_threshold",
        "threshold_kbps",
    ),
    ("appearance", "floating"): ("floating", "island"),
    ("appearance", "top_offset"): ("top_offset", "offset_y", "floating_offset"),
    ("appearance", "glow"): ("glow", "accent_glow"),
    ("appearance", "glow_opacity"): ("glow_opacity",),
    ("appearance", "theme"): ("theme", "preset"),
}


@dataclass(frozen=True)
class FeatureSpec:
    id: str
    wave: str  # "core" | "A" | "B" | "C"
    name: str
    module_id: str | None
    page_id: str | None


FEATURES: dict[str, FeatureSpec] = {
    "F0": FeatureSpec("F0", "core", "Core Lifecycle, CLI, IPC, Config & Hot-Reload", None, "home"),
    "F1": FeatureSpec("F1", "A", "Quick Controls + Keep Awake (Wave A1)", "controls", "controls"),
    "F2": FeatureSpec("F2", "A", "Ask AI Upgrades (Wave A2)", "ai", "ai"),
    "F3": FeatureSpec("F3", "A", "Quick Notes & Mini To-Do (Wave A3)", "notes", "notes"),
    "F4": FeatureSpec("F4", "A", "Pomodoro & Focus Mode (Wave A4)", "timer", "timer"),
    "F5": FeatureSpec("F5", "B", "Live Weather on Clock Card (Wave B5)", "weather", "home"),
    "F6": FeatureSpec("F6", "B", "Windows Notifications Mirror (Wave B6)", "notifications", "notifications"),
    "F7": FeatureSpec("F7", "B", "Live Network Speed & Wi-Fi Peeks (Wave B7)", "network", "network"),
    "F8": FeatureSpec("F8", "C", "Floating Island, Glow & Themes (Wave C9)", None, "home"),
    "F9": FeatureSpec("F9", "C", "In-App Settings Tab (Wave C10)", "settings", "settings"),
}

ALL_WAVES = ("core", "A", "B", "C")


def _toml_literal(val: Any) -> str:
    if isinstance(val, bool):
        return "true" if val else "false"
    if isinstance(val, (int, float)):
        return str(val)
    if isinstance(val, str):
        escaped = val.replace("\\", "\\\\").replace('"', '\\"')
        return f'"{escaped}"'
    if isinstance(val, (list, tuple)):
        inner = ", ".join(_toml_literal(item) for item in val)
        return f"[{inner}]"
    raise TypeError(f"Unsupported TOML value type: {type(val).__name__}")


def build_safe_config_toml(
    overrides: dict[str, dict[str, Any]] | None = None,
    header_comments: list[str] | None = None,
) -> str:
    """Build a non-disruptive test config.toml merged with caller overrides."""
    sections: dict[str, dict[str, Any]] = {
        "general": {
            "monitor": "primary",
            "expand_on_hover": False,
            "hover_delay_ms": 140,
            "collapse_delay_ms": 60,
            "hide_in_fullscreen": False,
            "idle_style": "notch",
            "start_with_windows": False,
        },
        "appearance": {
            "notch_width": 188,
            "notch_height": 32,
            "expanded_width": 600,
            "collapsed_opacity": 1.0,
            "expanded_opacity": 0.82,
            "blur": True,
            "shadow": False,
            "bounce": 0.3,
            "animation_speed": 1.0,
            "accent": "auto",
            "scale": 1.0,
        },
        "hotkeys": {
            "toggle": "",
            "ai": "",
            "timer": "",
            "clipboard": "",
            "play_pause": "",
            "dictate": "",
        },
        "timer": {
            "presets_min": [1, 3, 5, 10, 15, 25, 45],
            "sound": False,
            "sound_volume": 1.0,
        },
        "shelf": {
            "remember": False,
        },
        "osd": {
            "volume": True,
            "replace_system_flyout": False,
            "volume_step": 2,
            "brightness": True,
        },
    }

    if overrides:
        for sec, kv in overrides.items():
            target = sections.setdefault(sec, {})
            for k, v in kv.items():
                target[k] = v

    lines: list[str] = []
    if header_comments:
        for c in header_comments:
            lines.append(c if c.startswith("#") else f"# {c}")
    else:
        lines.append("# Dynamic Notch E2E isolated configuration")

    for sec, kv in sections.items():
        lines.append("")
        lines.append(f"[{sec}]")
        for k, v in kv.items():
            lines.append(f"{k} = {_toml_literal(v)}")

    lines.append("")
    return "\n".join(lines)


def detect_waves_from_config_text(toml_text: str) -> set[str]:
    """Detect compiled wave capabilities from DEFAULT_TEMPLATE / config.toml."""
    waves = {"core"}
    lower = toml_text.lower()
    if any(m in lower for m in ("controls =", "notes =", "pomodoro", "[controls]", "[notes]")):
        waves.add("A")
    if any(m in lower for m in ("[weather]", "[notifications]", "[network]", "weather =", "notifications =", "network =")):
        waves.add("B")
    if any(m in lower for m in ("floating =", "top_offset =", "[settings]", "settings =")):
        waves.add("C")
    return waves


def detect_waves_from_binary_bytes(exe_path: Path) -> set[str]:
    """Read-only static capability probe of dynamic-notch.exe UTF-8 markers.

    Used when a live desktop instance owns Local\\DynamicNotch.SingleInstance so
    we never launch or interfere with the desktop session during probing.
    """
    waves = {"core"}
    try:
        data = exe_path.read_bytes()
    except OSError:
        return waves

    # Wave A markers: controls/notes modules & pomodoro/provider config
    wave_a_hits = sum(
        1
        for marker in (
            b"controls =",
            b"notes =",
            b"notes.json",
            b"SetThreadExecutionState",
            b"pomodoro",
            b"streamGenerateContent",
        )
        if marker in data
    )
    if wave_a_hits >= 2:
        waves.add("A")

    # Wave B markers: weather / notifications / network modules
    wave_b_hits = sum(
        1
        for marker in (
            b"[weather]",
            b"open-meteo",
            b"[notifications]",
            b"UserNotificationListener",
            b"[network]",
            b"NotifyIpInterfaceChange",
        )
        if marker in data
    )
    if wave_b_hits >= 2:
        waves.add("B")

    # Wave C markers: floating island / glow / themes / settings tab
    wave_c_hits = sum(
        1
        for marker in (
            b"top_offset",
            b"glow_opacity",
            b"floating =",
            b"[settings]",
            b"settings =",
        )
        if marker in data
    )
    if wave_c_hits >= 2:
        waves.add("C")

    return waves


def pick_config_value(cfg: dict[str, Any], section: str, logical_key: str, default: Any = None) -> Any:
    """Read a config key tolerating documented Wave alias names."""
    sec = cfg.get(section)
    if not isinstance(sec, dict):
        return default
    aliases = CONFIG_KEY_ALIASES.get((section, logical_key), (logical_key,))
    for candidate in aliases:
        if candidate in sec:
            return sec[candidate]
    return default


def openrouter_sse_body(chunks: list[str], model: str = "test-model") -> bytes:
    """Format an OpenAI / OpenRouter SSE response body."""
    parts: list[str] = []
    for text in chunks:
        frame = {"id": "chatcmpl-e2e", "model": model, "choices": [{"index": 0, "delta": {"content": text}}]}
        parts.append(f"data: {json.dumps(frame)}\n\n")
    parts.append("data: [DONE]\n\n")
    return "".join(parts).encode("utf-8")


def gemini_sse_body(chunks: list[str]) -> bytes:
    """Format a Gemini streamGenerateContent SSE response body."""
    parts: list[str] = []
    for text in chunks:
        frame = {"candidates": [{"content": {"role": "model", "parts": [{"text": text}]}}]}
        parts.append(f"data: {json.dumps(frame)}\n\n")
    return "".join(parts).encode("utf-8")


def gemini_json_body(full_text: str) -> bytes:
    """Format a non-streaming Gemini generateContent JSON response body."""
    payload = {"candidates": [{"content": {"role": "model", "parts": [{"text": full_text}]}}]}
    return json.dumps(payload).encode("utf-8")


def open_meteo_json_body(temperature_2m: float = 22.4, weather_code: int = 1) -> bytes:
    """Format an Open-Meteo current weather JSON response."""
    payload = {
        "latitude": 52.52,
        "longitude": 13.41,
        "current_units": {"temperature_2m": "°C", "weather_code": "wmo code"},
        "current": {
            "time": "2026-11-20T12:00",
            "temperature_2m": temperature_2m,
            "weather_code": weather_code,
        },
    }
    return json.dumps(payload).encode("utf-8")


def validate_no_secret_leak(text: str, secret: str) -> bool:
    """Return True if secret does NOT appear in text."""
    return bool(secret) and secret not in text


def parse_started_log_line(log_text: str) -> dict[str, str] | None:
    """Extract fields from `started: scale=... monitor=(...)`."""
    m = re.search(r"started:\s+scale=([^\s]+)\s+monitor=(\([^)]+\))", log_text)
    if not m:
        return None
    return {"scale": m.group(1), "monitor": m.group(2)}
