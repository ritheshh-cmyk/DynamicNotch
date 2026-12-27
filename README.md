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

Use Settings or the tray menu to turn individual modules on and off. The app shares background workers and defers optional work until needed.

| Module | What it does | Built on |
| --- | --- | --- |
| **Media** | Compact track display, full player and floating Music window with album colors, transport controls, seek, lyrics and volume. The Home card and player switcher share the same session. | System Media Transport Controls |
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

1. Choose a build from [Releases](https://github.com/ritheshh-cmyk/DynamicNotch/releases). Most Intel and AMD PCs use **x64**. Snapdragon PCs use **ARM64**.
2. For version 0.2.0 and later, run `DynamicNotch-Setup-x64.exe` or `DynamicNotch-Setup-arm64.exe` for a per-user installation. For a portable installation, extract the matching zip and run `dynamic-notch.exe`. Earlier releases may only include a zip.
3. On first launch, choose your layout, startup preference and lightweight mode. You can return to this screen under **Settings > More > Welcome**. Hover over the notch or press **Ctrl+Alt+N** to open it.

Windows may warn about unsigned builds. Check the package hash with `Get-FileHash .\DynamicNotch-Setup-x64.exe -Algorithm SHA256` against the release checksums. Core features work without API keys.

Windows 10 version 1903 or later is required. Windows 11 is recommended for frosted glass.

To update, quit the notch from the tray and run the new installer or replace the portable exe. To uninstall, use **Windows Settings > Apps > Installed apps**. Portable users can turn off Start with Windows, quit and remove the extracted folder. Both methods keep your profile in `%APPDATA%\DynamicNotch`.

## Using version 0.7.0

### Set up your workspace

- **Settings > More** opens independent Music, Timer and Notes windows. Drag the title bars to move them, then use the same button or the window’s close button to dismiss one. The three windows share the main app’s data and message loop.
- **Navigation** lets you choose a preset and order up to six shortcuts. Pin a page, then hold **Alt** and drag to reposition the panel. Unpin to dock it again.
- **Appearance** offers shapes, a border, accent colors, gradients, day and night themes and a wallpaper accent. The wallpaper option samples the cached Windows wallpaper locally. A fixed gradient takes precedence over the wallpaper tint. Liquid Glass also supports opacity adjustments with software rendering.
- **Presentation mode** hides activity previews, peeks and detached windows. You can still open individual pages. Enable gestures to control volume with the wheel, cycle activities with Shift + wheel or toggle playback with a middle click.

### Smart Desktop

Open **Settings > More > Smart Desktop**. These rules affect DynamicNotch only. The defaults keep automatic rules off.

- **Snooze** pauses routine banners for 15, 30 or 60 minutes. **Resume** ends that snooze. Restarting the app clears it. Focus mode and scheduled hours remain independent.
- **Daily quiet hours** uses local time. Choose the start and end hours with **−** and **+**. The default window runs from 22:00 through 06:59 when enabled. The Devices shortcut uses the same schedule.
- **Quiet while mic or camera is in use** uses the existing Windows privacy indicator. It needs the Privacy module and is unavailable in Ultra-light mode. Urgent alerts such as timers and privacy warnings bypass quiet hours and snooze.
- **Private apps** hides activity previews, banners, Home cards and floating windows while a listed program is in front. Switch to a program, return to the notch and click **Add app**. Up to 32 executable names can be saved. All windows with the same executable name share the rule. Individual pages you open or pin can still show content. Manual Presentation mode stays on until you turn it off.

### Changing the glass

Open **Settings > Style > Surface** or right-click the island and choose **Surface**. Changes apply immediately and persist across restarts. Color themes are independent of the surface.

- **Solid** turns off desktop blur.
- **Frosted** keeps the original soft background blur.
- **Liquid Glass** shows more of the live desktop through the notch, expanded pages and detached music window. A clearer, more saturated band of the live background follows the curved edge. The effect does not warp desktop pixels. The highlight follows the pointer unless Reduce motion is on. Windows without the edge effect retain the tint and reflections.

Open **Settings > Style > Glass settings**. Selecting a profile activates Liquid Glass. Drag the sliders to preview blur radius, opacity, reflections and spring bounce. Release to save. A small island in the header previews the bounce. **Follow pointer** controls the reflected light independently of button movement.

The five finishes set blur, opacity and reflections together. Pick **Crystal** for the balanced look, **Frost** for softer detail, **Smoky** for a dark tint, **Obsidian** for higher opacity, or **Transparent** for the clearest live background. The sliders stay editable. Finishes leave the power profile and motion controls alone.

Under **Glass settings > Effects**, turn individual effects on or off.

- **Adaptive contrast** softens bright pixels in the live background through a compositor color curve. The app never reads the background pixels.
- **Curved edge** exposes a clearer band of the desktop. Moving the pointer shifts the inner edge of the blur. This approximates depth without optical distortion.
- With **Magnetic controls** enabled, buttons move slightly toward the pointer. The clickable area stays fixed. Reduce motion pauses this movement and the moving reflections.

| Profile | When open | When collapsed |
| --- | --- | --- |
| Lite | Software tint and static reflections | No Direct3D device |
| Adaptive | Live blur on expanded pages, previews and the detached music player | Releases the blur. A fully hidden island releases its GPU device after three quiet seconds if the music window is closed. |
| Premium | Live blur with pointer lighting | Keeps live blur on visible compact islands |

By default, Liquid Glass uses Adaptive, or Lite if Lightweight or Ultra-light is enabled. Choosing a profile explicitly overrides that rendering preference for Liquid Glass only. The module selection stays the same. With power saving enabled, unplugging switches Premium to Adaptive. Windows energy saver or a battery at 20% or below while unplugged pauses live blur. The selected profile returns automatically when power conditions allow.

Windows provides the backdrop without taking screenshots. If filtering is unavailable, the panel uses a darker tint for legibility. **Reduce motion** pauses the spring preview and moving reflections.

### Music and devices

- **Music** picks colors from the cover. Swipe left on the cover for the next track or right for the previous track. Drag the wave to seek when the player supports it. The compact notch shows progress along its lower edge. Click the speaker to mute Windows output, or drag the slider for system volume.
- Click the star in either player to save a title and artist on this PC. Open **… > Recent > Favorites** to review or unstar them. The last 12 tracks stay in memory for this session. Only favorites are written to `%APPDATA%\DynamicNotch\saved-tracks.json` (up to 100). This list is separate from your streaming account.
- Open **Music > … > Music window** to detach the player. Drag the top handle to move it. The music note brings the main player forward. The **…** menu also contains session switching, history, sleep, Ask AI, Copy track, Output and Mixer.
- **… > Waveform > Enable spectrum** lets the seek bar respond to bass, midrange and treble. This optional mode uses [Windows process loopback](https://learn.microsoft.com/en-us/windows/win32/api/audioclientactivationparams/ns-audioclientactivationparams-audioclient_process_loopback_params) for a single matched player process and its children, which can include other tabs. Samples are processed locally in memory while playing in a visible player. The analyzer never opens the microphone, saves samples or sends audio. If unavailable, the player uses the app's peak level or elapsed time. Lightweight mode, reduced motion and disabling the visualizer keep the wave still.
- The player keeps the cover colors when you [change the glass](#changing-the-glass).
- **Output** lists active playback devices. **Mixer** controls volume and mute for individual Windows audio sessions. Choose **Refresh** after starting another player. **EQ** has Flat, Warm, Voice and Bright presets on devices with both bass and treble controls. Drivers without these controls can use the Windows sound settings link.
- **Lyrics** follows the current track. Put a UTF-8 file such as `track-My Artist - My Song.lrc` or `track-My Song.lrc` in the lyrics folder. Artist-specific files take priority. Each line starts with a timestamp such as `[00:12.50]First line`. Click **Reload** after editing. Click a timed line to seek in supported players. Use **−** and **+** to delay or advance cues by 0.25 seconds and click the number to reset. These adjustments last until you close or reload the lyrics or change tracks. To keep an adjustment, add an LRC tag such as `[offset:+250]`.
- If no timed local lyrics are found, **Search LRCLIB** sends the track title and artist to [LRCLIB](https://lrclib.net/docs) to look for a synchronized match. This only runs when clicked.
- **Controls > Devices** shows storage, battery capacity and connectivity. Wi-Fi and Bluetooth can switch radios when Windows allows it. **Battery report** generates a local Windows report. **Temperature** looks for an existing LibreHardwareMonitor or OpenHardwareMonitor sensor provider. An ACPI thermal zone is shown separately when available. The app installs no monitoring driver.
- **Record > Start / stop** sends the Game Bar shortcut for the active app. Use the [Windows recording indicator](https://support.microsoft.com/en-us/accessibility/windows/use-a-screen-reader-to-record-your-screen-with-xbox-game-bar) to confirm capture. Recording depends on Game Bar and the target app. Sleep and shutdown timers require confirmation and can be canceled on the same page.

### Ask AI

Use **Library** to save up to 30 prompts. **Code** can prepare a debugging, review, test or refactoring question from your draft, or from clipboard text when the draft is empty. Review the draft before sending it. The separate one-click clipboard presets send their request immediately.

In **Settings > More > Shortcuts**, assign a key combination such as `Ctrl+Alt+Q` to Selection and press Enter. Highlight text in another app and press that shortcut to draft a question. If the app does not expose accessible text, copy the selection and choose **Use copied text**. Save an empty shortcut to disable it.

### Maintenance

- **Performance** updates CPU, working set and private memory every two seconds while visible. **Module activity** shows callback counts and time spent on the UI thread. Background work is excluded. Ultra-light keeps music, timers, notes, tools, battery and Settings, and pauses automatic update checks.
- **Backup & reset** exports `settings-export.toml` and saves `settings-previous.toml` before an import or reset. Only import trusted files. They can change provider endpoints and startup behavior. Back up notes, prompts and credentials separately. **Diagnostics** can reload settings and open the log and config.
- **Updates** checks the project’s GitHub releases manually or once a day when enabled. Download verification uses the installer digest, product and version. Automatic installation on exit is opt-in and requires a trusted installation and installer signed with the same certificate. This unsigned build requires manual installation.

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
| Style | Solid, Frosted or Liquid Glass, hover behavior, floating mode, themes and idle shape |
| Motion | Lightweight mode, reduced motion, animation speed and opening the active task |
| Home | Drag widgets to change their priority. The first four available widgets appear alongside music or the clock. Reset restores the default order. |
| Modules | Turn individual features on or off. Settings stays available here. |
| More | Smart Desktop, Performance, Appearance, Navigation, Shortcuts, Backup & reset, Diagnostics, Updates and Welcome |
| Display | Preview width, scale and horizontal position. Choose Primary, Follow focus or click Display to cycle through screens. Each display number remembers its own offset. |

Lightweight mode skips shadows, glow, animated music bars and GPU sampling. Live blur stays off unless you explicitly choose Adaptive or Premium for Liquid Glass. It slows CPU and memory updates to once every two seconds and leaves your style choices intact. Reduce motion makes page changes instant. Both settings are optional.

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
dynamic-notch widget media                      # toggle a Music window, also timer or notes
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

Standard mode uses Direct2D and Windows Composition. Lite uses a small software surface that shrinks on collapse. Adaptive starts with software when the idle style is Hidden and allocates GPU resources on demand. The frame scheduler sleeps between updates. CPU and memory usage depend on the display, driver, enabled modules and foreground activity.

To measure a local release build with Python and `psutil`, quit the running notch and run the following commands. The script uses a temporary profile with weather, clipboard and notifications off. It reports process memory, handles and thread counts during repeated navigation, then measures CPU with Settings pinned and with the panel collapsed.

```powershell
cargo build --release --locked
python tests_e2e/profile_dashboard.py --cycles 20
python tests_e2e/profile_dashboard.py --cycles 20 --lightweight
python tests_e2e/profile_dashboard.py --cycles 20 --ultra-light
```

## Privacy

- No telemetry. Update checks contact GitHub when requested or enabled.
- Clipboard history is kept in memory only and cleared when you quit. Content that password managers mark as sensitive is never read.
- AI and dictation send submitted content to your configured provider. Weather requests use your configured location. Saved library prompts are stored locally in plain text in `prompts.json`.
- API keys are never written to the config or the log.

## Building from source

You need [Rust](https://rustup.rs) (stable) and the MSVC build tools (Visual Studio Build Tools with "Desktop development with C++").

```powershell
git clone https://github.com/ritheshh-cmyk/DynamicNotch.git
cd DynamicNotch
cargo build --release
.\target\release\dynamic-notch.exe
```

Debug builds keep a console window open for log output. To build for the other architecture, add its target first:

```powershell
rustup target add aarch64-pc-windows-msvc   # or x86_64-pc-windows-msvc
cargo build --release --target aarch64-pc-windows-msvc
```

For release packages, install Inno Setup 6 and use PowerShell. ARM64 builds require the matching MSVC libraries. Set `NOTCH_CERT_SHA1` to the thumbprint of a valid code-signing certificate in your current user store to sign the app, installer and uninstaller with the Windows SDK SignTool. Without a certificate the script warns and builds unsigned packages.

```powershell
.\scripts\package.ps1 -Architecture x64 -Installer
.\scripts\package.ps1 -Architecture arm64 -Executable target/aarch64-pc-windows-msvc/release/dynamic-notch.exe -Installer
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
  host.rs        switches between software rendering and Windows Composition
  host/          lightweight layered window surface
  widgets.rs     detachable windows for music, notes and timers
  window.rs      Win32 window plumbing and message loop
  anim.rs        spring animations
  pacer.rs       frame pacing: draw only while something moves
  gfx/           Direct2D / DirectWrite drawing, icons, images
  modules/       app features and their on-demand helpers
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

Add a section for the new version to [CHANGELOG.md](CHANGELOG.md), bump `version` in `Cargo.toml`, then push the tag to your release remote. These commands assume that remote is named `personal`.

```powershell
git tag v0.7.0
git push personal v0.7.0
```

The [release workflow](.github/workflows/release.yml) builds x64 and ARM64 installers and portable zips, writes checksums and publishes the release with the changelog section as notes.

## Troubleshooting

- **The notch doesn't appear.** It hides while a fullscreen app is in front, and with `idle_style = "hidden"` it only shows on activity. Check the tray menu: **Hide notch** may be on.
- **Ask AI or dictation says the key is missing.** Put the key in a `.env` file in one of the [places listed above](#ai-and-dictation-keys) and try again. The file is read on every request, so no restart is needed.
- **Something else.** The log is at `%APPDATA%\DynamicNotch\notch.log`. Please attach the relevant lines when you [open an issue](https://github.com/ritheshh-cmyk/DynamicNotch/issues/new), and check them for anything private first.

## License

[MIT](LICENSE)
