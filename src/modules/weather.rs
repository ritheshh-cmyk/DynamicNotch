//! Live weather via keyless Open-Meteo (`https://api.open-meteo.com/v1/forecast`),
//! displayed on the Home Clock Card and refreshed every `refresh_mins` minutes
//! (default 30 min) with zero busy polling.

use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::{Cx, Indicator, Module, ModuleId, SystemEvent};
use crate::bus::Bus;
use crate::config::WeatherCfg;
use crate::gfx::Icon;
use crate::sys::http::{self, Timeouts};
use crate::util::palette;

const ID: ModuleId = "weather";

#[derive(Clone, Debug)]
pub struct WeatherReading {
    pub temp: f32,
    pub unit_symbol: &'static str,
    pub condition: &'static str,
}

impl WeatherReading {
    pub fn summary(&self) -> String {
        format!("{:.0}{} · {}", self.temp, self.unit_symbol, self.condition)
    }
}

static CURRENT_WEATHER: OnceLock<Mutex<Option<WeatherReading>>> = OnceLock::new();

fn set_global_weather(w: Option<WeatherReading>) {
    if let Ok(mut g) = CURRENT_WEATHER.get_or_init(|| Mutex::new(None)).lock() {
        *g = w;
    }
}

pub fn current_summary() -> Option<String> {
    CURRENT_WEATHER.get_or_init(|| Mutex::new(None)).lock().ok().and_then(|g| g.as_ref().map(WeatherReading::summary))
}

enum WeatherMsg {
    Updated(u64, WeatherReading),
    Failed(u64, String),
}

pub struct Weather {
    cfg: WeatherCfg,
    reading: Option<WeatherReading>,
    visible: bool,
    last_fetch: Option<Instant>,
    gen: u64,
    cancel: Option<Arc<AtomicBool>>,
    bus: Option<Bus>,
}

impl Weather {
    pub fn new() -> Self {
        Self {
            visible: false,
            cfg: WeatherCfg::default(),
            reading: None,
            last_fetch: None,
            gen: 0,
            cancel: None,
            bus: None,
        }
    }

    fn cancel_inflight(&mut self) {
        if let Some(c) = self.cancel.take() {
            c.store(true, Ordering::Relaxed);
        }
    }

    fn trigger_fetch(&mut self) {
        let Some(bus) = self.bus.clone() else { return };
        self.cancel_inflight();
        self.gen += 1;
        self.last_fetch = Some(Instant::now());
        let gen = self.gen;
        let cfg = self.cfg.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        let _ =
            std::thread::Builder::new().name("weather-fetch".into()).spawn(move || fetch_worker(cfg, gen, cancel, bus));
    }
}

pub fn wmo_description(code: i32) -> &'static str {
    match code {
        0 => "Clear sky",
        1 => "Mainly clear",
        2 => "Partly cloudy",
        3 => "Overcast",
        45 | 48 => "Fog",
        51 | 53 | 55 | 56 | 57 => "Drizzle",
        61 | 63 | 65 | 66 | 67 => "Rain",
        71 | 73 | 75 | 77 => "Snow",
        80..=82 => "Rain showers",
        85 | 86 => "Snow showers",
        95 | 96 | 99 => "Thunderstorm",
        _ => "Weather",
    }
}

fn build_weather_url(cfg: &WeatherCfg) -> String {
    let base = cfg.endpoint.trim();
    let sep = if base.contains('?') { '&' } else { '?' };
    let unit = if cfg.units.trim().to_ascii_lowercase().starts_with('f') { "fahrenheit" } else { "celsius" };
    let lat = cfg.latitude.clamp(-90.0, 90.0);
    let lon = cfg.longitude.clamp(-180.0, 180.0);
    format!("{base}{sep}latitude={lat}&longitude={lon}&current=temperature_2m,weather_code&temperature_unit={unit}")
}

