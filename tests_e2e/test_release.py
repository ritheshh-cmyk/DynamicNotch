"""Release UI regression tests. No radio, volume or recording changes."""
import time
import unittest

import contracts
import harness


class ReleaseTests(unittest.TestCase):
    def panel(self, page="settings", scale=1, light=True):
        inst = self.enterContext(harness.NotchInstance(stage_exe=True, config_overrides={
            "general": {"lightweight": light},
            "appearance": {"reduced_motion": True, "scale": scale},
            "modules": {"weather": False, "notifications": False, "clipboard": False},
        }))
        inst.start(["pin", page])
        self.dpi = float(contracts.parse_started_log_line(inst.read_log())["scale"])
        self.inst = inst
        self.addCleanup(self.render_ok)
        self.height(406 if page == "settings" else 274)
        return inst

    def height(self, dips):
        harness.wait_for_rgn_box(self.inst.hwnd, lambda b: abs(b[3]-b[1]-dips*self.dpi)<1.2, timeout=5)

    def click(self,x,y):
        harness.post_click(self.inst.hwnd,round(x*self.dpi),round(y*self.dpi))
        time.sleep(0.24)

    def render_ok(self):
        self.inst.assert_no_panics()
        for failure in ["Draw failed", "surface resize failed", "renderer change failed", "widget unavailable"]:
            self.assertNotIn(failure,self.inst.read_log())

    def test_smart_desktop_snooze_and_resume(self):
        inst = self.enterContext(harness.NotchInstance(stage_exe=True, config_overrides={
            "general": {"lightweight": True, "ultra_light": True, "idle_style": "hidden",
                        "quiet_hours": False, "expand_on_hover": False, "check_updates": False},
            "appearance": {"scale": 1.0, "expanded_width": 600.0, "reduced_motion": True, "floating": False},
            "modules": {"media": False, "notifications": False, "weather": False, "clipboard": False},
        }))
        self.inst = inst
        self.addCleanup(self.render_ok)
        inst.start(["pin", "settings"])
        self.dpi = float(contracts.parse_started_log_line(inst.read_log())["scale"])
        self.height(406)
        self.click(575, 57)
        self.click(543, 88)
        self.click(122, 145)
        inst.send_ipc(["collapse"])
        self.height(5)
        offset = len(inst.read_log())
        inst.send_ipc(["notify", "Snoozed", "Test"])
        time.sleep(0.5)
        self.assertNotIn("mode Peek", inst.read_log()[offset:])
        self.height(5)
        inst.send_ipc(["pin", "settings"])
        self.height(406)
        self.click(548, 145)
        inst.send_ipc(["collapse"])
        self.height(5)
        inst.send_ipc(["notify", "Resumed", "Test"])
        inst.wait_for_log("mode Peek", after_offset=offset)

    def test_smart_desktop_schedule_and_app_rules(self):
        inst = self.panel()
        self.click(575, 57)
        self.click(543, 88)
        self.click(155, 187)
        self.click(329, 223)
        self.click(369, 223)
        g = inst.read_config_toml()["general"]
        self.assertTrue(g["quiet_hours"])
        self.assertEqual((g["quiet_start"], g["quiet_end"]), (23, 6))
        self.click(161, 262)
        self.assertTrue(inst.read_config_toml()["general"]["quiet_capture"])
        self.click(320, 302)
        # A synthetic rule avoids depending on a particular foreground program.
        before = inst.read_config_text()
        section = "[general]"
        seeded = before.replace(section, section+'\nprivate_apps = ["test-private-player.exe"]', 1)
        offset = len(inst.read_log())
        inst.write_config_text(seeded)
        inst.wait_for_log("config reloaded", after_offset=offset)
        time.sleep(.4)
        self.click(575, 209)
        self.assertEqual(inst.read_config_toml()["general"]["private_apps"], [])
        self.assertFalse(inst.read_config_toml()["general"].get("presentation", False))

    def test_update_preferences_are_consistent(self):
        inst = self.panel()
        # Avoid making a live GitHub request when the switches are exercised.
        (inst.app_dir / "last-update-check").touch()
        self.click(575, 57)
        self.click(161, 270)
        self.click(230, 213)
        general = inst.read_config_toml()["general"]
        self.assertTrue(general["install_updates"])
        self.assertTrue(general["check_updates"])
        self.click(223, 176)
        general = inst.read_config_toml()["general"]
        self.assertFalse(general["check_updates"])
        self.assertFalse(general["install_updates"])

    def test_surface_selection_and_restart(self):
        inst = self.panel(light=False)
        def surface(x, blur, liquid):
            self.click(x, 90)
            ap = inst.read_config_toml()["appearance"]
            self.assertEqual(ap.get("blur", True), blur)
            self.assertEqual(ap.get("liquid_glass", False), liquid)
        surface(550, True, True)
        surface(245, False, True)
        surface(395, True, False)
        surface(245, False, False)
        surface(550, True, True)
        inst.stop()
        inst.start(["pin","settings"])
        self.height(406)
        self.assertTrue(inst.read_config_toml()["appearance"]["liquid_glass"])
        self.click(210,57)
        self.click(260,93)
        cfg = inst.read_config_toml()
        self.assertTrue(cfg["general"]["lightweight"])
        self.assertTrue(cfg["appearance"]["liquid_glass"])
        self.click(110,57)
        surface(395, True, False)

    def test_glass_profiles_and_tuning(self):
        inst = self.panel()
        self.click(345, 289)  # Style > Glass settings
        for x, quality in [(350, "adaptive"), (151, "lite"), (540, "premium")]:
            self.click(x, 129)
            ap = inst.read_config_toml()["appearance"]
            self.assertEqual(ap["glass_quality"], quality)
            self.assertTrue(ap["liquid_glass"])
            self.assertEqual(bool(harness._u32.GetWindowLongW(inst.hwnd, -20) & 0x80000), quality == "lite")
            self.assertTrue(inst.read_config_toml()["general"]["lightweight"])

        # Drag across several filter radii. Only the release may touch the file.
        before = inst.read_config_text()
        start = harness._make_lparam(round(300*self.dpi), round(194*self.dpi))
        end = harness._make_lparam(round(468*self.dpi), round(194*self.dpi))
        harness._u32.PostMessageW(inst.hwnd, harness.WM_LBUTTONDOWN, 1, start)
        try:
            harness._u32.PostMessageW(inst.hwnd, harness.WM_MOUSEMOVE, 1, end)
            inst.wait_for_log("backdrop: Some(Liquid { radius: 12,")
            self.assertEqual(inst.read_config_text(), before)
        finally:
            harness._u32.PostMessageW(inst.hwnd, harness.WM_LBUTTONUP, 0, end)
        time.sleep(0.3)
        self.assertEqual(inst.read_config_toml()["appearance"]["glass_blur"], 12)
        for y in [194, 230, 266, 302]:
            self.click(381, y)
        self.click(300, 338)
        ap = inst.read_config_toml()["appearance"]
        self.assertAlmostEqual(ap["glass_blur"], 9, delta=1)
        self.assertAlmostEqual(ap["expanded_opacity"], 0.60, delta=0.01)
        self.assertAlmostEqual(ap["reflections"], 0.50, delta=0.01)
        self.assertAlmostEqual(ap["bounce"], 0.50, delta=0.01)
        self.assertFalse(ap["pointer_light"])
        self.click(350, 129)
        inst.stop()
        inst.start(["pin", "settings"])
        self.height(406)
        self.assertEqual(inst.read_config_toml()["appearance"]["glass_quality"], "adaptive")
        self.assertFalse(harness._u32.GetWindowLongW(inst.hwnd, -20) & 0x80000)

    def test_glass_finishes_and_effects(self):
        inst = self.panel(light=False)
        self.click(345, 289)
        for x, values in [
            (125, (5, 0.75, 0.70)), (236, (15, 0.70, 0.48)), (350, (8, 0.88, 0.36)),
            (461, (11, 1.0, 0.20)), (575, (2, 0.24, 0.84)),
        ]:
            self.click(x, 162)
            ap = inst.read_config_toml()["appearance"]
            self.assertTrue(ap["liquid_glass"])
            self.assertEqual((ap["glass_blur"], ap["expanded_opacity"], ap["reflections"]), values)
        self.click(555, 338)  # Effects
        for y, key in [(134, "auto_contrast"), (212, "lens"), (290, "magnetic_controls")]:
            self.click(320, y)
            self.assertFalse(inst.read_config_toml()["appearance"][key])
        self.click(108, 88)  # Back to Glass
        self.click(125, 162)
        ap = inst.read_config_toml()["appearance"]
        self.assertFalse(ap["auto_contrast"])
        self.assertFalse(ap["lens"])
        self.assertFalse(ap["magnetic_controls"])
        self.assertEqual(ap["glass_blur"], 5)
        inst.stop()
        inst.start(["pin", "settings"])
        self.height(406)
        self.assertIn("contrast: false, lens: false", inst.read_log())

    def test_notification_to_page_keeps_backdrop(self):
        inst = self.enterContext(harness.NotchInstance(stage_exe=True, config_overrides={
            "general": {"lightweight": True, "ultra_light": True, "idle_style": "hidden",
                        "expand_on_hover": False, "quiet_hours": False, "battery_saver": False},
            "appearance": {"liquid_glass": True, "blur": True, "floating": True,
                           "top_offset": 12, "glass_quality": "adaptive", "reduced_motion": False},
            "modules": {"media": False, "weather": False, "notifications": False, "clipboard": False},
        }))
        self.inst = inst
        self.addCleanup(self.render_ok)
        inst.start(["notify", "Glass test", "Banner"])
        self.dpi = float(contracts.parse_started_log_line(inst.read_log())["scale"])
        inst.wait_for_log("mode Peek")
        offset = len(inst.read_log())
        inst.send_ipc(["pin", "settings"])
        self.height(406)
        inst.send_ipc(["pin", "notes"])
        time.sleep(0.12)
        inst.send_ipc(["pin", "settings"])
        self.height(406)
        self.assertNotIn("backdrop: None", inst.read_log()[offset:])
        left, top, right, bottom = harness.get_window_rect(inst.hwnd)
        self.assertGreaterEqual(bottom-top, 418*self.dpi-1)

    def test_adaptive_hidden_releases_and_restores(self):
        inst = self.enterContext(harness.NotchInstance(stage_exe=True, config_overrides={
            "general": {"lightweight": True, "ultra_light": True, "idle_style": "hidden",
                        "expand_on_hover": False, "battery_saver": False},
            "appearance": {"liquid_glass": True, "blur": True, "glass_quality": "adaptive",
                           "reduced_motion": False},
            "modules": {"media": False, "weather": False, "notifications": False, "clipboard": False},
        }))
        self.inst = inst
        self.addCleanup(self.render_ok)
        inst.start(["pin", "settings"])
        self.dpi = float(contracts.parse_started_log_line(inst.read_log())["scale"])
        self.height(406)
        def assert_window_fits():
            left, top, right, bottom = harness.get_window_rect(inst.hwnd)
            self.assertGreaterEqual(bottom-top, 406*self.dpi-1)
            self.assertGreaterEqual(right-left, 600*self.dpi-1)
        assert_window_fits()
        self.assertIn("backdrop: Some(Liquid { radius: 5,", inst.read_log())
        inst.send_ipc(["collapse"])
        self.height(5)
        inst.wait_for_log("renderer: software=true", timeout=6)
        self.assertTrue(harness._u32.GetWindowLongW(inst.hwnd, -20) & 0x80000)
        inst.send_ipc(["pin", "settings"])
        self.height(406)
        self.assertFalse(harness._u32.GetWindowLongW(inst.hwnd, -20) & 0x80000)
        assert_window_fits()
        self.assertEqual(inst.read_log().count("backdrop: Some(Liquid { radius: 5,"), 2)

    def test_audio_pages(self):
        inst = self.panel("media")
        self.click(450, 235)  # output
        self.click(228, 63)  # mixer
        self.click(346, 63)  # EQ
        self.click(458, 63)  # refresh
        self.click(569, 63)  # return to player
        self.click(345, 235)  # local lyrics only
        self.assertIsNone(inst.proc.poll())

    def test_detached_music_open_main_and_close(self):
        inst = self.panel(scale=1.5)
        self.assertEqual(inst.send_ipc(["widget", "media"]), 1)
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            widget = harness.find_window_for_pid(inst.proc.pid, "DynamicNotch.Widget")
            if widget and harness._u32.IsWindowVisible(widget):
                break
            time.sleep(0.04)
        else:
            self.fail("Music window was not shown")
        self.assertTrue(harness.has_noactivate(widget))
        self.assertTrue(harness.has_topmost(widget))
        x, y, right, bottom = harness.get_window_rect(widget)
        # Match Rust f32::round on a DPI boundary such as 204 * 1.875 = 382.5.
        scale = max(1.0, min(self.dpi, 2.0))
        self.assertEqual((right-x, bottom-y), (int(400*scale+0.5), int(204*scale+0.5)))
        harness.post_click(widget, round(23*scale), round(20*scale))
        self.height(274)
        harness.post_click(widget, round(375*scale), round(20*scale))
        deadline = time.monotonic() + 3
        while harness._u32.IsWindowVisible(widget) and time.monotonic() < deadline:
            time.sleep(0.04)
        self.assertFalse(harness._u32.IsWindowVisible(widget))
        self.assertIsNone(inst.proc.poll())

    def test_three_independent_windows_and_presentation(self):
        inst = self.panel()
        def visible():
            wins = []
            @harness._WNDENUMPROC
            def collect(hwnd, _data):
                if harness.get_window_pid(hwnd) == inst.proc.pid and hwnd != inst.hwnd and harness._u32.IsWindowVisible(hwnd):
                    wins.append(hwnd)
                return True
            harness._u32.EnumWindows(collect,0)
            return set(wins)
        baseline = visible()
        for name in ("notes","timer","media"):
            self.assertEqual(inst.send_ipc(["widget", name]),1)
        time.sleep(0.5)
        windows = visible() - baseline
        self.assertEqual(len(windows),3)
        self.click(570,57)
        self.click(478,129)
        self.click(283,364)
        self.assertTrue(inst.read_config_toml()["general"]["presentation"])
        self.assertFalse(visible() & windows)
        self.click(283,364)
        self.assertEqual(visible() & windows,windows)
        for h in windows:
            harness._u32.PostMessageW(h,0x10,0,0)
        time.sleep(0.3)
        self.assertFalse(visible() & windows)
        self.assertIsNone(inst.proc.poll())

    def test_repeated_backend_changes(self):
        inst=self.panel()
        self.click(209,57)
        for light in [False, True, False, True]:
            self.click(260,93)
            time.sleep(0.3)
            self.assertEqual(inst.read_config_toml()["general"]["lightweight"],light)
            self.assertEqual(bool(harness._u32.GetWindowLongW(inst.hwnd,-20)&0x80000),light)
            self.height(406)
        inst.send_ipc(["collapse"])
        harness.wait_for_rgn_box(inst.hwnd,lambda b:b[3]-b[1]<self.dpi*85,timeout=4)
        inst.send_ipc(["pin","settings"])
        self.height(406)

    def test_gradient_and_module_activity(self):
        inst=self.panel(scale=1.5)
        self.click(575,57)
        self.click(475,125)
        self.click(472,171)
        self.assertEqual(inst.read_config_toml()["general"]["gradient"],"#8452DB")
        self.click(100,90)
        self.click(172,126)
        self.click(330,355)
        self.click(500,358)
        self.click(100,90)
        self.assertIsNone(inst.proc.poll())
