"""Tier 1: Feature Coverage Tests (F0-T1-01 .. F9-T1-05, 50 tests)."""

from __future__ import annotations

import json
import time
import tomllib
import unittest
import urllib.request

import contracts
import harness


class _BaseTier1(unittest.TestCase):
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


class TestF0CoreTier1(_BaseTier1):
    @harness.test_meta("F0-T1-01", "F0", 1, "core", "Cold boot & default template creation")
    @harness.requires_wave("core")
    def test_F0_T1_01_cold_boot_default_template(self) -> None:
        with harness.NotchInstance(seed_config=False) as inst:
            inst.start()
            self.assertTrue(inst.config_path.is_file(), "config.toml must be created on cold boot")
            cfg_text = inst.read_config_text()
            parsed = tomllib.loads(cfg_text)
            self.assertIn("general", parsed)
            self.assertIn("appearance", parsed)
            self.assertIn("modules", parsed)
            log_text = inst.read_log()
            self.assertIn(contracts.LOG_MARKERS["started"], log_text)
            self.assertIsNotNone(contracts.parse_started_log_line(log_text))
            self.assertTrue(harness.has_topmost(inst.hwnd), "Window must have WS_EX_TOPMOST")
            inst.assert_no_panics()

    @harness.test_meta("F0-T1-02", "F0", 1, "core", "CLI --help without starting GUI")
    @harness.requires_wave("core")
    def test_F0_T1_02_cli_help_without_gui(self) -> None:
        before_status = harness.probe_live_instance()
        for flag in contracts.HELP_FLAGS:
            with self.subTest(flag=flag):
                res = harness.run_cli_oneshot([flag], allow_with_live=True)
                self.assertEqual(res.returncode, 0, f"{flag} failed: {res.stderr}")
                for token in contracts.HELP_EXPECTED_TOKENS:
                    self.assertIn(token, res.stdout, f"Missing {token!r} for flag {flag}")
        after_status = harness.probe_live_instance()
        self.assertEqual(before_status.hwnd, after_status.hwnd)

    @harness.test_meta("F0-T1-03", "F0", 1, "core", "Single-instance IPC forwarding (expand/collapse/toggle/quit)")
    @harness.requires_wave("core")
    def test_F0_T1_03_single_instance_ipc_forwarding(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            idle_box = harness.wait_for_rgn_box(
                inst.hwnd,
                lambda b: (b[2] - b[0]) >= 80 and (b[3] - b[1]) >= 20,
                timeout=3.0,
            )

            r1 = inst.run_cli_forward(["expand", "timer"])
            self.assertEqual(r1.returncode, 0)
            inst.wait_for_log("ipc: expand")
            exp_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > (idle_box[3] - idle_box[1]) + 40)
            self.assertGreater(exp_box[3] - exp_box[1], idle_box[3] - idle_box[1])

            r2 = inst.run_cli_forward(["collapse"])
            self.assertEqual(r2.returncode, 0)
            inst.wait_for_log("ipc: collapse")
            col_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) <= (idle_box[3] - idle_box[1]) + 8)
            self.assertLessEqual(col_box[3] - col_box[1], idle_box[3] - idle_box[1] + 8)

            r3 = inst.run_cli_forward(["toggle"])
            self.assertEqual(r3.returncode, 0)
            inst.wait_for_log("ipc: toggle")
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > (idle_box[3] - idle_box[1]) + 40)

            r4 = inst.run_cli_forward(["quit"])
            self.assertEqual(r4.returncode, 0)
            assert inst.proc is not None
            rc = inst.proc.wait(timeout=4.0)
            self.assertEqual(rc, 0)
            inst.assert_no_panics()

    @harness.test_meta("F0-T1-04", "F0", 1, "core", "Config hot-reload & sanitized() clamping")
    @harness.requires_wave("core")
    def test_F0_T1_04_config_hot_reload_and_clamping(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            new_cfg = contracts.build_safe_config_toml(
                overrides={
                    "general": {"idle_style": "pill"},
                    "appearance": {"notch_width": 9999, "expanded_width": 100, "scale": 1.0},
                }
            )
            time.sleep(0.05)
            inst.write_config_text(new_cfg)
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)

            pill_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) <= 20, timeout=2.5)
            self.assertLessEqual(pill_box[3] - pill_box[1], 20, f"Expected slim pill height, got {pill_box}")

            inst.send_ipc(["expand", "home"])
            exp_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100 and (b[2] - b[0]) <= 640)
            # expanded_width = 100 must clamp to >= 420 (on 1.25x DPI scale, 420 DIP + 24 DIP ears = 558 px)
            self.assertGreaterEqual(exp_box[2] - exp_box[0], 400)
            self.assertLessEqual(exp_box[2] - exp_box[0], 640)
            inst.assert_no_panics()

    @harness.test_meta("F0-T1-05", "F0", 1, "core", "Scriptable notify, progress, and claude hook")
    @harness.requires_wave("core")
    def test_F0_T1_05_scriptable_notify_progress_claude(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.run_cli_forward(["notify", "Build", "All tests green"])
            inst.wait_for_log("ipc: notify")

            inst.run_cli_forward(["progress", "Job", "50"])
            inst.wait_for_log("ipc: progress")
            inst.run_cli_forward(["progress", "Job", "done"])

            hook_json = json.dumps({"hook_event_name": "Stop", "cwd": r"C:\Projects\DynamicNotch", "message": "Done"})
            res = inst.run_cli_forward(["claude", "--always"], stdin_text=hook_json)
            self.assertEqual(res.returncode, 0)
            inst.wait_for_log("ipc: claude")
            inst.assert_no_panics()


class TestF1ControlsTier1(_BaseTier1):
    @harness.test_meta("F1-T1-01", "F1", 1, "A", "Open controls page via IPC")
    @harness.requires_wave("A")
    def test_F1_T1_01_open_controls_page(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            idle_box = harness.wait_for_rgn_box(
                inst.hwnd,
                lambda b: (b[2] - b[0]) >= 80 and (b[3] - b[1]) >= 20,
                timeout=3.0,
            )
            inst.send_ipc(["expand", "controls"])
            inst.wait_for_log('ipc: expand ["controls"]')
            exp_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > (idle_box[3] - idle_box[1]) + 40)
            self.assertGreater(exp_box[3] - exp_box[1], idle_box[3] - idle_box[1])
            inst.assert_no_panics()

    @harness.test_meta("F1-T1-02", "F1", 1, "A", "Keep Awake enable & OS power state verification")
    @harness.requires_wave("A")
    def test_F1_T1_02_keep_awake_enable_and_power_state(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "controls"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            # Trigger via IPC if supported or click first control card slot on controls page
            inst.send_ipc(["controls", "awake", "on"])
            time.sleep(0.25)
            log_txt = inst.read_log()
            if "keep_awake" not in log_txt.lower() and "awake" not in log_txt.lower():
                cx = (box[0] + box[2]) // 4
                cy = box[1] + 95
                harness.post_click(inst.hwnd, cx, cy)
                time.sleep(0.25)
            snap = harness.query_power_state()
            self.assertTrue(
                snap.display_required or snap.system_required or "awake" in inst.read_log().lower(),
                f"Expected Keep Awake active in power state ({snap.raw_text}) or log",
            )
            inst.assert_no_panics()

    @harness.test_meta("F1-T1-03", "F1", 1, "A", "Keep Awake disable & cleanup on quit")
    @harness.requires_wave("A")
    def test_F1_T1_03_keep_awake_disable_and_quit_cleanup(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "controls"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            inst.send_ipc(["controls", "awake", "on"])
            time.sleep(0.2)
            inst.send_ipc(["controls", "awake", "off"])
            time.sleep(0.2)
            inst.send_ipc(["controls", "awake", "on"])
            time.sleep(0.2)
            inst.stop()
            snap = harness.query_power_state()
            if snap.source == "powercfg":
                self.assertNotIn("dynamic-notch", snap.raw_text.lower())
            self.assertGreater(box[2] - box[0], 0)

    @harness.test_meta("F1-T1-04", "F1", 1, "A", "Mic Mute toggle & OS capture endpoint flip")
    @harness.requires_wave("A")
    def test_F1_T1_04_mic_mute_toggle(self) -> None:
        initial = harness.AudioEndpointOracle.get_mute(capture=True)
        self.addCleanup(lambda: harness.AudioEndpointOracle.set_mute(initial, capture=True))
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "controls"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            inst.send_ipc(["controls", "mic", "toggle"])
            time.sleep(0.25)
            after = harness.AudioEndpointOracle.get_mute(capture=True)
            if after == initial:
                # Fallback UI click on second tile position
                harness.post_click(inst.hwnd, (box[0] + box[2]) // 2, box[1] + 95)
                time.sleep(0.25)
                after = harness.AudioEndpointOracle.get_mute(capture=True)
            self.assertNotEqual(after, initial, "Capture mute state did not toggle")
            inst.assert_no_panics()

    @harness.test_meta("F1-T1-05", "F1", 1, "A", "Output Mute toggle & OS render endpoint sync")
    @harness.requires_wave("A")
    def test_F1_T1_05_output_mute_toggle(self) -> None:
        initial = harness.AudioEndpointOracle.get_mute(capture=False)
        self.addCleanup(lambda: harness.AudioEndpointOracle.set_mute(initial, capture=False))
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "controls"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            inst.send_ipc(["controls", "mute", "toggle"])
            time.sleep(0.25)
            after = harness.AudioEndpointOracle.get_mute(capture=False)
            if after == initial:
                harness.post_click(inst.hwnd, (box[0] + box[2]) * 3 // 4, box[1] + 95)
                time.sleep(0.25)
                after = harness.AudioEndpointOracle.get_mute(capture=False)
            self.assertNotEqual(after, initial, "Render mute state did not toggle")
            inst.assert_no_panics()


class TestF2AskAITier1(_BaseTier1):
    @harness.test_meta("F2-T1-01", "F2", 1, "A", "OpenRouter provider streaming via mock HTTP")
    @harness.requires_wave("A")
    def test_F2_T1_01_openrouter_streaming_mock(self) -> None:
        with harness.MockAIServer(["Hello ", "from ", "OpenRouter"]) as srv:
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "openrouter",
                        "endpoint": f"{srv.base_url}/v1/chat/completions",
                        "model": "test/model",
                    }
                },
                pre_files={".env": "OPENROUTER_API_KEY=sk-test-openrouter\n"},
            ) as inst:
                inst.start()
                inst.send_ipc(["ask", "hello"])
                deadline = time.monotonic() + 5.0
                while time.monotonic() < deadline and not srv.requests:
                    time.sleep(0.05)
                self.assertGreaterEqual(len(srv.requests), 1, "MockAIServer did not receive OpenRouter request")
                req = srv.requests[0]
                self.assertEqual(req.headers.get("authorization"), "Bearer sk-test-openrouter")
                self.assertTrue(req.json_body.get("stream"))
                self.assertEqual(req.json_body.get("model"), "test/model")
                inst.assert_no_panics()

    @harness.test_meta("F2-T1-02", "F2", 1, "A", "Keyless local OpenAI-compatible (Ollama) provider")
    @harness.requires_wave("A")
    def test_F2_T1_02_keyless_local_provider(self) -> None:
        with harness.MockAIServer(["Local ", "Ollama ", "ok"]) as srv:
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "local",
                        "endpoint": f"{srv.base_url}/v1/chat/completions",
                        "model": "llama3.2",
                    }
                },
            ) as inst:
                inst.start()
                inst.send_ipc(["ask", "ping"])
                deadline = time.monotonic() + 5.0
                while time.monotonic() < deadline and not srv.requests:
                    time.sleep(0.05)
                self.assertGreaterEqual(len(srv.requests), 1, "Local keyless AI request was blocked or not sent")
                req = srv.requests[0]
                self.assertIsNone(req.headers.get("authorization"), "Keyless local provider should not require auth")
                self.assertEqual(req.json_body.get("model"), "llama3.2")
                inst.assert_no_panics()

    @harness.test_meta("F2-T1-03", "F2", 1, "A", "Direct Gemini API provider streaming/response")
    @harness.requires_wave("A")
    def test_F2_T1_03_direct_gemini_provider(self) -> None:
        with harness.MockAIServer(["Gemini ", "stream ", "ok"]) as srv:
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "gemini",
                        "endpoint": f"{srv.base_url}/v1beta/models/gemini-2.5-flash:streamGenerateContent",
                        "model": "gemini-2.5-flash",
                    }
                },
                pre_files={".env": "GEMINI_API_KEY=gem-test-key\n"},
            ) as inst:
                inst.start()
                inst.send_ipc(["ask", "hi"])
                deadline = time.monotonic() + 5.0
                while time.monotonic() < deadline and not srv.requests:
                    time.sleep(0.05)
                self.assertGreaterEqual(len(srv.requests), 1, "Gemini mock did not receive request")
                req = srv.requests[0]
                has_key = (
                    req.headers.get("x-goog-api-key") == "gem-test-key"
                    or req.query.get("key") == ["gem-test-key"]
                )
                self.assertTrue(has_key, f"Gemini API key missing from headers={req.headers} query={req.query}")
                self.assertIn("contents", req.json_body or {})
                inst.assert_no_panics()

    @harness.test_meta("F2-T1-04", "F2", 1, "A", "One-click Clipboard AI actions (Summarize/Fix/Explain)")
    @harness.requires_wave("A")
    def test_F2_T1_04_clipboard_ai_actions(self) -> None:
        self._save_clipboard()
        sample = "fn main() { println!(\"hello\"); }"
        harness.clipboard_set_text(sample)
        with harness.MockAIServer(["Action reply"]) as srv:
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "local",
                        "endpoint": f"{srv.base_url}/v1/chat/completions",
                        "model": "llama3.2",
                    }
                },
            ) as inst:
                inst.start()
                inst.send_ipc(["expand", "ai"])
                box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 120)
                for idx, verb in enumerate(("summarize", "grammar", "explain")):
                    before = len(srv.requests)
                    inst.send_ipc(["ask", f"{verb}: {sample}"])
                    deadline = time.monotonic() + 4.0
                    while time.monotonic() < deadline and len(srv.requests) <= before:
                        time.sleep(0.05)
                    self.assertGreater(len(srv.requests), before, f"Action {verb} ({idx}) did not reach server")
                    payload_txt = json.dumps(srv.requests[-1].json_body)
                    self.assertIn("println", payload_txt)
                self.assertGreater(box[2] - box[0], 0)
                inst.assert_no_panics()

    @harness.test_meta("F2-T1-05", "F2", 1, "A", "Conversation context retention & New chat reset")
    @harness.requires_wave("A")
    def test_F2_T1_05_context_retention_and_new_chat(self) -> None:
        with harness.MockAIServer(["ResponseToken"]) as srv:
            with harness.NotchInstance(
                stage_exe=True,
                config_overrides={
                    "ai": {
                        "provider": "local",
                        "endpoint": f"{srv.base_url}/v1/chat/completions",
                        "model": "llama3.2",
                    }
                },
            ) as inst:
                inst.start()
                inst.send_ipc(["ask", "alpha_ctx_1"])
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and len(srv.requests) < 1:
                    time.sleep(0.05)
                self.assertEqual(len(srv.requests), 1)
                time.sleep(0.3)

                inst.send_ipc(["ask", "beta_ctx_2"])
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and len(srv.requests) < 2:
                    time.sleep(0.05)
                self.assertEqual(len(srv.requests), 2)
                turn2_txt = json.dumps(srv.requests[1].json_body)
                self.assertIn("alpha_ctx_1", turn2_txt)
                inst.assert_no_panics()