fn fetch_worker(cfg: WeatherCfg, gen: u64, cancel: Arc<AtomicBool>, bus: Bus) {
    let url = build_weather_url(&cfg);
    let timeouts = Timeouts(5_000, 5_000, 5_000, 10_000);
    let res = http::fetch("GET", &url, &[], &[], timeouts, 64 * 1024, &cancel);
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    match res {
        Ok((200, bytes)) => {
            let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
                bus.to_module(ID, WeatherMsg::Failed(gen, "invalid weather JSON".into()));
                return;
            };
            let temp = v.pointer("/current/temperature_2m").and_then(Value::as_f64).map(|t| t as f32);
            let code = v.pointer("/current/weather_code").and_then(Value::as_i64).unwrap_or(0) as i32;
            let Some(temp) = temp else {
                bus.to_module(ID, WeatherMsg::Failed(gen, "missing temperature_2m".into()));
                return;
            };
            let unit_symbol = if cfg.units.trim().to_ascii_lowercase().starts_with('f') { "°F" } else { "°C" };
            let reading = WeatherReading { temp, unit_symbol, condition: wmo_description(code) };
            bus.to_module(ID, WeatherMsg::Updated(gen, reading));
        }
        Ok((status, _)) => {
            bus.to_module(ID, WeatherMsg::Failed(gen, format!("HTTP {status}")));
        }
        Err(e) => {
            bus.to_module(ID, WeatherMsg::Failed(gen, e));
        }
    }
}

impl Module for Weather {
    fn id(&self) -> ModuleId {
        ID
    }
    fn title(&self) -> &str {
        "Weather"
    }
    fn icon(&self) -> Icon {
        Icon::Globe
    }

    fn start(&mut self, cx: &mut Cx) {
        self.bus = Some(cx.bus.clone());
        self.cfg = cx.cfg.weather.clone();
        self.last_fetch = None;
    }

    fn stop(&mut self) {
        self.cancel_inflight();
        self.reading = None;
        set_global_weather(None);
    }

    fn on_message(&mut self, msg: Box<dyn Any + Send>, cx: &mut Cx) {
        let Ok(m) = msg.downcast::<WeatherMsg>() else { return };
        match *m {
            WeatherMsg::Updated(g, r) if g == self.gen => {
                set_global_weather(Some(r.clone()));
                self.reading = Some(r);
                cx.fx.redraw = true;
            }
            WeatherMsg::Failed(g, err) if g == self.gen => {
                crate::log!("weather fetch failed: {err}");
            }
            _ => {}
        }
    }

    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {
        if let SystemEvent::Page(page) = ev {
            self.visible = page.is_some();
            if self.visible && self.last_fetch.is_none() {
                self.trigger_fetch();
            }
        }
        if let SystemEvent::ConfigReloaded = ev {
            let next = cx.cfg.weather.clone();
            let changed = next.endpoint != self.cfg.endpoint
                || (next.latitude - self.cfg.latitude).abs() > 1e-4
                || (next.longitude - self.cfg.longitude).abs() > 1e-4
                || next.units != self.cfg.units
                || next.refresh_mins != self.cfg.refresh_mins;
            self.cfg = next;
            if changed {
                self.last_fetch = None;
                if self.visible {
                    self.trigger_fetch();
                }
            }
        }
    }

    fn next_tick(&self) -> Option<Instant> {
        if !self.visible {
            return None;
        }
        let last = self.last_fetch?;
        let mins = self.cfg.refresh_mins.clamp(1, 360) as u64;
        Some(last + Duration::from_secs(mins * 60))
    }

    fn on_tick(&mut self, _cx: &mut Cx) {
        self.trigger_fetch();
    }

    fn indicators(&self, out: &mut Vec<Indicator>) {
        if let Some(r) = &self.reading {
            out.push(Indicator {
                color: palette::TEAL,
                icon: Some(Icon::Brightness),
                label: Some(format!("{:.0}{}", r.temp, r.unit_symbol)),
                battery: None,
                dot: false,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_and_wmo_codes() {
        let cfg = WeatherCfg::default();
        let u = build_weather_url(&cfg);
        assert!(u.contains("open-meteo.com"));
        assert!(u.contains("latitude=52.52"));
        assert_eq!(wmo_description(0), "Clear sky");
        assert_eq!(wmo_description(999), "Weather");
    }
}
