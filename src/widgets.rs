//! Tiny topmost tool windows. Share the app's message loop and module state.
use crate::{
    gfx::{Gfx, Painter, Res},
    host::Host,
    modules::media::Skin,
    ui::Input,
    util::{wide, Rect},
};
use windows::Win32::Graphics::Dwm::DWMWA_USE_HOSTBACKDROPBRUSH;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
const WIDTH: f32 = 400.;
const HEIGHT: f32 = 204.;
struct Surface {
    host: Host,
    res: Res,
    software: bool,
}

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, FillRect, GetStockObject, SetBkColor, SetDCBrushColor, SetTextColor, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DC_BRUSH, DEFAULT_CHARSET, DEFAULT_GUI_FONT, HBRUSH, HDC, HFONT, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const PAGES: [&str; 3] = ["media", "timer", "notes"];
pub struct Widget {
    pub page: &'static str,
    hwnd: HWND,
    label: HWND,
    previous: String,
    font: HFONT,
    scale: f32,
    surface: Option<Box<Surface>>,
    input: Input,
    light: crate::gfx::GlassLight,
}
impl Drop for Widget {
    fn drop(&mut self) {
        self.invalidate();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
        }
    }
}
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if matches!(msg, WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP | WM_CAPTURECHANGED | WM_NCHITTEST | 0x02a3) {
        if let Some(Some(result)) = crate::window::with_app(|a| a.widget_input(hwnd, msg, lp)) {
            return result;
        }
    }
    // D2D owns every pixel of the captionless player, including the transparent corners.
    if msg == WM_ERASEBKGND && (GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION.0) == 0 {
        return LRESULT(1);
    }
    if matches!(msg, WM_ERASEBKGND | WM_CTLCOLORSTATIC) {
        let dc = HDC(wp.0 as _);
        let bg = COLORREF(0x00211c1b);
        let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
        SetDCBrushColor(dc, bg);
        if msg == WM_CTLCOLORSTATIC {
            SetTextColor(dc, COLORREF(0x00fafafa));
            SetBkColor(dc, bg);
            return LRESULT(brush.0 as isize);
        }
        let mut rect = RECT::default();
        let _ = GetClientRect(hwnd, &mut rect);
        FillRect(dc, &rect, brush);
        return LRESULT(1);
    }
    if msg == WM_CLOSE {
        crate::window::with_app(|a| a.close_widget(hwnd));
        return LRESULT(0);
    }
    if msg == WM_COMMAND {
        let (verb, page) = match wp.0 & 65535 {
            1 => ("prev", ""),
            2 => ("playpause", ""),
            3 => ("next", ""),
            4 => ("widget-pause", ""),
            5 => ("expand", "timer"),
            6 => ("expand", "notes"),
            7 => ("expand", "media"),
            _ => return LRESULT(0),
        };
        crate::window::with_app(|a| a.on_ipc(vec![verb.into(), page.into()]));
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}
impl Widget {
    pub fn matches(&self, h: HWND) -> bool {
        self.hwnd == h
    }
    pub fn open(index: usize, scale: f32, software: bool) -> windows::core::Result<Self> {
        unsafe {
            let instance = GetModuleHandleW(None)?;
            let class = w!("DynamicNotch.Widget");
            let wc = WNDCLASSW {
                hInstance: instance.into(),
                lpszClassName: class,
                lpfnWndProc: Some(proc),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let px = |x: i32| (x as f32 * scale.clamp(1., 2.)).round() as i32;
            let title = wide(["Music", "Timer", "Quick notes"][index]);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | if index == 0 { crate::window::target_style(software) } else { WINDOW_EX_STYLE(0) },
                class,
                PCWSTR(title.as_ptr()),
                if index == 0 { WS_POPUP } else { WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN },
                px(36),
                px(65 + index as i32 * 150 + if index == 0 { 0 } else { 65 }),
                px(if index == 0 { WIDTH as i32 } else { 364 }),
                px(if index == 0 { HEIGHT as i32 } else { 142 }),
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            let dark = 1u32;
            if index == 0 {
                let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &dark as *const _ as _, 4);
                return Ok(Self {
                    page: PAGES[index],
                    hwnd,
                    label: HWND::default(),
                    previous: String::new(),
                    font: HFONT::default(),
                    scale: scale.clamp(1., 2.),
                    surface: None,
                    input: Input::default(),
                    light: Default::default(),
                });
            }
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
            let font = CreateFontW(
                -px(13),
                0,
                0,
                0,
                500,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let mut widget = Self {
                page: PAGES[index],
                hwnd,
                label: HWND::default(),
                previous: String::new(),
                font,
                scale,
                surface: None,
                input: Input::default(),
                light: Default::default(),
            };
            let display_font = if font.is_invalid() { GetStockObject(DEFAULT_GUI_FONT).0 } else { font.0 };
            let child = |class: PCWSTR, text: &str, id: usize, x: i32, y: i32, width: i32, height: i32| {
                let text = wide(text);
                let control = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    class,
                    PCWSTR(text.as_ptr()),
                    WS_CHILD | WS_VISIBLE | if id == 0 { WINDOW_STYLE(0x80) } else { WINDOW_STYLE(0) },
                    px(x),
                    px(y),
                    px(width),
                    px(height),
                    Some(hwnd),
                    Some(HMENU(id as _)),
                    Some(instance.into()),
                    None,
                )?;
                SendMessageW(control, WM_SETFONT, Some(WPARAM(display_font as usize)), Some(LPARAM(1)));
                Ok::<_, windows::core::Error>(control)
            };
            widget.label = child(w!("STATIC"), "", 0, 12, 8, 324, 50)?;
            let buttons: &[(usize, &str)] = match index {
                1 => &[(4, "Pause / resume"), (5, "Open timer")],
                _ => &[(6, "Edit notes")],
            };
            let width = 328 / buttons.len() as i32;
            for (i, (id, text)) in buttons.iter().enumerate() {
                child(w!("BUTTON"), text, *id, 10 + i as i32 * width, 62, width - 4, 28)?;
            }
            Ok(widget)
        }
    }
    pub fn mouse(&mut self, msg: u32, lp: LPARAM) -> Option<LRESULT> {
        if self.page != "media" {
            return None;
        }
        let mut x = (lp.0 as i16) as f32;
        let mut y = ((lp.0 >> 16) as i16) as f32;
        unsafe {
            if msg == WM_NCHITTEST {
                let mut rect = RECT::default();
                GetWindowRect(self.hwnd, &mut rect).ok()?;
                x -= rect.left as f32;
                y -= rect.top as f32;
                return Some(LRESULT(
                    if y < 36. * self.scale && x > 43. * self.scale && x < (WIDTH - 43.) * self.scale {
                        HTCAPTION
                    } else {
                        HTCLIENT
                    } as isize,
                ));
            }
            let pos = (x / self.scale, y / self.scale);
            match msg {
                WM_MOUSEMOVE => {
                    if self.input.mouse.is_none() {
                        let mut t = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as _,
                            dwFlags: TME_LEAVE,
                            hwndTrack: self.hwnd,
                            ..Default::default()
                        };
                        let _ = TrackMouseEvent(&mut t);
                    }
                    self.input.mouse = Some(pos);
                }
                0x02a3 => self.input.mouse = None,
                WM_LBUTTONDOWN => {
                    SetCapture(self.hwnd);
                    self.input.down = Some(pos);
                    self.input.mouse = Some(pos);
                }
                WM_LBUTTONUP => {
                    // ReleaseCapture can synchronously dispatch WM_CAPTURECHANGED.
                    self.input.click = self.input.down.take().map(|d| (d, pos));
                    let _ = ReleaseCapture();
                    self.input.mouse = Some(pos);
                }
                WM_CAPTURECHANGED => self.input.down = None,
                _ => return None,
            }
        }
        Some(LRESULT(0))
    }
    pub fn invalidate(&mut self) {
        self.surface = None;
    }
    pub fn paint(
        &mut self,
        gfx: &Gfx,
        skin: Skin,
        blur: bool,
        ap: &crate::config::Appearance,
        draw: impl FnOnce(&mut Painter, &Input, Rect),
    ) -> windows::core::Result<bool> {
        let software = gfx.gpu.is_none();
        let scale = self.scale;
        let (w, h) = ((WIDTH * scale).round() as i32, (HEIGHT * scale).round() as i32);
        if self.surface.as_ref().is_none_or(|s| s.software != software) {
            self.invalidate();
            crate::window::renderer_style(self.hwnd, software);
            let host = Host::new(self.hwnd, gfx, w, h)?;
            let res = Res::new(host.resource_target(gfx)?)?;
            self.surface = Some(Box::new(Surface { host, res, software }));
        }
        let surface = self.surface.as_mut().unwrap();
        let radius = 28.;
        let blur = blur && !software;
        let liquid = ap.material() == crate::config::Material::Liquid;
        let opacity = ap.expanded_opacity;
        let r = Rect::new(0., 0., WIDTH, HEIGHT);
        let (light, moving) = self.light.sample(
            std::time::Instant::now(),
            r,
            self.input.mouse,
            liquid && blur && ap.pointer_light && !ap.reduced_motion && ap.reflections > 0.,
        );
        let glint = if ap.pointer_light { light } else { Default::default() };
        let ready = surface.host.set_backdrop(
            Rect::new(0., 0., w as f32, h as f32),
            radius * scale,
            if blur { 1. } else { 0. },
            true,
            crate::host::Backdrop::for_surface(ap),
            glint.edge(r, ap.reflections),
        );
        let blur = blur && ready;
        let (dc, off) = surface.host.begin_draw()?;
        let mut p = Painter::new(dc, gfx, &mut surface.res, scale, off.x as f32, off.y as f32);
        p.clear();
        if blur {
            p.magnet = light;
        }
        if liquid {
            p.fill_rounded(r, radius, crate::gfx::liquid_surface(skin.tint, opacity, if blur { 1. } else { 0. }));
            p.liquid_rim(r, radius, true, skin.tint, ap.reflections, glint);
        } else {
            p.fill_rounded(r, radius, skin.surface(blur, opacity));
            skin.rim(&p, r, radius, true, 1.);
        }
        draw(&mut p, &self.input, r);
        self.input.click = None;
        surface.res.end_frame();
        surface.host.end_draw()?;
        Ok(moving)
    }
    pub fn update(&mut self, value: String, visible: bool) {
        unsafe {
            if !visible {
                self.input = Input::default();
                self.invalidate();
            }
            if self.previous != value {
                let _ = SetWindowTextW(self.label, PCWSTR(wide(&value).as_ptr()));
                self.previous = value;
            }
            if IsWindowVisible(self.hwnd).as_bool() != visible {
                let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }
}
