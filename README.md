<div align="center">

# Dynamic Notch

**The notch Windows never had.**

A small black island at the top of your screen for music, timers, downloads, dictation and AI.
It grows when something happens and gets out of the way when nothing does.

[![CI](https://github.com/ritheshh-cmyk/DynamicNotch/actions/workflows/ci.yml/badge.svg)](https://github.com/ritheshh-cmyk/DynamicNotch/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/ritheshh-cmyk/DynamicNotch?label=release)](https://github.com/ritheshh-cmyk/DynamicNotch/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Windows 10 | 11, x64 | ARM64](https://img.shields.io/badge/Windows-10%20%7C%2011%20·%20x64%20%7C%20ARM64-0078D4)

[**Download**](https://github.com/ritheshh-cmyk/DynamicNotch/releases) · [Changelog](CHANGELOG.md) · [Report a bug](https://github.com/ritheshh-cmyk/DynamicNotch/issues)

<img src="docs/images/expanded.png" alt="The open notch: now playing, a timer, the last clipboard item and a running download" width="860">

</div>

<table>
  <tr>
    <td><img src="docs/images/live-activity.png" alt="Live activities: a countdown and the album art of the current track"></td>
    <td><img src="docs/images/peek-download.png" alt="Peek: download complete, with an Open button"></td>
    <td><img src="docs/images/peek-claude.png" alt="Peek: Claude finished, click to jump back to the terminal"></td>
  </tr>
  <tr>
    <td align="center"><sub>Live activities</sub></td>
    <td align="center"><sub>Peeks</sub></td>
    <td align="center"><sub>Claude Code hook</sub></td>
  </tr>
</table>

<sub>Screenshots illustrate the original project's layout. Your settings may differ.</sub>

## Contents

- [How it works](#how-it-works)
- [Modules](#modules)
- [Quick start](#quick-start-for-windows)
- [Hotkeys](#hotkeys)
- [Configuration](#configuration)
- [AI and dictation keys](#ai-and-dictation-keys)
- [Scripting](#scripting)
- [Claude Code hook](#claude-code-hook)
- [Performance](#performance)
- [Privacy](#privacy)
- [Building from source](#building-from-source)
- [Troubleshooting](#troubleshooting)

## How it works

The notch has four sizes and moves between them with spring physics.

1. **Rests.** A 188 × 32 px notch at the top of your monitor. Hover it and it leans toward your cursor. It hides for fullscreen games, videos and presentations.
2. **Lives.** When music plays or a timer runs, the notch widens just enough to show it: album art and a visualizer, or a countdown ring. A second live activity gets its own bubble.
3. **Peeks.** Events slide out for about three seconds: a finished download, a plugged-in charger, Caps Lock, a new track. Click a peek to open what it's about.
4. **Opens.** Hover, click or press <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>N</kbd> for the full panel on frosted glass. Choose **All** for the grouped page list. The gear opens Settings. Click the pin beside it to keep the panel open while you work. The last pinned page reopens on a normal restart without taking keyboard focus. Unpin to resume auto-close. Closing the panel clears the pin.

## Modules

Each module is a single Rust file that sleeps until Windows tells it something changed. Turn any of them off from the tray menu or in the config.

| Module | What it does | Built on |
| --- | --- | --- |
| **Media** | Dedicated Music Player tab + Home card with album-art accent, multi-player session switcher, Shuffle & Repeat toggles, seekable timeline, and Ask AI / Copy track. | System Media Transport Controls |
| **Timer** | Timers, Pomodoro work/break cycles (with Skip phase), Focus Mode peek suppression, and a stopwatch with split Laps, plus a countdown ring and done chime. | Ticks only while running |
| **Downloads** | Browser downloads with size and speed, and a peek when they finish. Open the file or its folder. | `ReadDirectoryChangesW` |
| **Clipboard** | Your recent copies: text, links, files and images. Click one to copy it again. | Memory only, skips password managers |
| **Shelf** | Drop files on the notch to park them, then drag them out into any folder or app later. | OLE drag and drop |
| **Dictation** | Hold <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>D</kbd> and speak. The text is typed into the app you were using. | WASAPI capture, Whisper on Groq |
| **Ask AI** | Quick prompt with streamed answers, 5 Clipboard presets (*Summarize*, *Grammar*, *Explain*, *Review*, *Commit*), provider switcher, token/latency badge, and Save to Notes. | OpenRouter, Google Gemini API, or local Ollama / LM Studio |
| **Agents & AI Hub** | Tracks Antigravity turns/tools, Claude Code `history.jsonl` / daemon / hooks + 1-click Hook Installer, Ask AI usage, and a clickable live agent notification feed. | `FindFirstChangeNotificationW`, Claude hooks |
| **Universal Apps** | macOS-style app awareness across IDEs, Browsers, Meetings (Teams/Zoom/Discord/Meet Call pill), and Media; running windows switcher & context quick actions. | `SetWinEventHook`, `EnumWindows` |
| **Quick Controls** | Keep Awake (Caffeine), Mic Mute, Speaker Output Mute, live Volume/Brightness/Mic Gain sliders, Screen Snip, Dark/Light Theme toggle, Task Mgr, and Lock PC. | `SetThreadExecutionState`, `IAudioEndpointVolume`, WMI, Registry |
| **Quick Notes** | Scratchpad and mini to-do list persisted to `%APPDATA%\DynamicNotch\notes.json` with a Home task count tile. | JSON persistence |
| **Weather** | Live temperature and condition on the Home clock card and header indicator pill. | Keyless Open-Meteo (`refresh_mins`) |
| **Notifications** | Unified Action Center & Agent Notification inbox with `All / Agents / System` filters, relative timestamps, Focus Mode toggle, click-to-focus, and per-app mute. | `UserNotificationListener` |
| **Network Speed** | Live Download/Upload throughput, peak speeds, session byte totals, and 28-sample sparklines sampled only while the notch is open. | `GetIfTable2` |
| **Tools / Utilities** | Instant math & unit/base calculator (`125*4.5`, `72 f to c`, `255 to hex`), 16-char password & UUID v4 generators, and Screen Color Eyedropper (`#RRGGBB`). | Pure Rust evaluator, GDI `GetPixel` |
| **Settings** | In-app visual Settings tab for toggles, draggable sliders, Floating Dynamic Island mode, ambient shadow, idle bar style, glow, and theme presets. | Comment-preserving `config::set_value` |
| **Mic & Camera** | A dot whenever an app uses your microphone or camera, and a peek naming it. | Capability consent store |
| **Dev Servers** | Local dev servers on localhost as they start, each with an Open button. | TCP listener table |
| **Lock Keys** | A short peek when Caps Lock, Num Lock or Scroll Lock changes. | Raw keyboard input |
| **Battery** | Level and charging state in the header, with peeks for plugged in, unplugged, low and full. | `WM_POWERBROADCAST` |
| **Volume & Brightness** | Replaces the Windows volume flyout with a notch peek; brightness changes on the built-in display peek too. | `IAudioEndpointVolume`, WMI |
| **Bluetooth** | Connect and disconnect peeks with the device's battery level, plus a low-battery warning. | `DeviceWatcher`, GATT Battery Service |
| **System Stats** | CPU, RAM and GPU load, sampled only while the tile is visible on Home. | `GetSystemTimes`, PDH GPU counters |
| **Claude Code** | Tells you when Claude finishes or needs you. Click the peek to bring its terminal back. | Stop and Notification hooks |

## Quick start for Windows

1. Download the zip for your PC from [Releases](https://github.com/ritheshh-cmyk/DynamicNotch/releases). If no release is available, download the matching artifact from a successful [CI run](https://github.com/ritheshh-cmyk/DynamicNotch/actions/workflows/ci.yml).
   - `windows-x64` for most Intel and AMD PCs
   - `windows-arm64` for Snapdragon and other Windows on ARM PCs
2. Unzip it anywhere and run `dynamic-notch.exe`. There is no installer and no runtime to install.
3. Hover over the notch or press **Ctrl+Alt+N** to open it. Use the gear for settings and right-click the tray icon to enable **Start with Windows**.

Core features work immediately without API keys. Ask AI and dictation require optional keys described below.

The exe isn't code-signed yet, so SmartScreen may warn the first time you run it. Choose **More info → Run anyway**.

**Requirements:** Windows 10 version 1903 or later. Windows 11 is recommended for the frosted glass.

To update, quit the notch from the tray and replace the exe. Your settings live in `%APPDATA%\DynamicNotch` and are kept.

## Hotkeys

| Shortcut | Action |
| --- | --- |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>N</kbd> | Open or close the notch |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Space</kbd> | Ask AI |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>D</kbd> | Dictate: tap to start and stop, or hold to talk |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>T</kbd> | Timer |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>V</kbd> | Clipboard history |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>J</kbd> *(optional)* | Quick Notes & To-Do (`notes` in `[hotkeys]`) |
| Volume keys | Volume peek instead of the Windows flyout |

Open with the toggle shortcut, then press **Ctrl+Tab** or **Ctrl+Shift+Tab** to cycle through enabled pages. **Esc** closes the panel. Hovering over an editor leaves focus in your current application until you click the input.

Global shortcuts can be changed or turned off in `[hotkeys]`. Play/pause and pin have no default bindings.

## Configuration

Open the gear to adjust the notch.

| Tab | What you can change |
| --- | --- |
| Style | Appearance, hover behavior, floating mode, themes and idle shape |
| Motion | Lightweight mode, reduced motion, animation speed and opening the active task |
| Home | Drag widgets to change their priority. The first four available widgets appear alongside music or the clock. Reset restores the default order. |
| Modules | Turn individual features on or off. Settings stays available here. |
| Display | Preview width, scale and horizontal position. Choose Primary, Follow focus or click Display to cycle through screens. Each display number remembers its own offset. |

Lightweight mode skips blur, shadows, glow, animated music bars and GPU sampling. It slows CPU and memory updates to once every two seconds and leaves your style choices intact. Reduce motion makes page changes instant. Both settings are optional.

In Notifications, **×** moves an item to **History**. Use **+** to restore it. Clear removes the items in the current view. Dismissed entries share the existing in-memory history limit and expire when the process closes.

Settings live in `%APPDATA%\DynamicNotch\config.toml`, which is created with comments on first start. Changes apply as soon as you save the file. Open it from the tray with **Edit settings…**.

```toml
[general]
monitor = "primary"        # "primary", "active" (follow the focused window) or 1, 2, ...
expand_on_hover = true
idle_style = "notch"       # "notch", "pill" (slim line when idle) or "hidden"
hide_in_fullscreen = true
smart_expand = true
lightweight = false
home_order = ["timer", "downloads", "notes", "controls", "stats"]

[general.monitor_offsets]
1 = 0
2 = -120                   # horizontal position in DIPs relative to the center

[appearance]
reduced_motion = false
animation_speed = 1.0
blur = true
bounce = 0.3               # 0 = no overshoot ... 1 = very bouncy
accent = "auto"            # from the album art, or "#RRGGBB"
scale = 1.0

[hotkeys]
toggle = "Ctrl+Alt+N"
pin = ""                   # optional, for example "Ctrl+Alt+P"
ai = "Ctrl+Alt+Space"
dictate = "Ctrl+Alt+D"

[modules]
bluetooth = true           # every module can be switched off here

[ai]
model = "google/gemini-3.1-flash-lite"   # any OpenRouter model id
```

Every key is optional. A missing or invalid value falls back to its default, and the [full default config](src/config.rs) documents each option.

## AI and dictation keys

Ask AI and dictation are optional; everything else works without a key. They read their keys from the environment or from a `.env` file, never from `config.toml`:

```ini
# Ask AI: https://openrouter.ai/keys
OPENROUTER_API_KEY=sk-or-...
# Dictation: https://console.groq.com/keys
GROQ_API_KEY=gsk_...
```

Copy `.env.example` from the zip to `.env` and fill in your keys. The notch looks for `.env` in this order:

1. the process environment
2. next to `dynamic-notch.exe`, then up to three parent folders
3. the current working directory
4. `%APPDATA%\DynamicNotch\.env`

## Scripting

Run the exe again while the notch is running and it hands the command to the running notch. Put it at the end of a build, a render or a backup.

```powershell
dynamic-notch notify "Build finished" "All 112 tests passed"
dynamic-notch progress "Rendering" 42          # 0-100, then "done" or "cancel"
dynamic-notch timer 25                          # start a 25 minute timer, 0 resets
dynamic-notch ask "convert 72F to C"            # ask the AI
dynamic-notch expand timer                      # open the notch on a tab
dynamic-notch pin settings                      # keep Settings open for tweaks
dynamic-notch unpin                             # resume automatic closing
dynamic-notch toggle | expand | collapse | ai | reload | quit
```

Run `dynamic-notch --help` for the full list.

## Claude Code hook

Add `dynamic-notch claude` as a `Stop` and `Notification` hook in your Claude Code settings (`~/.claude/settings.json`). The exe needs to be on your `PATH`, or use its full path.

```json
{
  "hooks": {
    "Stop": [{ "hooks": [{ "type": "command", "command": "dynamic-notch claude" }] }],
    "Notification": [{ "hooks": [{ "type": "command", "command": "dynamic-notch claude" }] }]
  }
}
```

It stays quiet while you're looking at the terminal Claude runs in, and peeks when you're not. Clicking the peek brings that terminal to the front. Add `--always` to peek even when the terminal is focused. The hook never starts the notch, so it returns immediately when the notch isn't running.

## Performance

Dynamic Notch uses Direct2D and the Windows compositor. The frame scheduler sleeps between updates. CPU and memory usage depend on the display, driver, enabled modules and foreground activity.

To measure a local release build with Python and `psutil`, quit the running notch and run the following commands. The script uses a temporary profile with weather, clipboard and notifications off. It reports process memory, handles and thread counts during repeated navigation, then measures CPU with Settings pinned and with the panel collapsed.

```powershell
cargo build --release --locked
python tests_e2e/profile_dashboard.py --cycles 20
python tests_e2e/profile_dashboard.py --cycles 20 --lightweight
```

## Privacy

- No telemetry, no accounts, no update checks.
- Clipboard history is kept in memory only and cleared when you quit. Content that password managers mark as sensitive is never read.
- Data leaves your PC only when you use AI or dictation: your prompt goes to OpenRouter, and your recording (plus the optional clean-up pass) goes to Groq.
- API keys are never written to the config or the log.

## Building from source

You need [Rust](https://rustup.rs) (stable) and the MSVC build tools (Visual Studio Build Tools with "Desktop development with C++").

```powershell
git clone https://github.com/eigenes/DynamicNotch.git
cd DynamicNotch
cargo build --release
.\target\release\dynamic-notch.exe
```

Debug builds keep a console window open for log output. To build for the other architecture, add its target first:

```powershell
rustup target add aarch64-pc-windows-msvc   # or x86_64-pc-windows-msvc
cargo build --release --target aarch64-pc-windows-msvc
```

Before opening a pull request, run the same checks as CI:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

### Project layout

```
src/
  main.rs        entry point, single instance, command-line forwarding
  app.rs         notch state machine: modes, peeks, pages, hit testing
  host.rs        Windows.UI.Composition visual tree and backdrop blur
  window.rs      Win32 window plumbing and message loop
  anim.rs        spring animations
  pacer.rs       frame pacing: draw only while something moves
  gfx/           Direct2D / DirectWrite drawing, icons, images
  modules/       one file per module
  sys/           Windows helpers: audio, clipboard, drag and drop, HTTP, speech to text
  config.rs      config.toml, defaults and hot reload
  claude.rs      Claude Code hook bridge
site/            the website, deployed to GitHub Pages
```

### Writing a module

A module implements the `Module` trait in [`src/modules/mod.rs`](src/modules/mod.rs) and is added to `modules::all()`. It runs on the UI thread, gets messages from its own worker threads through the `Bus`, and can contribute any of:

- a live activity in the collapsed notch
- status indicators in the header
- peeks
- a card on the home page
- its own tab

Give it a switch in `[modules]` in [`src/config.rs`](src/config.rs) so it can be turned off.

### Releasing

Add a section for the new version to [CHANGELOG.md](CHANGELOG.md), bump `version` in `Cargo.toml`, then tag and push:

```powershell
git tag v0.2.0
git push origin v0.2.0
```

The [release workflow](.github/workflows/release.yml) builds x64 and ARM64 zips, writes checksums and publishes the release with the changelog section as notes.

## Troubleshooting

- **The notch doesn't appear.** It hides while a fullscreen app is in front, and with `idle_style = "hidden"` it only shows on activity. Check the tray menu: **Hide notch** may be on.
- **Ask AI or dictation says the key is missing.** Put the key in a `.env` file in one of the [places listed above](#ai-and-dictation-keys) and try again. The file is read on every request, so no restart is needed.
- **Something else.** The log is at `%APPDATA%\DynamicNotch\notch.log`. Please attach the relevant lines when you [open an issue](https://github.com/eigenes/DynamicNotch/issues/new/choose), and check them for anything private first.

## License

[MIT](LICENSE)
