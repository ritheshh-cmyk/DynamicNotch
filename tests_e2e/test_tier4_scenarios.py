"""Tier 4: Real-World Application Scenario Tests (T4-01 .. T4-08, 8 tests)."""

from __future__ import annotations

import json
import time
import tomllib
import unittest
import urllib.request

import contracts
import harness


class TestTier4Scenarios(unittest.TestCase):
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

    @harness.test_meta("T4-01", "F0,F1,F3,F4", 4, "A", "Developer Deep-Work Pomodoro Sprint")
    @harness.requires_wave("A")
    def test_T4_01_developer_deep_work_pomodoro_sprint(self) -> None:
        notes_seed = json.dumps([{"text": "Refactor API", "done": False}, {"text": "Write tests", "done": False}])
        with harness.NotchInstance(
            config_overrides={"timer": {"focus_suppress_peeks": True, "sound": False}},
            pre_files={"notes.json": notes_seed},
        ) as inst:
            inst.start()
            _, idle_box = harness.get_window_rgn_box(inst.hwnd)
            inst.send_ipc(["controls", "awake", "on"])
            inst.send_ipc(["focus", "on"])
            inst.send_ipc(["notify", "Slack", "Low-priority ping suppressed"])
            time.sleep(0.25)
            _, suppressed_box = harness.get_window_rgn_box(inst.hwnd)
            self.assertLessEqual(suppressed_box[2] - suppressed_box[0], (idle_box[2] - idle_box[0]) + 100)

            inst.send_ipc(["timer", "0.02"])
            inst.wait_for_log(contracts.LOG_MARKERS["timer_done"], timeout=6.0)
            self.assertEqual(len(inst.read_json("notes.json")), 2)
            inst.stop()

            snap = harness.query_power_state()
            if snap.source == "powercfg":
                self.assertNotIn("dynamic-notch", snap.raw_text.lower())

    @harness.test_meta("T4-02", "F0,F2", 4, "A", "AI Clipboard Code-Review & Multi-Provider Switch")
    @harness.requires_wave("A")
    def test_T4_02_ai_clipboard_and_provider_switch(self) -> None:
        self._save_clipboard()
        harness.clipboard_set_text("pub fn sum(a: i32, b: i32) -> i32 { a + b }")
        secret = "sk-or-t4-secret-token"
        with harness.MockAIServer(["Adds two i32 values."]) as srv:
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "local",
                        "endpoint": f"{srv.base_url}/v1/chat/completions",
                        "model": "llama3.2",
                    }
                },
                pre_files={".env": f"OPENROUTER_API_KEY={secret}\n"},
            ) as inst:
                inst.start()
                inst.send_ipc(["ask", "Explain code: pub fn sum(a: i32, b: i32) -> i32 { a + b }"])
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and len(srv.requests) < 1:
                    time.sleep(0.05)
                self.assertEqual(len(srv.requests), 1)
                self.assertIsNone(srv.requests[0].headers.get("authorization"))

                # Hot-reload to OpenRouter provider
                inst.write_config_text(
                    contracts.build_safe_config_toml(
                        overrides={
                            "ai": {
                                "provider": "openrouter",
                                "endpoint": f"{srv.base_url}/v1/chat/completions",
                                "model": "google/gemini-3.1-flash-lite",
                            }
                        }
                    )
                )
                inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
                inst.send_ipc(["ask", "summarize"])
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and len(srv.requests) < 2:
                    time.sleep(0.05)
                self.assertEqual(len(srv.requests), 2)
                self.assertEqual(srv.requests[1].headers.get("authorization"), f"Bearer {secret}")
                self.assertTrue(contracts.validate_no_secret_leak(inst.read_config_text(), secret))
                self.assertTrue(contracts.validate_no_secret_leak(inst.read_log(), secret))
                inst.assert_no_panics()

    @harness.test_meta("T4-03", "F0,F5,F6,F7", 4, "B", "Morning Workstation Check (Weather + Network + Inbox)")
    @harness.requires_wave("B")
    def test_T4_03_morning_workstation_check(self) -> None:
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with harness.MockWeatherServer(temperature_2m=21.0, weather_code=1) as wsrv, harness.MockTransferServer(
            payload_bytes=2 * 1024 * 1024
        ) as tsrv:
            with harness.NotchInstance(
                config_overrides={"weather": {"endpoint": f"{wsrv.base_url}/v1/forecast"}}
            ) as inst:
                inst.start()
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and not wsrv.requests:
                    time.sleep(0.05)
                self.assertGreaterEqual(len(wsrv.requests), 1)

                inst.send_ipc(["expand", "home"])
                harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
                inst.send_ipc(["expand", "network"])
                harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
                with opener.open(f"{tsrv.base_url}/blob", timeout=5.0) as resp:
                    _ = resp.read()
                inst.send_ipc(["expand", "notifications"])
                harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
                inst.send_ipc(["collapse"])
                time.sleep(1.5)
                assert inst.proc is not None
                cpu0 = harness.get_process_cpu_ms(inst.proc.pid)
                time.sleep(3.0)
                cpu1 = harness.get_process_cpu_ms(inst.proc.pid)
                self.assertLess(cpu1 - cpu0, 60.0)
                inst.assert_no_panics()

    @harness.test_meta("T4-04", "F0,F8,F9", 4, "C", "Full Visual Customization via In-App Settings")
    @harness.requires_wave("C")
    def test_T4_04_full_visual_customization_via_settings(self) -> None:
        marker = "# MY_CUSTOM_THEME_HEADER"
        cfg = contracts.build_safe_config_toml(
            overrides={"appearance": {"floating": False, "theme": "obsidian", "glow": False}},
            header_comments=[marker],
        )
        with harness.NotchInstance(config_toml=cfg) as inst:
            inst.start()
            inst.send_ipc(["expand", "settings"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            harness.post_click(inst.hwnd, box[2] - 48, box[1] + 95)
            time.sleep(0.3)
            self.assertIn(marker, inst.read_config_text())
            # Update to floating + glow + theme and verify persistence across restart
            inst.write_config_text(
                contracts.build_safe_config_toml(
                    overrides={"appearance": {"floating": True, "top_offset": 12.0, "glow": True, "theme": "emerald"}},
                    header_comments=[marker],
                )
            )
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            floated = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] > 0)
            self.assertGreater(floated[1], 0)
            saved_cfg = inst.read_config_text()
            inst.stop()

            inst2 = harness.NotchInstance(config_toml=saved_cfg)
            try:
                inst2.start()
                reloaded = harness.wait_for_rgn_box(inst2.hwnd, lambda b: b[1] > 0)
                self.assertGreater(reloaded[1], 0)
                self.assertIn(marker, inst2.read_config_text())
                inst2.assert_no_panics()
            finally:
                inst2.cleanup()

    @harness.test_meta("T4-05", "F0,F2,F3,F5", 4, "A,B", "Degraded / Offline & Corrupt-State Recovery")
    @harness.requires_wave("A")
    @harness.requires_wave("B")
    def test_T4_05_degraded_offline_and_corrupt_recovery(self) -> None:
        dead_port = harness.find_unused_local_port()
        with harness.NotchInstance(
            stage_exe=True,
            config_overrides={
                "ai": {"provider": "local", "endpoint": f"http://127.0.0.1:{dead_port}/v1/chat/completions"},
                "weather": {"endpoint": f"http://127.0.0.1:{dead_port}/v1/forecast"},
            },
            pre_files={"notes.json": "{broken_json"},
        ) as inst:
            inst.start()
            inst.send_ipc(["ask", "offline prompt"])
            inst.send_ipc(["expand", "notes"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)

            # Corrupt config.toml mid-run, verify survival, then restore valid config
            inst.write_config_text("[general\ninvalid = =")
            inst.wait_for_log(contracts.LOG_MARKERS["config_error"], timeout=4.0)
            inst.write_config_text(contracts.build_safe_config_toml())
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            inst.send_ipc(["timer", "0.02"])
            inst.wait_for_log(contracts.LOG_MARKERS["timer_done"], timeout=6.0)
            inst.assert_no_panics()

    @harness.test_meta(
        "T4-06",
        "F0,F4,F6",
        4,
        "core",
        "Fullscreen Presentation / Gaming Mode Protection",
        interactive=True,
    )
    @harness.requires_wave("core")
    @harness.interactive_only("requires foreground fullscreen window detection in interactive desktop")
    def test_T4_06_fullscreen_presentation_protection(self) -> None:
        with harness.NotchInstance(config_overrides={"general": {"hide_in_fullscreen": True}}) as inst:
            inst.start()
            cfg = inst.read_config_toml()
            self.assertTrue(cfg["general"]["hide_in_fullscreen"])
            inst.assert_no_panics()

    @harness.test_meta("T4-07", "F0", 4, "core", "Multi-Tool CLI & Claude Hook Automation Pipeline")
    @harness.requires_wave("core")
    def test_T4_07_multi_tool_cli_and_claude_pipeline(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            self.assertEqual(inst.run_cli_forward(["progress", "Compile", "25"]).returncode, 0)
            self.assertEqual(inst.run_cli_forward(["progress", "Compile", "75"]).returncode, 0)
            self.assertEqual(inst.run_cli_forward(["progress", "Compile", "done"]).returncode, 0)

            notif_hook = json.dumps(
                {"hook_event_name": "Notification", "cwd": r"C:\Repo\App", "message": "Approve tool"}
            )
            stop_hook = json.dumps({"hook_event_name": "Stop", "cwd": r"C:\Repo\App", "message": "Finished"})
            self.assertEqual(inst.run_cli_forward(["claude", "--always"], stdin_text=notif_hook).returncode, 0)
            self.assertEqual(inst.run_cli_forward(["claude", "--always"], stdin_text=stop_hook).returncode, 0)
            self.assertEqual(inst.run_cli_forward(["reload"]).returncode, 0)
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            self.assertEqual(inst.run_cli_forward(["quit"]).returncode, 0)
            assert inst.proc is not None
            self.assertEqual(inst.proc.wait(timeout=4.0), 0)
            log_txt = inst.read_log()
            self.assertIn("ipc: progress", log_txt)
            self.assertIn("ipc: claude", log_txt)
            inst.assert_no_panics()

    @harness.test_meta("T4-08", "F0,F1,F2,F3,F4,F5,F6,F7,F8,F9", 4, "core", "Zero-Idle-CPU Endurance & Soak Verification")
    @harness.requires_wave("core")
    def test_T4_08_zero_idle_cpu_endurance_soak(self) -> None:
        active_waves = harness.get_active_waves()
        with harness.NotchInstance() as inst:
            inst.start()
            pages = ["home", "timer", "clipboard"]
            if "A" in active_waves:
                pages.extend(["controls", "notes"])
            if "B" in active_waves:
                pages.extend(["notifications", "network"])
            if "C" in active_waves:
                pages.append("settings")
            for page in pages:
                inst.send_ipc(["expand", page])
                time.sleep(0.15)
            inst.send_ipc(["collapse"])
            time.sleep(2.0)

            assert inst.proc is not None
            cpu_before = harness.get_process_cpu_ms(inst.proc.pid)
            time.sleep(8.0)
            cpu_after = harness.get_process_cpu_ms(inst.proc.pid)
            delta_ms = cpu_after - cpu_before
            self.assertLess(delta_ms, 100.0, f"Soak idle CPU delta {delta_ms:.2f} ms exceeded 100 ms budget over 8s")
            # Confirm config remains valid & no panics occurred during soak
            _ = tomllib.loads(inst.read_config_text())
            inst.assert_no_panics()
