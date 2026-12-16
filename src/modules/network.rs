//! Live Network Speed (Download / Upload throughput) & adapter status via
//! `GetIfTable2` / `NotifyIpInterfaceChange` (`Win32_NetworkManagement_IpHelper`).
//!
//! To guarantee zero idle CPU when collapsed, throughput deltas are sampled
//! once per second ONLY while the network page is open (`self.expanded == true`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::NO_ERROR;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, MIB_IF_ROW2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

use super::{Activity, Cx, Module, ModuleId, Peek, Slot, SystemEvent};
use crate::config::NetworkCfg;
use crate::gfx::{Icon, TextStyle};
use crate::ui::Ui;
use crate::util::{format_bytes, palette, truncate_chars, Color, Rect};

const ID: ModuleId = "network";
const HIST_LEN: usize = 28;

#[derive(Clone, Debug, Default)]
struct IfSnapshot {
    rx_bytes: u64,
    tx_bytes: u64,
    active_name: String,
    active_up: bool,
}

pub struct Network {
    cfg: NetworkCfg,
    expanded: bool,
    last_snap: Option<(IfSnapshot, Instant)>,
    down_bps: f64,
    up_bps: f64,
    peak_down: f64,
    peak_up: f64,
    session_rx: u64,
    session_tx: u64,
    down_hist: VecDeque<f64>,
    up_hist: VecDeque<f64>,
    adapter_name: String,
    connected: bool,
}

impl Network {
    pub fn new() -> Self {
        Self {
            cfg: NetworkCfg::default(),
            expanded: false,
            last_snap: None,
            down_bps: 0.0,
            up_bps: 0.0,
            peak_down: 0.0,
            peak_up: 0.0,
            session_rx: 0,
            session_tx: 0,
            down_hist: VecDeque::with_capacity(HIST_LEN),
            up_hist: VecDeque::with_capacity(HIST_LEN),
            adapter_name: String::new(),
            connected: true,
        }
    }

    fn sample(&mut self, cx: Option<&mut Cx>) {
        let now = Instant::now();
        let Some(cur) = read_interfaces() else { return };
        let was_connected = self.connected;
        if let Some((prev, t0)) = &self.last_snap {
            let dt = now.saturating_duration_since(*t0).as_secs_f64();
            if dt >= 0.15 {
                let drx = cur.rx_bytes.saturating_sub(prev.rx_bytes);
                let dtx = cur.tx_bytes.saturating_sub(prev.tx_bytes);
                self.session_rx = self.session_rx.saturating_add(drx);
                self.session_tx = self.session_tx.saturating_add(dtx);
                self.down_bps = drx as f64 / dt;
                self.up_bps = dtx as f64 / dt;
                self.peak_down = self.peak_down.max(self.down_bps);
                self.peak_up = self.peak_up.max(self.up_bps);
                push_hist(&mut self.down_hist, self.down_bps);
                push_hist(&mut self.up_hist, self.up_bps);
            }
        }
        self.adapter_name = cur.active_name.clone();
        self.connected = cur.active_up;
        self.last_snap = Some((cur, now));

        if let Some(cx) = cx {
            if was_connected && !self.connected && self.cfg.peek_on_disconnect {
                cx.fx.peek(
                    Peek::new(Icon::Globe, palette::RED, "Network disconnected", "No active network adapter")
                        .key("network")
                        .duration_ms(3500)
                        .page(ID),
                );
            }
        }
    }
}

