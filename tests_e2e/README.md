# DynamicNotch Opaque-Box E2E Test Suite (`tests_e2e/`)

Requirement-driven, opaque-box end-to-end test infrastructure and Tiers 1–4 suite (120 tests) for **DynamicNotch** using **Python 3.14 stdlib only** (`unittest`, `tomllib`, `http.server`, `ctypes`) with zero external `pip` dependencies.

## Layout

- `contracts.py` — Centralized opaque-box contracts (`F0`–`F9` metadata, CLI/IPC verbs, `leak_page` IDs, config defaults/clamps, `.env` keys, OpenRouter/Gemini/Open-Meteo schemas, wave capability markers).
- `harness.py` — Binary resolution, Win32 mutex/window pre-flight guard, Win32 Job Object supervisor (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), PID-verified `WM_COPYDATA` (`0x4E4F5443`), isolated `APPDATA`/`.env` sandboxing, local `127.0.0.1:0` HTTP mock servers, and Win32/OS state oracles.
- `runner.py` — `unittest`-based CLI runner with wave/tier/feature gating, `--self-check`, `--list`, and JSON reporting.
- `run_e2e.ps1` — PowerShell wrapper invoking Python 3.14 on `runner.py`.
- `test_tier1_features.py` — Tier 1 Feature Coverage (`F0-T1-01`..`F9-T1-05`, 50 tests).
- `test_tier2_boundaries.py` — Tier 2 Boundary & Negative Coverage (`F0-T2-01`..`F9-T2-05`, 50 tests).
- `test_tier3_combinations.py` — Tier 3 Pairwise Cross-Feature Coverage (`T3-01`..`T3-12`, 12 tests).
- `test_tier4_scenarios.py` — Tier 4 Real-World Application Scenarios (`T4-01`..`T4-08`, 8 tests).

## Usage

```powershell
# Self-check (harness, Job Object, Win32 probes, 127.0.0.1 mock servers, 120-test inventory)
powershell -ExecutionPolicy Bypass -File tests_e2e\run_e2e.ps1 --self-check

# List all 120 tests
C:\Users\rithesh\AppData\Local\Programs\Python\Python314\python.exe tests_e2e\runner.py --list

# Run against baseline prebuilt binary (skips Waves A/B/C & live-spawn tests if desktop instance active)
C:\Users\rithesh\AppData\Local\Programs\Python\Python314\python.exe tests_e2e\runner.py --allow-prebuilt --waves auto

# Strict M5 acceptance run (isolated desktop with no live instance, all waves required)
C:\Users\rithesh\AppData\Local\Programs\Python\Python314\python.exe tests_e2e\runner.py --require-waves core,A,B,C --require-live --json-out tests_e2e_report.json
```

## CLI Flags & Environment Variables

| CLI Flag | Env Variable | Behavior |
|---|---|---|
| `--exe <path>` | `DN_E2E_EXE` | Explicit path to `dynamic-notch.exe` (default searches `target\release\` then `target\debug\`). |
| `--allow-prebuilt` | `DN_E2E_ALLOW_PREBUILT=1` | Allow fallback to `target\prebuilt\app\dynamic-notch-v0.1.0-windows-x64\dynamic-notch.exe`. |
| `--require-live` | `DN_E2E_REQUIRE_LIVE=1` | Fail instead of skipping if `Local\DynamicNotch.SingleInstance` or `DynamicNotch.Window` is held by another process. |
| `--include-interactive` | `DN_E2E_INTERACTIVE=1` | Include `@interactive_only` tests requiring an interactive desktop session. |
| `--waves auto\|core,A,B,C` | `DN_E2E_WAVES` | Filter/gate waves (`auto` probes binary capabilities). |
| `--require-waves core,A,B,C` | — | Fail if any specified wave is missing from the probed binary. |
| `--tier 1\|2\|3\|4\|all` | — | Run specific tier(s). |
| `--feature F0..F9` | — | Run specific feature(s). |

## Desktop Safety Guard

Before spawning any test GUI instance or sending `WM_COPYDATA`, `harness.py` probes `OpenMutexW("Local\\DynamicNotch.SingleInstance")` and `FindWindowW("DynamicNotch.Window", None)`. If a live desktop session owns the mutex, live-spawn tests raise `unittest.SkipTest` unless `--require-live` is set, preventing accidental disruption of the user's running notch.

## Isolated smoke tests with a running desktop notch

Use a current release build with Python 3.14. These three suites target a separate window class and mutex. The test process skips global shortcut registration, raw input, clipboard listening and changes to startup. The harness checks the binary for support before launching. Use a separate PowerShell session for these tests and keep the normal live-instance guard for the other suites.

```powershell
$env:DN_E2E_EXE = (Resolve-Path .\target\release\dynamic-notch.exe).Path
$env:DN_E2E_SIDECAR = '1'
python -m unittest discover -s tests_e2e -p test_pin.py -v
python -m unittest discover -s tests_e2e -p test_setup.py -v
python -m unittest discover -s tests_e2e -p test_release.py -v
```

To measure resource usage, install `psutil` in your test environment and keep the same environment variables. Each cycle opens five pages. The optional final sample gives temporary workers time to exit. Compare like-for-like runs on the same PC with the same display scale.

```powershell
python tests_e2e/profile_dashboard.py --lightweight --cycles 20 --delay 0.26 --settle 60
python tests_e2e/profile_dashboard.py --ultra-light --cycles 20 --delay 0.26 --settle 60
```
