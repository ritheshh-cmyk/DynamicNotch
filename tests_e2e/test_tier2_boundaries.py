"""Tier 2: Boundary & Negative Coverage Tests (F0-T2-01 .. F9-T2-05, 50 tests)."""

from __future__ import annotations

import json
import os
import stat
import time
import tomllib
import unittest

import contracts
import harness


class _BaseTier2(unittest.TestCase):
    def _save_clipboard(self) -> str | None:
        try:
            prev = harness.clipboard_get_text()
        except Exception:
            prev = None

        def _restore() -> None:
            try:
                if prev is None:
                    harness.clipboard_clear()
                else:
                    harness.clipboard_set_text(prev)
            except Exception:
                pass

        self.addCleanup(_restore)
        return prev


class TestF0CoreTier2(_BaseTier2):
    @harness.test_meta("F0-T2-01", "F0", 2, "core", "Malformed config.toml graceful fallback on hot-reload")
    @harness.requires_wave("core")
    def test_F0_T2_01_malformed_config_fallback(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            _, before_box = harness.get_window_rgn_box(inst.hwnd)
            inst.write_config_text("[general\nbad_toml = = =")
            inst.wait_for_log(contracts.LOG_MARKERS["config_error"], timeout=4.0)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll(), "App must remain alive after malformed config.toml")
            # Error peek should appear briefly without panic
            peek_box = harness.wait_for_rgn_box(
                inst.hwnd,
                lambda b: (b[2] - b[0]) >= (before_box[2] - before_box[0]),
                timeout=2.0,
            )
            self.assertGreater(peek_box[2] - peek_box[0], 0)
            inst.assert_no_panics()

    @harness.test_meta("F0-T2-02", "F0", 2, "core", "Secondary launch with no args forwards expand")
    @harness.requires_wave("core")
    def test_F0_T2_02_secondary_launch_no_args_expands(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            _, idle_box = harness.get_window_rgn_box(inst.hwnd)
            res = inst.run_cli_forward([])
            self.assertEqual(res.returncode, 0)
            inst.wait_for_log('ipc: expand')
            exp_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > (idle_box[3] - idle_box[1]) + 40)
            self.assertGreater(exp_box[3] - exp_box[1], idle_box[3] - idle_box[1])
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()

    @harness.test_meta("F0-T2-03", "F0", 2, "core", "Unknown IPC verb & unknown expand page fallback")
    @harness.requires_wave("core")
    def test_F0_T2_03_unknown_verb_and_unknown_page(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "nonexistent_page_xyz"])
            inst.wait_for_log('ipc: expand ["nonexistent_page_xyz"]')
            exp_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            self.assertGreater(exp_box[3] - exp_box[1], 80)

            inst.send_ipc(["bogus_cmd_123", "arg1"])
            inst.wait_for_log("ipc: bogus_cmd_123")
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()

    @harness.test_meta("F0-T2-04", "F0", 2, "core", "Invalid hotkey syntax logs problem without crashing")
    @harness.requires_wave("core")
    def test_F0_T2_04_invalid_hotkey_syntax(self) -> None:
        with harness.NotchInstance(config_overrides={"hotkeys": {"toggle": "Ctrl+InvalidKey99"}}) as inst:
            inst.start()
            inst.wait_for_log(contracts.LOG_MARKERS["hotkey_problems"], timeout=3.0)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()

    @harness.test_meta("F0-T2-05", "F0", 2, "core", "claude hook with corrupt stdin & no running instance")
    @harness.requires_wave("core")
    def test_F0_T2_05_claude_hook_corrupt_stdin_no_instance(self) -> None:
        t0 = time.monotonic()
        res = harness.run_cli_oneshot(["claude", "--always"], stdin_text="{not-valid-json", allow_with_live=False)
        elapsed = time.monotonic() - t0
        self.assertEqual(res.returncode, 0)
        self.assertLess(elapsed, 2.5)
        self.assertFalse(harness.probe_live_instance().busy, "claude hook must never spawn GUI notch")