fn read_interfaces() -> Option<IfSnapshot> {
    unsafe {
        let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
        if GetIfTable2(&mut table) != NO_ERROR || table.is_null() {
            return None;
        }
        let count = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), count);

        let mut rx_total: u64 = 0;
        let mut tx_total: u64 = 0;
        let mut best_name = String::new();
        let mut any_physical_up = false;

        for r in rows {
            if r.Type == IF_TYPE_TUNNEL {
                continue;
            }
            let is_loopback = r.Type == IF_TYPE_SOFTWARE_LOOPBACK;
            let is_up = r.OperStatus == IfOperStatusUp;
            if is_up {
                rx_total = rx_total.saturating_add(r.InOctets);
                tx_total = tx_total.saturating_add(r.OutOctets);
            }
            let is_filter = (r.InterfaceAndOperStatusFlags._bitfield & (1 << 1)) != 0;
            if !is_loopback && is_up && !is_filter {
                any_physical_up = true;
                if best_name.is_empty() && (r.InOctets > 0 || r.OutOctets > 0) {
                    best_name = row_alias(r);
                }
            }
        }
        if best_name.is_empty() {
            best_name = if any_physical_up { "Connected".into() } else { "Loopback / Local".into() };
        }
        FreeMibTable(table as *const _);
        Some(IfSnapshot {
            rx_bytes: rx_total,
            tx_bytes: tx_total,
            active_name: best_name,
            active_up: any_physical_up || rx_total > 0,
        })
    }
}

fn row_alias(r: &MIB_IF_ROW2) -> String {
    let end = r.Alias.iter().position(|&c| c == 0).unwrap_or(r.Alias.len());
    let alias = String::from_utf16_lossy(&r.Alias[..end]).trim().to_string();
    if !alias.is_empty() {
        return alias;
    }
    let dend = r.Description.iter().position(|&c| c == 0).unwrap_or(r.Description.len());
    String::from_utf16_lossy(&r.Description[..dend]).trim().to_string()
}

fn fmt_rate(bps: f64) -> String {
    format!("{}/s", format_bytes(bps.max(0.0) as u64))
}

impl Module for Network {
    fn id(&self) -> ModuleId {
        ID
    }
    fn title(&self) -> &str {
        "Network"
    }
    fn icon(&self) -> Icon {
        Icon::Globe
    }

    fn start(&mut self, cx: &mut Cx) {
        self.cfg = cx.cfg.network.clone();
    }

    fn stop(&mut self) {
        self.expanded = false;
        self.last_snap = None;
        self.down_bps = 0.0;
        self.up_bps = 0.0;
    }

    fn on_system(&mut self, ev: &SystemEvent, cx: &mut Cx) {
        match ev {
            SystemEvent::Page(page) => {
                self.expanded = *page == Some(ID);
                if self.expanded {
                    self.sample(Some(cx));
                }
            }
            SystemEvent::ConfigReloaded => {
                self.cfg = cx.cfg.network.clone();
            }
            _ => {}
        }
    }

    fn next_tick(&self) -> Option<Instant> {
        if self.expanded {
            Some(Instant::now() + Duration::from_secs(1))
        } else {
            None
        }
    }

    fn on_tick(&mut self, cx: &mut Cx) {
        if self.expanded {
            self.sample(Some(cx));
            cx.fx.redraw = true;
        }
    }

    fn activity(&self) -> Option<Activity> {
        let thresh_bytes = (self.cfg.heavy_threshold_kbps.max(10) as f64) * 1024.0;
        if self.expanded && (self.down_bps >= thresh_bytes || self.up_bps >= thresh_bytes) {
            Some(Activity {
                priority: 20,
                left: Slot::Icon(Icon::Globe, palette::TEAL),
                right: Slot::Text(fmt_rate(self.down_bps.max(self.up_bps)), palette::TEAL),
                wing: 1.9,
                page: Some(ID),
            })
        } else {
            None
        }
    }

    fn has_page(&self) -> bool {
        true
    }

    fn page_height(&self, _w: f32) -> f32 {
        154.0
    }

