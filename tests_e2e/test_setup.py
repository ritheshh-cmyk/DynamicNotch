"""Local release smoke tests. All input is sent directly to the test window."""

import json
import time
import unittest

import contracts
import harness


class SetupTests(unittest.TestCase):
    def start_panel(self, page, height):
        inst = self.enterContext(harness.NotchInstance(config_overrides={
            "appearance": {"reduced_motion": True},
            "modules": {"weather": False, "notifications": False, "clipboard": False},
        }))
        inst.start(["pin", page])
        scale = float(contracts.parse_started_log_line(inst.read_log())["scale"])
        harness.wait_for_rgn_box(inst.hwnd, lambda b: abs(b[3] - b[1] - height * scale) < 1.1, timeout=5)

        def click(x, y):
            harness.post_click(inst.hwnd, round(x * scale), round(y * scale))
            time.sleep(0.2)
        return inst, click

    def test_welcome_on_first_launch_only(self):
        with harness.NotchInstance(seed_config=False) as inst:
            inst.start()
            inst.wait_for_log("ipc: welcome")
            self.assertTrue(inst.config_path.exists())
            inst.stop()
            before = inst.read_log().count("ipc: welcome")
            inst.start()
            time.sleep(0.4)
            self.assertLessEqual(inst.read_log().count("ipc: welcome"), before)
            inst.assert_no_panics()

    def test_shortcut_editor(self):
        inst, click = self.start_panel("settings", 406)
        click(575, 57)  # More
        click(480, 172)  # Shortcuts
        click(480, 242)  # Selection
        harness.post_text(inst.hwnd, "Ctrl+Alt+Q")
        harness.post_key(inst.hwnd, 13)
        time.sleep(0.4)
        self.assertEqual(inst.read_config_toml()["hotkeys"].get("selection"), "Ctrl+Alt+Q")
        inst.assert_no_panics()

    def test_save_developer_draft_without_sending(self):
        inst, click = self.start_panel("ai", 236)
        click(100, 68)
        harness.post_text(inst.hwnd, "sample error")
        time.sleep(0.2)
        click(350, 138)  # Code
        click(120, 138)  # Debug
        click(230, 138)  # Save draft
        prompts = json.loads((inst.app_dir / "prompts.json").read_text(encoding="utf-8"))
        self.assertIn("Diagnose", prompts[0])
        self.assertIn("sample error", prompts[0])
        self.assertNotIn("sample error", inst.read_log())
        inst.assert_no_panics()

    def test_devices_without_power_actions(self):
        inst, click = self.start_panel("controls", 250)
        click(582, 60)
        scale = float(contracts.parse_started_log_line(inst.read_log())["scale"])
        harness.wait_for_rgn_box(inst.hwnd, lambda b: abs(b[3] - b[1] - 370 * scale) < 1.1, timeout=5)
        click(102, 63)
        harness.wait_for_rgn_box(inst.hwnd, lambda b: abs(b[3] - b[1] - 250 * scale) < 1.1, timeout=5)
        inst.assert_no_panics()