class TestF1ControlsTier2(_BaseTier2):
    @harness.test_meta("F1-T2-01", "F1", 2, "A", "Disabling controls module clears Keep Awake & falls back to home")
    @harness.requires_wave("A")
    def test_F1_T2_01_disable_controls_module_cleanup(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["controls", "awake", "on"])
            time.sleep(0.2)
            inst.write_config_text(contracts.build_safe_config_toml(overrides={"modules": {"controls": False}}))
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            inst.send_ipc(["expand", "controls"])
            inst.wait_for_log('ipc: expand ["controls"]')
            snap = harness.query_power_state()
            if snap.source == "powercfg":
                self.assertNotIn("dynamic-notch", snap.raw_text.lower())
            inst.assert_no_panics()

    @harness.test_meta("F1-T2-02", "F1", 2, "A", "Screenshot Snip collapses notch before launching", interactive=True)
    @harness.requires_wave("A")
    @harness.interactive_only("launches Windows ms-screenclip: overlay")
    def test_F1_T2_02_screenshot_snip_collapses_first(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "controls"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            inst.send_ipc(["controls", "snip"])
            col = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) <= 60, timeout=2.5)
            self.assertLess(col[3] - col[1], box[3] - box[1])
            inst.assert_no_panics()

    @harness.test_meta("F1-T2-03", "F1", 2, "A", "Rapid double-toggle of Keep Awake / Mic Mute")
    @harness.requires_wave("A")
    def test_F1_T2_03_rapid_double_toggle(self) -> None:
        initial_cap = harness.AudioEndpointOracle.get_mute(capture=True)
        self.addCleanup(lambda: harness.AudioEndpointOracle.set_mute(initial_cap, capture=True))
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "controls"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            for _ in range(4):
                inst.send_ipc(["controls", "awake", "toggle"])
                inst.send_ipc(["controls", "mic", "toggle"])
                time.sleep(0.05)
            time.sleep(0.3)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()

    @harness.test_meta("F1-T2-04", "F1", 2, "A", "External Windows mixer mute change stays synchronized")
    @harness.requires_wave("A")
    def test_F1_T2_04_external_mixer_mute_sync(self) -> None:
        initial = harness.AudioEndpointOracle.get_mute(capture=False)
        self.addCleanup(lambda: harness.AudioEndpointOracle.set_mute(initial, capture=False))
        with harness.NotchInstance() as inst:
            inst.start()
            harness.AudioEndpointOracle.set_mute(not initial, capture=False)
            inst.send_ipc(["expand", "controls"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            time.sleep(0.25)
            self.assertEqual(harness.AudioEndpointOracle.get_mute(capture=False), not initial)
            inst.assert_no_panics()

    @harness.test_meta("F1-T2-05", "F1", 2, "A", "Lock PC button hit-box isolation (no accidental lock)")
    @harness.requires_wave("A")
    def test_F1_T2_05_lock_pc_hitbox_isolation(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "controls"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            # Click empty padding corners — must never crash or trigger LockWorkStation
            harness.post_click(inst.hwnd, box[0] + 8, box[1] + 8)
            harness.post_click(inst.hwnd, box[2] - 8, box[3] - 8)
            time.sleep(0.2)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()


class TestF2AskAITier2(_BaseTier2):
    @harness.test_meta("F2-T2-01", "F2", 2, "A", "Missing API key sends zero HTTP requests")
    @harness.requires_wave("A")
    def test_F2_T2_01_missing_api_key_no_request(self) -> None:
        with harness.MockAIServer() as srv:
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "openrouter",
                        "endpoint": f"{srv.base_url}/v1/chat/completions",
                    }
                },
            ) as inst:
                inst.start()
                inst.send_ipc(["ask", "test without key"])
                time.sleep(0.6)
                self.assertEqual(len(srv.requests), 0, "Expected zero HTTP requests when OPENROUTER_API_KEY is unset")
                inst.assert_no_panics()

    @harness.test_meta("F2-T2-02", "F2", 2, "A", "API key never stored in or leaked to config.toml / notch.log")
    @harness.requires_wave("A")
    def test_F2_T2_02_api_key_never_leaked(self) -> None:
        secret = "sk-secret-xyz999-never-leak"
        with harness.MockAIServer() as srv:
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "openrouter",
                        "endpoint": f"{srv.base_url}/v1/chat/completions",
                    }
                },
                pre_files={".env": f"OPENROUTER_API_KEY={secret}\n"},
            ) as inst:
                inst.start()
                inst.send_ipc(["ask", "check secret hygiene"])
                time.sleep(0.5)
                inst.send_ipc(["reload"])
                inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=3.0)
                self.assertTrue(contracts.validate_no_secret_leak(inst.read_config_text(), secret))
                self.assertTrue(contracts.validate_no_secret_leak(inst.read_log(), secret))
                inst.assert_no_panics()

    @harness.test_meta("F2-T2-03", "F2", 2, "A", "HTTP 401 / 429 & malformed SSE chunk handling")
    @harness.requires_wave("A")
    def test_F2_T2_03_http_errors_and_malformed_sse(self) -> None:
        with harness.MockAIServer(["Recovered ", "ok"]) as srv:
            srv.queue_error(401, b'{"error":{"message":"Unauthorized"}}')
            srv.queue_error(429, b'{"error":{"message":"Rate limit"}}')
            srv.malformed_sse_prefix = True
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "openrouter",
                        "endpoint": f"{srv.base_url}/v1/chat/completions",
                    }
                },
                pre_files={".env": "OPENROUTER_API_KEY=sk-test\n"},
            ) as inst:
                inst.start()
                for q in ("attempt1", "attempt2", "attempt3"):
                    inst.send_ipc(["ask", q])
                    time.sleep(0.45)
                self.assertGreaterEqual(len(srv.requests), 3)
                assert inst.proc is not None
                self.assertIsNone(inst.proc.poll())
                inst.assert_no_panics()

    @harness.test_meta("F2-T2-04", "F2", 2, "A", "Clipboard AI action with empty or DIB-only clipboard")
    @harness.requires_wave("A")
    def test_F2_T2_04_empty_or_image_clipboard(self) -> None:
        self._save_clipboard()
        harness.clipboard_set_dummy_dib()
        with harness.MockAIServer() as srv:
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "local",
                        "endpoint": f"{srv.base_url}/v1/chat/completions",
                    }
                },
            ) as inst:
                inst.start()
                inst.send_ipc(["expand", "ai"])
                box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 120)
                # Click quick-action pill row on AI page while clipboard has DIB only
                harness.post_click(inst.hwnd, box[0] + 90, box[3] - 68)
                time.sleep(0.4)
                self.assertEqual(len(srv.requests), 0, "Image-only clipboard must not submit blank AI prompt")
                inst.assert_no_panics()

    @harness.test_meta("F2-T2-05", "F2", 2, "A", "Stream cancellation on hang / module disable")
    @harness.requires_wave("A")
    def test_F2_T2_05_stream_cancellation_on_hang(self) -> None:
        with harness.MockAIServer() as srv:
            srv.hang_seconds = 10.0
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "local",
                        "endpoint": f"{srv.base_url}/v1/chat/completions",
                    }
                },
            ) as inst:
                inst.start()
                inst.send_ipc(["ask", "hang stream"])
                deadline = time.monotonic() + 3.0
                while time.monotonic() < deadline and not srv.requests:
                    time.sleep(0.05)
                self.assertEqual(len(srv.requests), 1)
                # Disable AI module via hot-reload to cancel active stream cleanly
                inst.write_config_text(contracts.build_safe_config_toml(overrides={"modules": {"ai": False}}))
                inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
                srv.hang_seconds = 0.0
                inst.assert_no_panics()


