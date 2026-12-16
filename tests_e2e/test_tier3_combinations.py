"""Tier 3: Pairwise Cross-Feature Combination Tests (T3-01 .. T3-12, 12 tests)."""

from __future__ import annotations

import json
import time
import unittest
import urllib.request

import contracts
import harness


class TestTier3Combinations(unittest.TestCase):
    def _save_clipboard(self) -> None:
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

    @harness.test_meta("T3-01", "F4,F6", 3, "A,B", "Pomodoro Focus Mode x Notifications Mirror")
    @harness.requires_wave("A")
    @harness.requires_wave("B")
    def test_T3_01_focus_mode_x_notifications_mirror(self) -> None:
        with harness.NotchInstance(config_overrides={"timer": {"focus_suppress_peeks": True}}) as inst:
            inst.start()
            _, idle_box = harness.get_window_rgn_box(inst.hwnd)
            inst.send_ipc(["focus", "on"])
            time.sleep(0.15)
            inst.send_ipc(["notify", "Toast", "Suppressed during focus"])
            time.sleep(0.3)
            _, cur_box = harness.get_window_rgn_box(inst.hwnd)
            self.assertLessEqual(cur_box[2] - cur_box[0], (idle_box[2] - idle_box[0]) + 100)
            inst.send_ipc(["expand", "notifications"])
            exp_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            self.assertGreater(exp_box[3] - exp_box[1], 80)
            inst.assert_no_panics()

    @harness.test_meta("T3-02", "F0,F4", 3, "A", "Pomodoro Focus Mode x Regular Notify vs Urgent Break Peek")
    @harness.requires_wave("A")
    def test_T3_02_focus_mode_regular_vs_urgent_peek(self) -> None:
        with harness.NotchInstance(config_overrides={"timer": {"focus_suppress_peeks": True}}) as inst:
            inst.start()
            idle_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[2] - b[0]) > 100)
            inst.send_ipc(["focus", "on"])
            inst.send_ipc(["notify", "Regular", "Must be suppressed"])
            time.sleep(0.3)
            _, after_reg = harness.get_window_rgn_box(inst.hwnd)
            self.assertLessEqual(after_reg[2] - after_reg[0], (idle_box[2] - idle_box[0]) + 100)

            inst.send_ipc(["timer", "0.02"])
            inst.wait_for_log(contracts.LOG_MARKERS["timer_done"], timeout=5.0)
            urgent_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[2] - b[0]) > (idle_box[2] - idle_box[0]) + 40)
            self.assertGreater(urgent_box[2] - urgent_box[0], idle_box[2] - idle_box[0])
            inst.assert_no_panics()

    @harness.test_meta("T3-03", "F1,F4", 3, "A", "Keep Awake x Pomodoro sprint lifecycle")
    @harness.requires_wave("A")
    def test_T3_03_keep_awake_x_pomodoro(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["controls", "awake", "on"])
            inst.send_ipc(["timer", "0.03"])
            inst.wait_for_log(contracts.LOG_MARKERS["timer_done"], timeout=6.0)
            snap_mid = harness.query_power_state()
            self.assertTrue(
                snap_mid.display_required or snap_mid.system_required or "awake" in inst.read_log().lower()
            )
            inst.stop()
            snap_end = harness.query_power_state()
            if snap_end.source == "powercfg":
                self.assertNotIn("dynamic-notch", snap_end.raw_text.lower())

    @harness.test_meta("T3-04", "F0,F2", 3, "A", "Clipboard AI x Clipboard History non-interference")
    @harness.requires_wave("A")
    def test_T3_04_clipboard_ai_x_clipboard_history(self) -> None:
        self._save_clipboard()
        harness.clipboard_set_text("Sample text for summarization")
        with harness.MockAIServer(["Concise summary"]) as srv:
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
                inst.send_ipc(["ask", "Summarize: Sample text for summarization"])
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and not srv.requests:
                    time.sleep(0.05)
                self.assertEqual(len(srv.requests), 1)
                inst.send_ipc(["expand", "clipboard"])
                box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
                self.assertGreater(box[3] - box[1], 80)
                inst.assert_no_panics()

    @harness.test_meta("T3-05", "F2,F3", 3, "A", "Ask AI x Quick Notes wants_keyboard() WS_EX_NOACTIVATE toggle")
    @harness.requires_wave("A")
    def test_T3_05_ai_x_notes_wants_keyboard(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            self.assertTrue(harness.has_noactivate(inst.hwnd), "Idle notch must keep WS_EX_NOACTIVATE")
            inst.send_ipc(["expand", "ai"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            time.sleep(0.2)
            # Switching to notes and back to home must restore WS_EX_NOACTIVATE on collapse
            inst.send_ipc(["expand", "notes"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            inst.send_ipc(["collapse"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) <= 60)
            time.sleep(0.15)
            self.assertTrue(harness.has_noactivate(inst.hwnd), "Collapsed notch must restore WS_EX_NOACTIVATE")
            inst.assert_no_panics()

    @harness.test_meta("T3-06", "F0,F5", 3, "B", "Live Weather x Media Home Card layout coexistence")
    @harness.requires_wave("B")
    def test_T3_06_weather_x_media_home_card(self) -> None:
        with harness.MockWeatherServer(temperature_2m=18.2, weather_code=3) as srv:
            with harness.NotchInstance(
                config_overrides={
                    "modules": {"media": True, "weather": True},
                    "weather": {"endpoint": f"{srv.base_url}/v1/forecast"},
                }
            ) as inst:
                inst.start()
                inst.send_ipc(["expand", "home"])
                box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
                self.assertGreater(box[3] - box[1], 100)
                inst.assert_no_panics()

    @harness.test_meta("T3-07", "F0,F7", 3, "B", "Live Network Speed x Downloads Progress activity priority")
    @harness.requires_wave("B")
    def test_T3_07_network_x_downloads_activity_priority(self) -> None:
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with harness.MockTransferServer(payload_bytes=3 * 1024 * 1024) as tsrv:
            with harness.NotchInstance(config_overrides={"network": {"heavy_threshold_kbps": 100}}) as inst:
                inst.start()
                _, idle_box = harness.get_window_rgn_box(inst.hwnd)
                inst.send_ipc(["progress", "Archive.zip", "55"])
                with opener.open(f"{tsrv.base_url}/blob", timeout=5.0) as resp:
                    _ = resp.read()
                widened = harness.wait_for_rgn_box(
                    inst.hwnd, lambda b: (b[2] - b[0]) > (idle_box[2] - idle_box[0]) + 10
                )
                self.assertGreater(widened[2] - widened[0], idle_box[2] - idle_box[0])
                inst.send_ipc(["progress", "Archive.zip", "done"])
                inst.assert_no_panics()

    @harness.test_meta("T3-08", "F1,F8", 3, "A,C", "Floating Island x Controls Hover & Peek geometry")
    @harness.requires_wave("A")
    @harness.requires_wave("C")
    def test_T3_08_floating_island_x_hover_and_peek(self) -> None:
        with harness.NotchInstance(
            config_overrides={
                "general": {"expand_on_hover": True, "hover_delay_ms": 60},
                "appearance": {"floating": True, "top_offset": 14.0, "scale": 1.0},
            }
        ) as inst:
            inst.start()
            idle = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] > 0)
            inst.send_ipc(["notify", "FloatPeek", "Offset preserved"])
            peek = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[2] - b[0]) > (idle[2] - idle[0]) + 40)
            self.assertGreater(peek[1], 0)
            cx, cy = (idle[0] + idle[2]) // 2, (idle[1] + idle[3]) // 2
            harness.post_mouse_move(inst.hwnd, cx, cy)
            harness.post_click(inst.hwnd, cx, cy)
            exp = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            self.assertGreater(exp[1], 0)
            inst.assert_no_panics()

    @harness.test_meta("T3-09", "F8,F9", 3, "C", "Settings Tab x Themes & Floating live preview")
    @harness.requires_wave("C")
    def test_T3_09_settings_x_themes_and_floating_preview(self) -> None:
        with harness.NotchInstance(
            config_overrides={"appearance": {"floating": False, "theme": "obsidian"}}
        ) as inst:
            inst.start()
            inst.send_ipc(["expand", "settings"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            inst.write_config_text(
                contracts.build_safe_config_toml(
                    overrides={"appearance": {"floating": True, "top_offset": 14.0, "theme": "midnight"}}
                )
            )
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            floated = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] > 0)
            self.assertGreater(floated[1], 0)
            inst.assert_no_panics()

    @harness.test_meta("T3-10", "F0", 3, "core", "[modules] toggle x HOME_TILES=4 budget repacking")
    @harness.requires_wave("core")
    def test_T3_10_modules_toggle_x_home_tiles_budget(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "home"])
            box_full = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            inst.write_config_text(
                contracts.build_safe_config_toml(
                    overrides={"modules": {"timer": False, "clipboard": False, "stats": False, "ai": False}}
                )
            )
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            inst.send_ipc(["expand", "home"])
            box_reduced = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            self.assertLessEqual(box_reduced[3] - box_reduced[1], box_full[3] - box_full[1])
            inst.assert_no_panics()

    @harness.test_meta("T3-11", "F0,F1", 3, "A", "Mic Mute x Privacy indicator coexistence")
    @harness.requires_wave("A")
    def test_T3_11_mic_mute_x_privacy_indicator(self) -> None:
        initial = harness.AudioEndpointOracle.get_mute(capture=True)
        self.addCleanup(lambda: harness.AudioEndpointOracle.set_mute(initial, capture=True))
        with harness.NotchInstance(config_overrides={"modules": {"privacy": True, "controls": True}}) as inst:
            inst.start()
            inst.send_ipc(["controls", "mic", "toggle"])
            inst.send_ipc(["timer", "5"])
            time.sleep(0.3)
            _, box = harness.get_window_rgn_box(inst.hwnd)
            self.assertGreater(box[2] - box[0], 100)
            inst.assert_no_panics()

    @harness.test_meta("T3-12", "F0,F4,F8", 3, "C", "idle_style=hidden x floating=true x Timer activity")
    @harness.requires_wave("C")
    def test_T3_12_hidden_idle_x_floating_x_timer(self) -> None:
        with harness.NotchInstance(
            config_overrides={
                "general": {"idle_style": "hidden"},
                "appearance": {"floating": True, "top_offset": 12.0},
            }
        ) as inst:
            inst.start()
            time.sleep(0.3)
            inst.send_ipc(["timer", "5"])
            active = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[2] - b[0]) > 100 and b[1] > 0)
            self.assertGreater(active[1], 0)
            inst.send_ipc(["timer", "0"])
            time.sleep(0.3)
            inst.assert_no_panics()
