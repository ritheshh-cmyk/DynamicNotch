"""Run with python -m unittest discover -s tests_e2e -p test_pin.py."""

import time
import unittest

import contracts
import harness


class PinTests(unittest.TestCase):
    def test_restart_restores_editor_without_taking_focus(self):
        with harness.NotchInstance(config_overrides={
            "modules": {"weather": False, "notifications": False, "media": False},
        }) as inst:
            inst.start(["pin", "settings"])
            inst.send_ipc(["expand", "notes"])
            state = inst.app_dir / "pinned-page"
            self.assertEqual(state.read_text(), "notes")
            inst.stop()
            inst.start()
            inst.wait_for_log("restored pin: notes")
            self.assertTrue(harness.has_noactivate(inst.hwnd))
            inst.send_ipc(["collapse"])
            self.assertFalse(state.exists())
            inst.assert_no_panics()

    def test_more_performance_and_backup(self):
        with harness.NotchInstance(config_overrides={
            "appearance": {"reduced_motion": True},
            "modules": {"weather": False, "notifications": False, "clipboard": False},
        }) as inst:
            inst.start(["pin", "settings"])
            scale = float(contracts.parse_started_log_line(inst.read_log())["scale"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: abs(b[3] - b[1] - 406 * scale) < 1.1, timeout=4)

            def click(x, y):
                harness.post_click(inst.hwnd, round(x * scale), round(y * scale))
                time.sleep(0.22)

            click(575, 57)  # More
            click(170, 128)  # Performance
            click(540, 136)  # Ultra-light
            self.assertTrue(inst.read_config_toml()["general"]["ultra_light"])
            click(70, 91)  # Back
            click(170, 221)  # Backup
            click(260, 193)
            click(260, 193)
            self.assertTrue((inst.app_dir / "settings-export.toml").exists())
            inst.send_ipc(["expand", "timer"])
            inst.assert_no_panics()

    def test_preferences_and_dashboard_drag(self):
        with harness.NotchInstance(config_overrides={
            "appearance": {"reduced_motion": True},
            "modules": {"weather": False, "notifications": False, "media": False},
        }) as inst:
            inst.start(["pin", "settings"])
            scale = float(contracts.parse_started_log_line(inst.read_log())["scale"])
            harness.wait_for_rgn_box(inst.hwnd, lambda b: abs(b[3] - b[1] - 406 * scale) < 1.1, timeout=4)
            def click(x, y):
                harness.post_click(inst.hwnd, round(x * scale), round(y * scale))
                time.sleep(0.15)
            click(207, 57)
            click(260, 93)
            self.assertTrue(inst.read_config_toml()["general"]["lightweight"])
            click(302, 57)
            harness.post_drag(inst.hwnd, round(175*scale), round(155*scale), round(415*scale), round(155*scale))
            time.sleep(0.2)
            self.assertEqual(inst.read_config_toml()["general"]["home_order"][:2], ["downloads", "timer"])
            click(397, 57)
            before = inst.read_config_toml()["modules"].get("timer", True)
            click(430, 88)
            self.assertEqual(inst.read_config_toml()["modules"]["timer"], not before)
            click(489, 57)
            click(348, 371)
            self.assertIn(0, inst.read_config_toml()["general"]["monitor_offsets"].values())
            inst.assert_no_panics()

    def test_scale_and_disabled_pin_fallback(self):
        for scale_request in (1.0, 1.25, 1.5, 2.0, 2.5):
            with self.subTest(scale=scale_request), harness.NotchInstance(
                config_overrides={
                    "appearance": {"scale": scale_request, "reduced_motion": True},
                    "modules": {"notes": False, "notifications": False, "weather": False,
                                "clipboard": False, "media": False},
                },
                pre_files={"pinned-page": "notes"},
            ) as inst:
                inst.start()
                inst.wait_for_log("restored pin: home")
                info = contracts.parse_started_log_line(inst.read_log())
                scale = float(info["scale"])
                self.assertGreater(scale, 0)
                self.assertTrue(harness.has_noactivate(inst.hwnd))
                inst.send_ipc(["expand", "settings"])
                box = harness.wait_for_rgn_box(
                    inst.hwnd, lambda b: abs(b[3] - b[1] - 406 * scale) < 1.1, timeout=4
                )
                self.assertAlmostEqual(box[2] - box[0], 624 * scale, delta=2)
                self.assertEqual((inst.app_dir / "pinned-page").read_text(), "settings")
                inst.assert_no_panics()

    def test_pin_survives_navigation_and_reload_then_unpins(self):
        with harness.NotchInstance(config_overrides={
            "appearance": {"expanded_width": 420},
            "modules": {"weather": False, "notifications": False, "media": False},
        }) as inst:
            inst.start(["pin", "settings"])
            inst.wait_for_log('ipc: pin ["settings"]')
            scale = float(contracts.parse_started_log_line(inst.read_log())["scale"])
            box = harness.wait_for_rgn_box(inst.hwnd, lambda b: abs(b[3] - b[1] - 406 * scale) < 1.1, timeout=4)
            height = box[3] - box[1]
            self.assertGreater(height, 300)
            self.assertEqual(inst.send_ipc(["expand", "all"]), 1)
            harness.wait_for_rgn_box(inst.hwnd, lambda b: abs(b[3] - b[1] - 286 * scale) < 1.1, timeout=4)
            inst.send_ipc(["reload"])
            # Stay open past the normal eight-second unattended timeout.
            time.sleep(9)
            _, box = harness.get_window_rgn_box(inst.hwnd)
            self.assertGreater(box[3] - box[1], height * 0.6)
            self.assertLess(box[3] - box[1], height * 0.8)
            inst.send_ipc(["unpin"])
            harness.wait_for_rgn_box(inst.hwnd, lambda r: r[3] - r[1] < height * 0.25, timeout=11)
            inst.assert_no_panics()

    def test_narrow_and_default_pages_restore_focus(self):
        for width in (420, 600):
            with self.subTest(width=width), harness.NotchInstance(config_overrides={
                "appearance": {"expanded_width": width},
                "modules": {"weather": False, "notifications": False},
            }) as inst:
                inst.start(["pin", "all"])
                scale = float(contracts.parse_started_log_line(inst.read_log())["scale"])
                # Height includes both the navigation row and the bottom padding.
                pages = [
                    ("all", 286), ("timer", 358 if width == 420 else 232),
                    ("controls", 250), ("network", 222), ("notes", 204),
                    ("tools", 218), ("settings", 406),
                ]
                for page, height in pages:
                    if page != "all":
                        self.assertEqual(inst.send_ipc(["expand", page]), 1)
                    box = harness.wait_for_rgn_box(
                        inst.hwnd, lambda b: abs(b[3] - b[1] - height * scale) < 1.1, timeout=4
                    )
                    self.assertAlmostEqual(box[2] - box[0], (width + 24) * scale, delta=2)
                    self.assertEqual(harness.has_noactivate(inst.hwnd), page not in {"notes", "tools"}, page)
                inst.assert_no_panics()