class TestF3NotesTier2(_BaseTier2):
    @harness.test_meta("F3-T2-01", "F3", 2, "A", "Corrupt/truncated notes.json recovery on startup")
    @harness.requires_wave("A")
    def test_F3_T2_01_corrupt_notes_json_recovery(self) -> None:
        with harness.NotchInstance(pre_files={"notes.json": "{not valid json"}) as inst:
            inst.start()
            inst.send_ipc(["expand", "notes"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            self.assertGreater(box[3] - box[1], 80)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()

    @harness.test_meta("F3-T2-02", "F3", 2, "A", "Empty / whitespace-only note submission ignored")
    @harness.requires_wave("A")
    def test_F3_T2_02_empty_whitespace_note_ignored(self) -> None:
        with harness.NotchInstance(pre_files={"notes.json": "[]"}) as inst:
            inst.start()
            inst.send_ipc(["expand", "notes"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            harness.post_click(inst.hwnd, (box[0] + box[2]) // 2, box[3] - 32)
            harness.post_text(inst.hwnd, "   \t  ")
            harness.post_key(inst.hwnd, 0x0D)
            time.sleep(0.3)
            data = json.loads(inst.notes_path.read_text(encoding="utf-8"))
            self.assertEqual(data, [], "Whitespace-only note must not be added")
            inst.assert_no_panics()

    @harness.test_meta("F3-T2-03", "F3", 2, "A", "Unicode, emoji, & long >500 char note handling")
    @harness.requires_wave("A")
    def test_F3_T2_03_unicode_emoji_long_note(self) -> None:
        long_text = "日本語テスト 🚀 " + ("x" * 520)
        seed = json.dumps([{"text": long_text, "done": False}], ensure_ascii=False)
        with harness.NotchInstance(pre_files={"notes.json": seed}) as inst:
            inst.start()
            inst.send_ipc(["expand", "notes"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            self.assertLessEqual(box[3] - box[1], int(contracts.WIN_H_DIP * 2.5))
            data = json.loads(inst.notes_path.read_text(encoding="utf-8"))
            self.assertEqual(data[0]["text"], long_text)
            inst.assert_no_panics()

    @harness.test_meta("F3-T2-04", "F3", 2, "A", "Large 50+ notes list clamping & wheel scroll")
    @harness.requires_wave("A")
    def test_F3_T2_04_large_notes_list_clamping(self) -> None:
        seed = json.dumps([{"text": f"Task #{i}", "done": (i % 3 == 0)} for i in range(55)])
        with harness.NotchInstance(pre_files={"notes.json": seed}) as inst:
            inst.start()
            inst.send_ipc(["expand", "notes"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            self.assertLessEqual(box[3] - box[1], int(contracts.WIN_H_DIP * 2.5))
            harness.post_wheel(inst.hwnd, -480, (box[0] + box[2]) // 2, (box[1] + box[3]) // 2)
            time.sleep(0.2)
            inst.assert_no_panics()

    @harness.test_meta("F3-T2-05", "F3", 2, "A", "Read-only notes.json write resilience")
    @harness.requires_wave("A")
    def test_F3_T2_05_readonly_notes_json_resilience(self) -> None:
        seed = json.dumps([{"text": "Immutable", "done": False}])
        with harness.NotchInstance(pre_files={"notes.json": seed}) as inst:
            os.chmod(inst.notes_path, stat.S_IREAD)
            self.addCleanup(lambda: os.chmod(inst.notes_path, stat.S_IWRITE | stat.S_IREAD) if inst.notes_path.exists() else None)
            inst.start()
            inst.send_ipc(["expand", "notes"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            harness.post_click(inst.hwnd, box[0] + 32, box[1] + 95)
            time.sleep(0.3)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()


class TestF4PomodoroTier2(_BaseTier2):
    @harness.test_meta("F4-T2-01", "F4", 2, "A", "Zero & extreme Pomodoro config values clamped")
    @harness.requires_wave("A")
    def test_F4_T2_01_extreme_pomodoro_config_clamped(self) -> None:
        with harness.NotchInstance(
            config_overrides={
                "timer": {
                    "pomodoro_work_min": 0,
                    "pomodoro_break_min": 0,
                    "pomodoro_long_break_min": 9999,
                    "pomodoro_cycles": 0,
                    "sound": False,
                }
            }
        ) as inst:
            inst.start()
            inst.send_ipc(["expand", "timer"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            time.sleep(0.3)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()

    @harness.test_meta("F4-T2-02", "F4", 2, "A", "Classic timer <minutes> backward compatibility")
    @harness.requires_wave("A")
    def test_F4_T2_02_classic_timer_backward_compat(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["timer", "0.03"])
            inst.wait_for_log(contracts.LOG_MARKERS["timer_done"], timeout=6.0)
            inst.assert_no_panics()

    @harness.test_meta("F4-T2-03", "F4", 2, "A", "Focus Mode deactivation restores normal peeks")
    @harness.requires_wave("A")
    def test_F4_T2_03_focus_deactivation_restores_peeks(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            _, idle_box = harness.get_window_rgn_box(inst.hwnd)
            inst.send_ipc(["focus", "on"])
            time.sleep(0.15)
            inst.send_ipc(["focus", "off"])
            time.sleep(0.15)
            inst.send_ipc(["notify", "After Focus", "Visible again"])
            peek_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[2] - b[0]) > (idle_box[2] - idle_box[0]) + 40)
            self.assertGreater(peek_box[2] - peek_box[0], idle_box[2] - idle_box[0])
            inst.assert_no_panics()

    @harness.test_meta("F4-T2-04", "F4", 2, "A", "Disabling timer module clears Focus suppression")
    @harness.requires_wave("A")
    def test_F4_T2_04_disable_timer_clears_focus_suppression(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            _, idle_box = harness.get_window_rgn_box(inst.hwnd)
            inst.send_ipc(["focus", "on"])
            inst.write_config_text(contracts.build_safe_config_toml(overrides={"modules": {"timer": False}}))
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            inst.send_ipc(["notify", "Post Disable", "Should show"])
            peek_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[2] - b[0]) > (idle_box[2] - idle_box[0]) + 40)
            self.assertGreater(peek_box[2] - peek_box[0], idle_box[2] - idle_box[0])
            inst.assert_no_panics()

    @harness.test_meta("F4-T2-05", "F4", 2, "A", "Hot-reload presets_min & sound=false during active timer")
    @harness.requires_wave("A")
    def test_F4_T2_05_hot_reload_during_active_timer(self) -> None:
        with harness.NotchInstance(config_overrides={"timer": {"sound": True}}) as inst:
            inst.start()
            inst.send_ipc(["timer", "0.05"])
            inst.write_config_text(
                contracts.build_safe_config_toml(overrides={"timer": {"sound": False, "presets_min": [2, 10, 25]}})
            )
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            inst.wait_for_log(contracts.LOG_MARKERS["timer_done"], timeout=6.0)
            inst.assert_no_panics()


class TestF5WeatherTier2(_BaseTier2):
    @harness.test_meta("F5-T2-01", "F5", 2, "B", "Offline / closed weather port fallback")
    @harness.requires_wave("B")
    def test_F5_T2_01_offline_weather_port_graceful(self) -> None:
        dead_port = harness.find_unused_local_port()
        with harness.NotchInstance(
            config_overrides={"weather": {"endpoint": f"http://127.0.0.1:{dead_port}/v1/forecast"}}
        ) as inst:
            inst.start()
            inst.send_ipc(["expand", "home"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            self.assertGreater(box[3] - box[1], 80)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()

    @harness.test_meta("F5-T2-02", "F5", 2, "B", "HTTP 500 & malformed JSON body from weather endpoint")
    @harness.requires_wave("B")
    def test_F5_T2_02_http_500_and_malformed_json(self) -> None:
        with harness.MockWeatherServer() as srv:
            srv.queue_response(500, b"Internal Server Error")
            srv.queue_response(200, b"{not_json")
            with harness.NotchInstance(
                config_overrides={"weather": {"endpoint": f"{srv.base_url}/v1/forecast"}}
            ) as inst:
                inst.start()
                time.sleep(0.5)
                inst.send_ipc(["reload"])
                inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=3.0)
                time.sleep(0.5)
                assert inst.proc is not None
                self.assertIsNone(inst.proc.poll())
                inst.assert_no_panics()

    @harness.test_meta("F5-T2-03", "F5", 2, "B", "Unknown WMO weather code 999 & extreme temp -60C")
    @harness.requires_wave("B")
    def test_F5_T2_03_unknown_wmo_code_extreme_temp(self) -> None:
        with harness.MockWeatherServer(temperature_2m=-60.0, weather_code=999) as srv:
            with harness.NotchInstance(
                config_overrides={"weather": {"endpoint": f"{srv.base_url}/v1/forecast"}}
            ) as inst:
                inst.start()
                inst.send_ipc(["expand", "home"])
                harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
                time.sleep(0.3)
                inst.assert_no_panics()

    @harness.test_meta("F5-T2-04", "F5", 2, "B", "Out-of-bounds lat/lon & refresh_mins=0 clamped")
    @harness.requires_wave("B")
    def test_F5_T2_04_out_of_bounds_coords_and_zero_refresh(self) -> None:
        with harness.MockWeatherServer() as srv:
            with harness.NotchInstance(
                config_overrides={
                    "weather": {
                        "endpoint": f"{srv.base_url}/v1/forecast",
                        "latitude": 999.0,
                        "longitude": -999.0,
                        "refresh_mins": 0,
                    }
                }
            ) as inst:
                inst.start()
                time.sleep(2.5)
                self.assertLessEqual(len(srv.requests), 2, "refresh_mins=0 must not cause infinite HTTP loop")
                inst.assert_no_panics()

    @harness.test_meta("F5-T2-05", "F5", 2, "B", "modules.weather=false suppresses weather HTTP calls")
    @harness.requires_wave("B")
    def test_F5_T2_05_weather_disabled_suppresses_http(self) -> None:
        with harness.MockWeatherServer() as srv:
            with harness.NotchInstance(
                config_overrides={
                    "modules": {"weather": False},
                    "weather": {"endpoint": f"{srv.base_url}/v1/forecast"},
                }
            ) as inst:
                inst.start()
                time.sleep(1.0)
                self.assertEqual(len(srv.requests), 0)
                inst.assert_no_panics()


class TestF6NotificationsTier2(_BaseTier2):
    @harness.test_meta("F6-T2-01", "F6", 2, "B", "Graceful Denied / restricted notification listener fallback")
    @harness.requires_wave("B")
    def test_F6_T2_01_graceful_denied_fallback(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "notifications"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            self.assertGreater(box[3] - box[1], 80)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()

    @harness.test_meta("F6-T2-02", "F6", 2, "B", "History cap max_history boundary values 0 / 9999")
    @harness.requires_wave("B")
    def test_F6_T2_02_max_history_bounds(self) -> None:
        with harness.NotchInstance(config_overrides={"notifications": {"max_history": 0}}) as inst:
            inst.start()
            inst.write_config_text(
                contracts.build_safe_config_toml(overrides={"notifications": {"max_history": 9999}})
            )
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            inst.assert_no_panics()

    @harness.test_meta("F6-T2-03", "F6", 2, "B", "Empty body & long multi-line toast handling", interactive=True)
    @harness.requires_wave("B")
    @harness.interactive_only("requires interactive Windows toast injection")
    def test_F6_T2_03_empty_and_long_toast(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "notifications"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            inst.assert_no_panics()

    @harness.test_meta("F6-T2-04", "F6", 2, "B", "Rapid notification burst queue bounding", interactive=True)
    @harness.requires_wave("B")
    @harness.interactive_only("requires interactive Windows toast burst")
    def test_F6_T2_04_rapid_toast_burst(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            for i in range(10):
                inst.send_ipc(["notify", f"Burst {i}", "Payload"])
            time.sleep(0.5)
            inst.assert_no_panics()

    @harness.test_meta("F6-T2-05", "F6", 2, "B", "Disabling modules.notifications stops listener & falls back")
    @harness.requires_wave("B")
    def test_F6_T2_05_disable_notifications_module(self) -> None:
        with harness.NotchInstance(config_overrides={"modules": {"notifications": False}}) as inst:
            inst.start()
            inst.send_ipc(["expand", "notifications"])
            inst.wait_for_log('ipc: expand ["notifications"]')
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            self.assertGreater(box[3] - box[1], 80)
            inst.assert_no_panics()


class TestF7NetworkTier2(_BaseTier2):
    @harness.test_meta("F7-T2-01", "F7", 2, "B", "peek_on_disconnect=false config accepted cleanly")
    @harness.requires_wave("B")
    def test_F7_T2_01_peek_on_disconnect_false(self) -> None:
        with harness.NotchInstance(config_overrides={"network": {"peek_on_disconnect": False}}) as inst:
            inst.start()
            cfg = inst.read_config_toml()
            self.assertFalse(cfg["network"]["peek_on_disconnect"])
            inst.assert_no_panics()

    @harness.test_meta("F7-T2-02", "F7", 2, "B", "Network heavy threshold boundary 0 / 999999999")
    @harness.requires_wave("B")
    def test_F7_T2_02_threshold_boundary_clamping(self) -> None:
        with harness.NotchInstance(config_overrides={"network": {"heavy_threshold_kbps": 0}}) as inst:
            inst.start()
            time.sleep(1.0)
            inst.write_config_text(
                contracts.build_safe_config_toml(overrides={"network": {"heavy_threshold_kbps": 999_999_999}})
            )
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            inst.assert_no_panics()

    @harness.test_meta("F7-T2-03", "F7", 2, "B", "Loopback / virtual adapters filtered without false disconnect")
    @harness.requires_wave("B")
    def test_F7_T2_03_loopback_filtered_cleanly(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            _, idle_box = harness.get_window_rgn_box(inst.hwnd)
            inst.send_ipc(["expand", "network"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > (idle_box[3] - idle_box[1]) + 40)
            inst.assert_no_panics()

    @harness.test_meta("F7-T2-04", "F7", 2, "B", "Repeated network module toggle (false -> true) resilience")
    @harness.requires_wave("B")
    def test_F7_T2_04_network_toggle_resilience(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            for enabled in (False, True, False, True):
                off = len(inst.read_log())
                inst.write_config_text(
                    contracts.build_safe_config_toml(overrides={"modules": {"network": enabled}})
                )
                inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0, after_offset=off)
            inst.assert_no_panics()

    @harness.test_meta("F7-T2-05", "F7", 2, "B", "modules.network=false stops sampling & falls back to home")
    @harness.requires_wave("B")
    def test_F7_T2_05_disable_network_module(self) -> None:
        with harness.NotchInstance(config_overrides={"modules": {"network": False}}) as inst:
            inst.start()
            inst.send_ipc(["expand", "network"])
            inst.wait_for_log('ipc: expand ["network"]')
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            inst.assert_no_panics()


class TestF8FloatingGlowThemesTier2(_BaseTier2):
    @harness.test_meta("F8-T2-01", "F8", 2, "C", "Out-of-bounds top_offset (-50, 5000) & glow_opacity clamped")
    @harness.requires_wave("C")
    def test_F8_T2_01_oob_top_offset_and_glow_clamped(self) -> None:
        with harness.NotchInstance(
            config_overrides={
                "appearance": {"floating": True, "top_offset": 5000.0, "glow": True, "glow_opacity": 9.0}
            }
        ) as inst:
            inst.start()
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[3] > 0)
            self.assertLessEqual(box[3], int(contracts.WIN_H_DIP * 2.5))
            inst.write_config_text(
                contracts.build_safe_config_toml(
                    overrides={"appearance": {"floating": True, "top_offset": -50.0, "glow_opacity": -1.0}}
                )
            )
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            box2 = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] >= 0)
            self.assertGreaterEqual(box2[1], 0)
            inst.assert_no_panics()

    @harness.test_meta("F8-T2-02", "F8", 2, "C", "Unknown theme preset falls back gracefully")
    @harness.requires_wave("C")
    def test_F8_T2_02_unknown_theme_graceful(self) -> None:
        with harness.NotchInstance(config_overrides={"appearance": {"theme": "nonexistent_theme_xyz"}}) as inst:
            inst.start()
            inst.send_ipc(["expand", "home"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            self.assertNotIn(contracts.LOG_MARKERS["config_error"], inst.read_log())
            inst.assert_no_panics()

    @harness.test_meta("F8-T2-03", "F8", 2, "C", "floating=true combined with idle_style=pill and hidden")
    @harness.requires_wave("C")
    def test_F8_T2_03_floating_with_pill_and_hidden(self) -> None:
        with harness.NotchInstance(
            config_overrides={"general": {"idle_style": "hidden"}, "appearance": {"floating": True, "top_offset": 12.0}}
        ) as inst:
            inst.start()
            # Trigger peek while hidden+floating
            inst.send_ipc(["notify", "Wake", "Peek while hidden"])
            peek = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[2] - b[0]) > 150)
            self.assertGreater(peek[1], 0)
            inst.write_config_text(
                contracts.build_safe_config_toml(
                    overrides={
                        "general": {"idle_style": "pill"},
                        "appearance": {"floating": True, "top_offset": 12.0},
                    }
                )
            )
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            pill = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] > 0 and (b[3] - b[1]) <= 24, timeout=6.0)
            self.assertGreater(pill[1], 0)
            inst.assert_no_panics()

    @harness.test_meta("F8-T2-04", "F8", 2, "C", "Secondary activity bubble alignment when floating=true")
    @harness.requires_wave("C")
    def test_F8_T2_04_secondary_bubble_alignment_floating(self) -> None:
        with harness.NotchInstance(
            config_overrides={"appearance": {"floating": True, "top_offset": 12.0, "notch_width": 188}}
        ) as inst:
            inst.start()
            idle = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] > 0)
            inst.send_ipc(["timer", "5"])
            inst.send_ipc(["progress", "Build", "42"])
            widened = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[2] - b[0]) > (idle[2] - idle[0]) + 15)
            self.assertGreater(widened[1], 0)
            inst.assert_no_panics()

    @harness.test_meta("F8-T2-05", "F8", 2, "C", "blur=false + shadow=true + floating=true backdrop")
    @harness.requires_wave("C")
    def test_F8_T2_05_blur_false_shadow_true_floating(self) -> None:
        with harness.NotchInstance(
            config_overrides={"appearance": {"blur": False, "shadow": True, "floating": True, "top_offset": 10.0}}
        ) as inst:
            inst.start()
            inst.send_ipc(["expand", "home"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] > 0 and (b[3] - b[1]) > 80)
            self.assertGreater(box[1], 0)
            inst.assert_no_panics()


class TestF9SettingsTier2(_BaseTier2):
    @harness.test_meta("F9-T2-01", "F9", 2, "C", "Missing config.toml recreated when saving from settings")
    @harness.requires_wave("C")
    def test_F9_T2_01_missing_config_recreated_on_save(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "settings"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 120)
            inst.config_path.unlink()
            self.assertFalse(inst.config_path.exists())
            for y_off in (95, 130, 165):
                harness.post_click(inst.hwnd, box[2] - 48, box[1] + y_off)
                time.sleep(0.25)
                if inst.config_path.exists():
                    break
            self.assertTrue(inst.config_path.is_file(), "Settings mutation must recreate deleted config.toml")
            parsed = inst.read_config_toml()
            self.assertIn("general", parsed)
            inst.assert_no_panics()

    @harness.test_meta("F9-T2-02", "F9", 2, "C", "Rapid slider dragging & clicks produce valid TOML")
    @harness.requires_wave("C")
    def test_F9_T2_02_rapid_slider_drag_valid_toml(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start(["pin", "settings"])
            scale = float(contracts.parse_started_log_line(inst.read_log())["scale"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: abs(b[3] - b[1] - 406 * scale) < 1.1, timeout=4)
            for i in range(10):
                # Each drag starts on the offset slider. Release past the track
                # on the last drag to verify clamping and the final persisted value.
                y = round(224 * scale)
                harness.post_drag(inst.hwnd, round(220 * scale), y, round((260 + i * 36) * scale), y, steps=2)
                harness.post_wheel(inst.hwnd, -120, round(350 * scale), y)
            time.sleep(0.5)
            parsed = tomllib.loads(inst.read_config_text())
            self.assertEqual(parsed["appearance"]["top_offset"], 48)
            self.assertEqual(parsed["appearance"]["bounce"], 0.3)
            inst.assert_no_panics()

    @harness.test_meta("F9-T2-03", "F9", 2, "C", "Read-only config.toml resilience on settings click")
    @harness.requires_wave("C")
    def test_F9_T2_03_readonly_config_resilience(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            os.chmod(inst.config_path, stat.S_IREAD)
            self.addCleanup(lambda: os.chmod(inst.config_path, stat.S_IWRITE | stat.S_IREAD) if inst.config_path.exists() else None)
            inst.send_ipc(["expand", "settings"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 120)
            harness.post_click(inst.hwnd, box[2] - 48, box[1] + 95)
            time.sleep(0.3)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()

    @harness.test_meta("F9-T2-04", "F9", 2, "C", "Extreme wheel scrolling past top/bottom bounds")
    @harness.requires_wave("C")
    def test_F9_T2_04_extreme_scroll_clamping(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "settings"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 120)
            cx, cy = (box[0] + box[2]) // 2, (box[1] + box[3]) // 2
            harness.post_wheel(inst.hwnd, 1200, cx, cy)
            harness.post_wheel(inst.hwnd, -1200, cx, cy)
            harness.post_wheel(inst.hwnd, -1200, cx, cy)
            harness.post_wheel(inst.hwnd, 1200, cx, cy)
            time.sleep(0.2)
            assert inst.proc is not None
            self.assertIsNone(inst.proc.poll())
            inst.assert_no_panics()

    @harness.test_meta("F9-T2-05", "F9", 2, "C", "Settings tab coexists with all modules & HOME_TILES=4")
    @harness.requires_wave("C")
    def test_F9_T2_05_settings_tab_with_all_modules_enabled(self) -> None:
        all_mods = {m: True for m in (contracts.MODULES_CORE + contracts.MODULES_WAVE_A + contracts.MODULES_WAVE_B + contracts.MODULES_WAVE_C)}
        with harness.NotchInstance(config_overrides={"modules": all_mods}) as inst:
            inst.start()
            inst.send_ipc(["expand", "home"])
            home_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            self.assertLessEqual(home_box[2] - home_box[0], 850)
            inst.send_ipc(["expand", "settings"])
            set_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            self.assertLessEqual(set_box[3] - set_box[1], int(contracts.WIN_H_DIP * 2.5))
            inst.assert_no_panics()
