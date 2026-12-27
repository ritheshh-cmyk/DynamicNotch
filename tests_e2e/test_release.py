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