    fn draw_page(&mut self, ui: &mut Ui, r: Rect) {
        let (head, body) = r.split_top(20.0, 6.0);
        let adapter = if self.adapter_name.is_empty() {
            "NETWORK THROUGHPUT".to_string()
        } else {
            format!("NETWORK  ·  {}", truncate_chars(&self.adapter_name, 36).to_uppercase())
        };
        ui.caption(&adapter, Rect::new(head.x, head.y, head.w, head.h));

        let gap = 12.0;
        let cw = (body.w - gap) * 0.5;
        let ch = (body.h - 2.0).max(108.0);

        draw_net_card(
            ui,
            Rect::new(body.x, body.y, cw, ch),
            Icon::Download,
            "DOWNLOAD",
            palette::TEAL,
            self.down_bps,
            self.peak_down,
            self.session_rx,
            &self.down_hist,
        );
        draw_net_card(
            ui,
            Rect::new(body.x + cw + gap, body.y, cw, ch),
            Icon::Send,
            "UPLOAD",
            palette::PURPLE,
            self.up_bps,
            self.peak_up,
            self.session_tx,
            &self.up_hist,
        );
    }
}

fn push_hist(q: &mut VecDeque<f64>, val: f64) {
    if q.len() >= HIST_LEN {
        q.pop_front();
    }
    q.push_back(val.max(0.0));
}

#[allow(clippy::too_many_arguments)]
fn draw_net_card(
    ui: &mut Ui,
    r: Rect,
    icon: Icon,
    title: &str,
    accent: Color,
    bps: f64,
    peak: f64,
    session_bytes: u64,
    hist: &VecDeque<f64>,
) {
    ui.p.fill_rounded(r, 14.0, palette::CARD);
    ui.p.icon(icon, Rect::new(r.x + 14.0, r.y + 12.0, 18.0, 18.0), accent);
    ui.p.text(
        title,
        Rect::new(r.x + 38.0, r.y + 13.0, 90.0, 16.0),
        &TextStyle::new(11.0, palette::TEXT_DIM).semibold(),
    );
    ui.p.text(
        &format!("Peak {}", fmt_rate(peak)),
        if r.w < 246.0 {
            Rect::new(r.x + 14.0, r.y + 63.0, r.w - 28.0, 16.0)
        } else {
            Rect::new(r.x + 112.0, r.y + 13.0, r.w - 126.0, 16.0)
        },
        &TextStyle::new(10.5, palette::TEXT_DIM).mono().right(),
    );
    ui.p.text(
        &fmt_rate(bps),
        Rect::new(r.x + 14.0, r.y + 34.0, r.w - 28.0, 28.0),
        &TextStyle::new(23.0, palette::TEXT).semibold().display(),
    );

    // Sparkline bars
    let spark = Rect::new(r.x + 14.0, r.bottom() - 40.0, r.w - 28.0, 18.0);
    let max_v = hist.iter().copied().fold(2048.0_f64, f64::max);
    let n = HIST_LEN as f32;
    let bar_gap = 2.0;
    let bw = ((spark.w - bar_gap * (n - 1.0)) / n).max(2.0);
    let offset = HIST_LEN.saturating_sub(hist.len());
    for idx in 0..HIST_LEN {
        let bx = spark.x + idx as f32 * (bw + bar_gap);
        if idx < offset {
            let bh = 2.0;
            ui.p.fill_rounded(Rect::new(bx, spark.bottom() - bh, bw, bh), 1.0, Color::white(0.08));
        } else {
            let v = hist[idx - offset];
            let frac = (v / max_v).clamp(0.0, 1.0) as f32;
            let bh = (frac * spark.h).max(2.5);
            ui.p.fill_rounded(Rect::new(bx, spark.bottom() - bh, bw, bh), 1.5, accent.with_a(0.32 + 0.65 * frac));
        }
    }

    ui.p.text(
        &format!("Session total: {}", format_bytes(session_bytes)),
        Rect::new(r.x + 14.0, r.bottom() - 18.0, r.w - 28.0, 14.0),
        &TextStyle::new(10.5, palette::TEXT_DIM).mono(),
    );
}
