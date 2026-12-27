# Changelog

All notable changes to Dynamic Notch are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.7.0]

- Added Smart Desktop under Settings > More with temporary snooze, configurable daily quiet hours and an optional quiet rule during microphone or camera use.
- Added per-app preview privacy using foreground window events. Private apps hide activity previews and detached windows without changing manual Presentation mode.
- Tightened process matching for the optional music spectrum.

## [0.6.0]

- Lyrics follow playback speed and track changes, wake at the next cue and support click-to-seek, timing adjustments and artist-specific LRC files.
- Swipe the cover to skip tracks, star favorites locally, browse recent tracks and see progress in the compact notch.
- Added an optional three-band waveform for supported Windows players, a direct EQ shortcut and a fix for detached player input. Lightweight modes skip frequency analysis.

## [0.5.0]

- Added five adjustable Liquid Glass finishes and individual switches for adaptive contrast, curved edges and magnetic controls.
- Kept the backdrop active when notifications open into a page. The tab row stays in place as the new content appears.
- Fixed clipped windows after Adaptive switches back from the small hidden surface to live glass.
- Delayed font initialization until the first text draw and reduced the parked surface to the activation strip plus its configured offset.

## [0.4.0]

- Added Lite, Adaptive and Premium glass profiles, live appearance controls and a spring preview under Settings > Style.
- Adaptive releases blur at rest and can return to software rendering when fully hidden. Power saving reduces live effects without changing the saved profile.
- Fixed the moving double edge and clipped controls when opening, closing or rapidly reversing the island. The rim, tint and backdrop now follow the same visible bounds.

- Added a Surface selector to Style and the tray menu. Solid, Frosted and Liquid Glass work across the main island and the detached player. Liquid Glass adds a clearer live desktop rim, pointer highlights and a lightweight fallback.
- Redesigned the compact, expanded and detached music player with cover-derived colors, live desktop blur on supported systems, smooth transitions and a draggable waveform.
- Added system volume and mute to the player. The waveform uses the active application's peak meter when available. Lightweight mode keeps a static wave and updates playback time once a second.

## [0.3.0]

- Added detachable Music, Timer and Notes windows, gradient themes and wallpaper accents.
- Added audio output selection, volume and mute per audio session, driver bass and treble presets, and optional synchronized lyrics lookup.
- Added developer drafts for review, tests and refactoring plus an explicit clipboard fallback for inaccessible selections.
- Added radio controls, battery health, optional hardware temperature readings and a Game Bar recording shortcut.
- Added a smaller software rendering path for Lightweight and Ultra-light modes, hidden-state suspension and a module activity view.
- Added verified installer downloads. Automatic installation requires opt-in and a matching trusted signing certificate.

## [0.2.0]

- Added a welcome panel, settings backup and restore, shortcut editor, diagnostics, update notifications and per-user Windows setup packages.
- Added Ultra-light mode and a resource dashboard. Deferred graphics and device work, shared background jobs and reduced hidden and idle activity.
- Added layout presets, movable pinned panels, presentation mode, a local prompt library, developer drafts and selection questions.
- Added synchronized local lyrics, recent tracks, a music pause timer and a Devices panel with Windows tools, storage, connectivity and scheduled power actions.

## [0.1.0] - 2026-10-08

The first public release.

### Notch

- A MacBook-style notch at the top of the screen that rests, shows live activities, peeks on events and opens into a frosted-glass panel.
- Spring animations, hover lean, fast collapse when the mouse leaves.
- Hides automatically for fullscreen games, videos and presentations.
- Idle styles: always-visible notch, slim pill, or hidden until something happens.
- Primary monitor, a fixed monitor, or follow the active window.
- Per-monitor DPI aware; renders with Direct2D on a composition swap chain and draws nothing while idle.

### Modules

- **Media**: artwork, title and controls for anything using the Windows media controls, with a compositor-driven visualizer tinted from the album art.
- **Timer**: timers and a stopwatch with a countdown ring in the notch and a chime when done.
- **Downloads**: browser downloads with size and speed, and a peek when they finish.
- **Clipboard**: in-memory history of text, links, files and images; content flagged by password managers is skipped.
- **Shelf**: drop files on the notch to park them, drag them out later.
- **Dictation**: hold or tap `Ctrl+Alt+D`, speak, and the text is pasted into the app you were using (Whisper on Groq, with an optional clean-up pass).
- **Ask AI**: a quick prompt on `Ctrl+Alt+Space` with streamed answers and follow-ups, through any OpenRouter model.
- **Mic and camera**: an indicator and a peek naming the app whenever the microphone or camera is in use.
- **Ports**: local dev servers as they start listening, each with an Open button.
- **Lock keys**: peeks for Caps Lock, Num Lock and Scroll Lock.
- **Battery**: level and charging state, with peeks for plugged in, unplugged, low and full.
- **Volume and brightness**: the notch replaces the Windows volume flyout; brightness changes on the built-in display peek too.
- **Bluetooth**: connect and disconnect peeks with the device's battery level, and a low-battery warning.
- **System stats**: CPU, RAM and GPU load on the home page, sampled only while the notch is open.

### Integrations

- Command-line API: `notify`, `progress`, `timer`, `ask`, `toggle`, `expand`, `collapse`, `ai`, `reload` and `quit` are forwarded to the running notch.
- Claude Code hook bridge: `dynamic-notch claude` peeks when Claude finishes or needs you and brings its terminal back on click.
- Tray icon with modules, monitor, display options and autostart.
- `%APPDATA%\DynamicNotch\config.toml` with hot reload; API keys are read only from the environment or a git-ignored `.env`.

[Unreleased]: https://github.com/ritheshh-cmyk/DynamicNotch/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/ritheshh-cmyk/DynamicNotch/releases/tag/v0.1.0