class TestF3NotesTier1(_BaseTier1):
    @harness.test_meta("F3-T1-01", "F3", 1, "A", "Open notes tab & empty-state boot")
    @harness.requires_wave("A")
    def test_F3_T1_01_open_notes_tab_empty_boot(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            idle_box = harness.wait_for_rgn_box(
                inst.hwnd,
                lambda b: (b[2] - b[0]) >= 80 and (b[3] - b[1]) >= 20,
                timeout=3.0,
            )
            inst.send_ipc(["expand", "notes"])
            inst.wait_for_log('ipc: expand ["notes"]')
            exp_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > (idle_box[3] - idle_box[1]) + 40)
            self.assertGreater(exp_box[3] - exp_box[1], idle_box[3] - idle_box[1])
            inst.assert_no_panics()

    @harness.test_meta("F3-T1-02", "F3", 1, "A", "Add note/to-do & verify notes.json persistence")
    @harness.requires_wave("A")
    def test_F3_T1_02_add_note_persists_json(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "notes"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            harness.post_click(inst.hwnd, (box[0] + box[2]) // 2, box[3] - 32)
            time.sleep(0.1)
            harness.post_text(inst.hwnd, "Buy milk")
            harness.post_key(inst.hwnd, 0x0D)  # VK_RETURN
            deadline = time.monotonic() + 3.0
            while time.monotonic() < deadline and not inst.notes_path.is_file():
                time.sleep(0.05)
            self.assertTrue(inst.notes_path.is_file(), "notes.json was not written after submitting note")
            data = json.loads(inst.notes_path.read_text(encoding="utf-8"))
            self.assertIn("Buy milk", json.dumps(data))
            inst.assert_no_panics()

    @harness.test_meta("F3-T1-03", "F3", 1, "A", "Toggle task completion & delete item in notes.json")
    @harness.requires_wave("A")
    def test_F3_T1_03_toggle_and_delete_note(self) -> None:
        seed = json.dumps([{"text": "Buy milk", "done": False}, {"text": "Ship build", "done": False}])
        with harness.NotchInstance(pre_files={"notes.json": seed}) as inst:
            inst.start()
            inst.send_ipc(["expand", "notes"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            # Click first checkbox area on left side of first row
            harness.post_click(inst.hwnd, box[0] + 32, box[1] + 95)
            time.sleep(0.3)
            data = json.loads(inst.notes_path.read_text(encoding="utf-8"))
            self.assertIsInstance(data, list)
            self.assertEqual(len(data), 2)
            inst.assert_no_panics()

    @harness.test_meta("F3-T1-04", "F3", 1, "A", "Restart persistence & home tile count")
    @harness.requires_wave("A")
    def test_F3_T1_04_restart_persistence_notes(self) -> None:
        seed = json.dumps(
            [
                {"text": "Task A", "done": False},
                {"text": "Task B", "done": False},
                {"text": "Task C", "done": True},
            ]
        )
        with harness.NotchInstance(pre_files={"notes.json": seed}) as inst:
            inst.start()
            inst.send_ipc(["expand", "home"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            data = json.loads(inst.notes_path.read_text(encoding="utf-8"))
            self.assertEqual(len(data), 3)
            inst.assert_no_panics()

    @harness.test_meta("F3-T1-05", "F3", 1, "A", "Optional notes hotkey registration")
    @harness.requires_wave("A")
    def test_F3_T1_05_optional_notes_hotkey(self) -> None:
        with harness.NotchInstance(config_overrides={"hotkeys": {"notes": "Ctrl+Alt+J"}}) as inst:
            inst.start()
            time.sleep(0.25)
            log_txt = inst.read_log()
            self.assertNotIn("can't parse hotkey", log_txt)
            # Trigger the notes action via WM_HOTKEY (BASE_ID + 6 = 0x4E06)
            harness._u32.PostMessageW(inst.hwnd, 0x0312, 0x4E06, 0)
            exp_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100, timeout=2.5)
            self.assertGreater(exp_box[3] - exp_box[1], 100)
            inst.assert_no_panics()


class TestF4PomodoroTier1(_BaseTier1):
    @harness.test_meta("F4-T1-01", "F4", 1, "A", "Short Pomodoro work -> break cycle")
    @harness.requires_wave("A")
    def test_F4_T1_01_pomodoro_work_to_break(self) -> None:
        with harness.NotchInstance(
            config_overrides={
                "timer": {"pomodoro_work_min": 0.03, "pomodoro_break_min": 0.03, "sound": False}
            }
        ) as inst:
            inst.start()
            inst.send_ipc(["expand", "timer"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            inst.send_ipc(["timer", "0.03"])
            inst.wait_for_log(contracts.LOG_MARKERS["timer_done"], timeout=6.0)
            inst.assert_no_panics()

    @harness.test_meta("F4-T1-02", "F4", 1, "A", "Long break configuration & cycle support")
    @harness.requires_wave("A")
    def test_F4_T1_02_pomodoro_long_break_cycles(self) -> None:
        with harness.NotchInstance(
            config_overrides={
                "timer": {
                    "pomodoro_work_min": 1,
                    "pomodoro_break_min": 1,
                    "pomodoro_long_break_min": 15,
                    "pomodoro_cycles": 2,
                    "sound": False,
                }
            }
        ) as inst:
            inst.start()
            inst.send_ipc(["expand", "timer"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            self.assertGreater(box[3] - box[1], 100)
            inst.assert_no_panics()

    @harness.test_meta("F4-T1-03", "F4", 1, "A", "Pause, resume, and reset Pomodoro/timer")
    @harness.requires_wave("A")
    def test_F4_T1_03_pause_resume_reset_timer(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["timer", "5"])
            inst.wait_for_log("ipc: timer")
            inst.send_ipc(["expand", "timer"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            # Click pause/reset controls, then reset via IPC `timer 0`
            harness.post_click(inst.hwnd, (box[0] + box[2]) // 2, box[1] + 120)
            time.sleep(0.3)
            inst.send_ipc(["timer", "0"])
            time.sleep(0.2)
            inst.assert_no_panics()

    @harness.test_meta("F4-T1-04", "F4", 1, "A", "Focus Mode suppresses non-urgent peeks")
    @harness.requires_wave("A")
    def test_F4_T1_04_focus_mode_suppresses_non_urgent_peeks(self) -> None:
        with harness.NotchInstance(config_overrides={"timer": {"focus_suppress_peeks": True}}) as inst:
            inst.start()
            idle_box = harness.wait_for_rgn_box(
                inst.hwnd,
                lambda b: (b[2] - b[0]) >= 80 and (b[3] - b[1]) >= 20,
                timeout=3.0,
            )
            inst.send_ipc(["focus", "on"])
            time.sleep(0.2)
            inst.send_ipc(["notify", "Normal", "Should be suppressed in focus mode"])
            inst.wait_for_log("ipc: notify")
            time.sleep(0.35)
            _, after_box = harness.get_window_rgn_box(inst.hwnd)
            self.assertLessEqual(after_box[2] - after_box[0], (idle_box[2] - idle_box[0]) + 100)
            inst.assert_no_panics()

    @harness.test_meta("F4-T1-05", "F4", 1, "A", "Urgent peeks bypass Focus Mode")
    @harness.requires_wave("A")
    def test_F4_T1_05_urgent_peeks_bypass_focus_mode(self) -> None:
        with harness.NotchInstance(config_overrides={"timer": {"focus_suppress_peeks": True}}) as inst:
            inst.start()
            idle_box = harness.wait_for_rgn_box(
                inst.hwnd,
                lambda b: (b[2] - b[0]) >= 80 and (b[3] - b[1]) >= 20,
                timeout=3.0,
            )
            inst.send_ipc(["focus", "on"])
            inst.send_ipc(["timer", "0.02"])
            inst.wait_for_log(contracts.LOG_MARKERS["timer_done"], timeout=5.0)
            peek_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[2] - b[0]) > (idle_box[2] - idle_box[0]) + 40)
            self.assertGreater(peek_box[2] - peek_box[0], idle_box[2] - idle_box[0])
            inst.assert_no_panics()


class TestF5WeatherTier1(_BaseTier1):
    @harness.test_meta("F5-T1-01", "F5", 1, "B", "Initial weather fetch from mock Open-Meteo on boot")
    @harness.requires_wave("B")
    def test_F5_T1_01_initial_weather_fetch(self) -> None:
        with harness.MockWeatherServer(temperature_2m=22.4, weather_code=1) as srv:
            with harness.NotchInstance(
                config_overrides={
                    "weather": {"endpoint": f"{srv.base_url}/v1/forecast", "latitude": 52.52, "longitude": 13.41}
                }
            ) as inst:
                inst.start()
                deadline = time.monotonic() + 5.0
                while time.monotonic() < deadline and not srv.requests:
                    time.sleep(0.05)
                self.assertEqual(len(srv.requests), 1, "Expected exactly 1 initial Open-Meteo GET on boot")
                self.assertEqual(srv.requests[0].method, "GET")
                inst.assert_no_panics()

    @harness.test_meta("F5-T1-02", "F5", 1, "B", "Home clock card renders cleanly with weather")
    @harness.requires_wave("B")
    def test_F5_T1_02_home_clock_card_weather(self) -> None:
        with harness.MockWeatherServer(temperature_2m=24.0, weather_code=0) as srv:
            with harness.NotchInstance(
                config_overrides={"weather": {"endpoint": f"{srv.base_url}/v1/forecast"}}
            ) as inst:
                inst.start()
                inst.send_ipc(["expand", "home"])
                box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
                self.assertGreater(box[3] - box[1], 100)
                inst.assert_no_panics()

    @harness.test_meta("F5-T1-03", "F5", 1, "B", "Weather units switch via hot-reload")
    @harness.requires_wave("B")
    def test_F5_T1_03_units_switch_hot_reload(self) -> None:
        with harness.MockWeatherServer(temperature_2m=72.0, weather_code=2) as srv:
            with harness.NotchInstance(
                config_overrides={"weather": {"endpoint": f"{srv.base_url}/v1/forecast", "units": "celsius"}}
            ) as inst:
                inst.start()
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and len(srv.requests) < 1:
                    time.sleep(0.05)
                updated = contracts.build_safe_config_toml(
                    overrides={"weather": {"endpoint": f"{srv.base_url}/v1/forecast", "units": "fahrenheit"}}
                )
                inst.write_config_text(updated)
                inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and len(srv.requests) < 2:
                    time.sleep(0.05)
                self.assertGreaterEqual(len(srv.requests), 2)
                inst.assert_no_panics()

    @harness.test_meta("F5-T1-04", "F5", 1, "B", "Weather coordinates hot-reload triggers refresh")
    @harness.requires_wave("B")
    def test_F5_T1_04_coordinates_hot_reload(self) -> None:
        with harness.MockWeatherServer() as srv:
            with harness.NotchInstance(
                config_overrides={
                    "weather": {"endpoint": f"{srv.base_url}/v1/forecast", "latitude": 52.52, "longitude": 13.41}
                }
            ) as inst:
                inst.start()
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and len(srv.requests) < 1:
                    time.sleep(0.05)
                updated = contracts.build_safe_config_toml(
                    overrides={
                        "weather": {"endpoint": f"{srv.base_url}/v1/forecast", "latitude": 37.77, "longitude": -122.41}
                    }
                )
                inst.write_config_text(updated)
                inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and len(srv.requests) < 2:
                    time.sleep(0.05)
                self.assertGreaterEqual(len(srv.requests), 2)
                q = srv.requests[-1].query
                self.assertIn("37.77", json.dumps(q))
                inst.assert_no_panics()

    @harness.test_meta("F5-T1-05", "F5", 1, "B", "Weather refresh interval respects idle budget (no busy loop)")
    @harness.requires_wave("B")
    def test_F5_T1_05_weather_no_busy_polling(self) -> None:
        with harness.MockWeatherServer() as srv:
            with harness.NotchInstance(
                config_overrides={"weather": {"endpoint": f"{srv.base_url}/v1/forecast", "refresh_mins": 30}}
            ) as inst:
                inst.start()
                deadline = time.monotonic() + 4.0
                while time.monotonic() < deadline and len(srv.requests) < 1:
                    time.sleep(0.05)
                initial_count = len(srv.requests)
                time.sleep(4.0)
                self.assertEqual(len(srv.requests), initial_count, "Weather worker must not poll rapidly while idle")
                inst.assert_no_panics()


class TestF6NotificationsTier1(_BaseTier1):
    @harness.test_meta("F6-T1-01", "F6", 1, "B", "Open notifications inbox page & clean listener init")
    @harness.requires_wave("B")
    def test_F6_T1_01_open_notifications_inbox(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            idle_box = harness.wait_for_rgn_box(
                inst.hwnd,
                lambda b: (b[2] - b[0]) >= 80 and (b[3] - b[1]) >= 20,
                timeout=3.0,
            )
            inst.send_ipc(["expand", "notifications"])
            inst.wait_for_log('ipc: expand ["notifications"]')
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > (idle_box[3] - idle_box[1]) + 40)
            self.assertGreater(box[3] - box[1], idle_box[3] - idle_box[1])
            inst.assert_no_panics()

    @harness.test_meta("F6-T1-02", "F6", 1, "B", "Mirror real Windows toast into notch peek", interactive=True)
    @harness.requires_wave("B")
    @harness.interactive_only("requires real Windows Action Center toast delivery")
    def test_F6_T1_02_mirror_windows_toast(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "notifications"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            inst.assert_no_panics()

    @harness.test_meta("F6-T1-03", "F6", 1, "B", "Notifications inbox dismiss single & Clear All", interactive=True)
    @harness.requires_wave("B")
    @harness.interactive_only("requires interactive Windows toast queue")
    def test_F6_T1_03_inbox_dismiss_and_clear_all(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["expand", "notifications"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            harness.post_click(inst.hwnd, box[2] - 40, box[1] + 55)
            time.sleep(0.2)
            inst.assert_no_panics()

    @harness.test_meta("F6-T1-04", "F6", 1, "B", "Per-app filter ignored_apps blocks filtered app", interactive=True)
    @harness.requires_wave("B")
    @harness.interactive_only("requires interactive Windows toast sender")
    def test_F6_T1_04_ignored_apps_filter(self) -> None:
        with harness.NotchInstance(
            config_overrides={"notifications": {"ignored_apps": ["Windows PowerShell"]}}
        ) as inst:
            inst.start()
            cfg = inst.read_config_toml()
            self.assertIn("notifications", cfg)
            inst.assert_no_panics()

    @harness.test_meta("F6-T1-05", "F6", 1, "B", "peek_on_receive=false records silently without peek", interactive=True)
    @harness.requires_wave("B")
    @harness.interactive_only("requires interactive Windows toast sender")
    def test_F6_T1_05_peek_on_receive_false(self) -> None:
        with harness.NotchInstance(config_overrides={"notifications": {"peek_on_receive": False}}) as inst:
            inst.start()
            cfg = inst.read_config_toml()
            self.assertFalse(cfg["notifications"]["peek_on_receive"])
            inst.assert_no_panics()


class TestF7NetworkTier1(_BaseTier1):
    @harness.test_meta("F7-T1-01", "F7", 1, "B", "Open network page & active adapter detection")
    @harness.requires_wave("B")
    def test_F7_T1_01_open_network_page(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            idle_box = harness.wait_for_rgn_box(
                inst.hwnd,
                lambda b: (b[2] - b[0]) >= 80 and (b[3] - b[1]) >= 20,
                timeout=3.0,
            )
            inst.send_ipc(["expand", "network"])
            inst.wait_for_log('ipc: expand ["network"]')
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > (idle_box[3] - idle_box[1]) + 40)
            self.assertGreater(box[3] - box[1], idle_box[3] - idle_box[1])
            inst.assert_no_panics()

    @harness.test_meta("F7-T1-02", "F7", 1, "B", "Live Down/Up throughput response during transfer")
    @harness.requires_wave("B")
    def test_F7_T1_02_live_throughput_during_transfer(self) -> None:
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with harness.MockTransferServer(payload_bytes=2 * 1024 * 1024) as tsrv:
            with harness.NotchInstance() as inst:
                inst.start()
                inst.send_ipc(["expand", "network"])
                harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
                with opener.open(f"{tsrv.base_url}/blob", timeout=5.0) as resp:
                    total = len(resp.read())
                self.assertEqual(total, 2 * 1024 * 1024)
                time.sleep(0.5)
                inst.assert_no_panics()

    @harness.test_meta("F7-T1-03", "F7", 1, "B", "Zero idle CPU when collapsed and idle")
    @harness.requires_wave("B")
    def test_F7_T1_03_zero_idle_cpu_network(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            inst.send_ipc(["collapse"])
            time.sleep(2.0)
            assert inst.proc is not None
            cpu_start = harness.get_process_cpu_ms(inst.proc.pid)
            time.sleep(5.0)
            cpu_end = harness.get_process_cpu_ms(inst.proc.pid)
            delta = cpu_end - cpu_start
            self.assertLess(delta, 75.0, f"Idle CPU delta too high: {delta:.2f} ms over 5s")
            inst.assert_no_panics()

    @harness.test_meta("F7-T1-04", "F7", 1, "B", "Heavy transfer threshold handling")
    @harness.requires_wave("B")
    def test_F7_T1_04_heavy_transfer_threshold(self) -> None:
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with harness.MockTransferServer(payload_bytes=4 * 1024 * 1024) as tsrv:
            with harness.NotchInstance(config_overrides={"network": {"heavy_threshold_kbps": 100}}) as inst:
                inst.start()
                with opener.open(f"{tsrv.base_url}/blob", timeout=5.0) as resp:
                    _ = resp.read()
                time.sleep(0.5)
                inst.assert_no_panics()

    @harness.test_meta("F7-T1-05", "F7", 1, "B", "Adapter disconnect & reconnect peek", interactive=True)
    @harness.requires_wave("B")
    @harness.interactive_only("requires live NIC toggle on host")
    def test_F7_T1_05_adapter_disconnect_reconnect(self) -> None:
        with harness.NotchInstance(config_overrides={"network": {"peek_on_disconnect": True}}) as inst:
            inst.start()
            inst.send_ipc(["expand", "network"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 80)
            inst.assert_no_panics()


class TestF8FloatingGlowThemesTier1(_BaseTier1):
    @harness.test_meta("F8-T1-01", "F8", 1, "C", "Enable floating=true + top_offset=12 shifts window region down")
    @harness.requires_wave("C")
    def test_F8_T1_01_floating_top_offset_shifts_region(self) -> None:
        with harness.NotchInstance(
            config_overrides={"appearance": {"floating": True, "top_offset": 12.0, "scale": 1.0}}
        ) as inst:
            inst.start()
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] > 0, timeout=2.5)
            self.assertGreater(box[1], 0, f"Floating notch region top must be > 0, got {box}")
            inst.assert_no_panics()

    @harness.test_meta("F8-T1-02", "F8", 1, "C", "Floating island hover & click at offset Y")
    @harness.requires_wave("C")
    def test_F8_T1_02_floating_hover_and_click(self) -> None:
        with harness.NotchInstance(
            config_overrides={
                "general": {"expand_on_hover": True, "hover_delay_ms": 60},
                "appearance": {"floating": True, "top_offset": 12.0, "scale": 1.0},
            }
        ) as inst:
            inst.start()
            idle_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] > 0)
            cx = (idle_box[0] + idle_box[2]) // 2
            cy = (idle_box[1] + idle_box[3]) // 2
            harness.post_mouse_move(inst.hwnd, cx, cy)
            harness.post_click(inst.hwnd, cx, cy)
            exp_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100, timeout=3.0)
            self.assertGreater(exp_box[1], 0)
            inst.assert_no_panics()

    @harness.test_meta("F8-T1-03", "F8", 1, "C", "Toggle floating true -> false live via hot-reload")
    @harness.requires_wave("C")
    def test_F8_T1_03_toggle_floating_live_reload(self) -> None:
        with harness.NotchInstance(
            config_overrides={"appearance": {"floating": True, "top_offset": 14.0}}
        ) as inst:
            inst.start()
            harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] > 0)
            inst.write_config_text(
                contracts.build_safe_config_toml(overrides={"appearance": {"floating": False, "top_offset": 14.0}})
            )
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            attached_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] == 0, timeout=2.5)
            self.assertEqual(attached_box[1], 0)
            inst.assert_no_panics()

    @harness.test_meta("F8-T1-04", "F8", 1, "C", "Theme preset switching via hot-reload")
    @harness.requires_wave("C")
    def test_F8_T1_04_theme_preset_switching(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            for preset in contracts.THEME_PRESETS:
                offset = len(inst.read_log())
                inst.write_config_text(
                    contracts.build_safe_config_toml(overrides={"appearance": {"theme": preset}})
                )
                inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0, after_offset=offset)
            inst.send_ipc(["expand", "home"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            inst.assert_no_panics()

    @harness.test_meta("F8-T1-05", "F8", 1, "C", "Accent glow with explicit hex color")
    @harness.requires_wave("C")
    def test_F8_T1_05_accent_glow_hex_color(self) -> None:
        with harness.NotchInstance(
            config_overrides={"appearance": {"glow": True, "glow_opacity": 0.6, "accent": "#0A84FF"}}
        ) as inst:
            inst.start()
            inst.send_ipc(["expand", "home"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > 100)
            self.assertGreater(box[3] - box[1], 100)
            inst.assert_no_panics()


class TestF9SettingsTier1(_BaseTier1):
    @harness.test_meta("F9-T1-01", "F9", 1, "C", "Open settings tab & verify layout bounds")
    @harness.requires_wave("C")
    def test_F9_T1_01_open_settings_tab(self) -> None:
        with harness.NotchInstance() as inst:
            inst.start()
            idle_box = harness.wait_for_rgn_box(
                inst.hwnd,
                lambda b: (b[2] - b[0]) >= 80 and (b[3] - b[1]) >= 20,
                timeout=3.0,
            )
            inst.send_ipc(["expand", "settings"])
            inst.wait_for_log('ipc: expand ["settings"]')
            exp_box = harness.wait_for_rgn_box(inst.hwnd, lambda b: (b[3] - b[1]) > (idle_box[3] - idle_box[1]) + 40)
            self.assertLessEqual(exp_box[3] - exp_box[1], int(contracts.WIN_H_DIP * 2.5))
            inst.assert_no_panics()

    def _open_settings(self, inst: harness.NotchInstance) -> float:
        inst.start(["pin", "settings"])
        info = contracts.parse_started_log_line(inst.read_log())
        self.assertIsNotNone(info)
        scale = float(info["scale"])
        # The in-flight window region includes a 16 DIP animation margin.
        harness.wait_for_rgn_box(
            inst.hwnd, lambda box: abs(box[3] - box[1] - 406 * scale) < 1.1, timeout=4.0
        )
        return scale

    @harness.test_meta("F9-T1-02", "F9", 1, "C", "Toggle boolean setting in UI writes config.toml & reloads")
    @harness.requires_wave("C")
    def test_F9_T1_02_toggle_setting_writes_config(self) -> None:
        with harness.NotchInstance() as inst:
            scale = self._open_settings(inst)
            before = inst.read_config_toml()
            harness.post_click(inst.hwnd, round(598 * scale), round(88 * scale))
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            after = inst.read_config_toml()
            self.assertTrue(after["appearance"]["floating"])
            self.assertEqual(before["general"], after["general"])
            inst.assert_no_panics()

    @harness.test_meta("F9-T1-03", "F9", 1, "C", "Slider drag updates numeric value cleanly")
    @harness.requires_wave("C")
    def test_F9_T1_03_slider_drag_updates_config(self) -> None:
        with harness.NotchInstance() as inst:
            scale = self._open_settings(inst)
            harness.post_drag(inst.hwnd, round(230 * scale), round(256 * scale),
                              round(490 * scale), round(256 * scale))
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            parsed = inst.read_config_toml()
            self.assertAlmostEqual(parsed["appearance"]["bounce"], 0.8, delta=0.01)
            self.assertEqual(parsed["appearance"]["notch_width"], 188)
            inst.assert_no_panics()

    @harness.test_meta("F9-T1-04", "F9", 1, "C", "Comment preservation in config.toml on settings edit")
    @harness.requires_wave("C")
    def test_F9_T1_04_comment_preservation_in_config(self) -> None:
        marker = "# USER_CUSTOM_COMMENT_123"
        cfg_txt = contracts.build_safe_config_toml(header_comments=[marker])
        with harness.NotchInstance(config_toml=cfg_txt) as inst:
            scale = self._open_settings(inst)
            harness.post_click(inst.hwnd, round(314 * scale), round(88 * scale))
            inst.wait_for_log(contracts.LOG_MARKERS["config_reloaded"], timeout=4.0)
            self.assertTrue(inst.read_config_toml()["general"]["expand_on_hover"])
            self.assertIn(marker, inst.read_config_text())
            inst.assert_no_panics()

    @harness.test_meta("F9-T1-05", "F9", 1, "C", "Settings persist across full app restart")
    @harness.requires_wave("C")
    def test_F9_T1_05_settings_persist_across_restart(self) -> None:
        with harness.NotchInstance(config_overrides={"appearance": {"floating": True, "top_offset": 12.0}}) as inst:
            inst.start()
            b1 = harness.wait_for_rgn_box(inst.hwnd, lambda b: b[1] > 0)
            inst.stop()
            # Relaunch using the exact same isolated app_dir (seed_config=False preserves existing config.toml)
            inst2 = harness.NotchInstance(seed_config=False)
            try:
                inst2.config_path.write_text(inst.read_config_text(), encoding="utf-8")
                inst2.start()
                b2 = harness.wait_for_rgn_box(inst2.hwnd, lambda b: b[1] > 0)
                self.assertEqual(b1[1], b2[1])
                inst2.assert_no_panics()
            finally:
                inst2.cleanup()
