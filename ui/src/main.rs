//! MalCom scope: shows the waveform shape one T-Dongle-S3 transmits and the
//! shape another one detects from radio signal strength alone.
//!
//! Each dongle prints one text line per packet on USB serial
//! (see firmware/malcom.py):
//!   receiver:     D,<seq>,<shape>,<tx_dbm>,<rssi_dbm>,<rx_ms>
//!   transmitter:  T,<seq>,<shape>,<tx_dbm>
//!
//! `cargo run --release` opens the window; "Simulate" shows it without hardware.

mod dsp;

use eframe::egui::{self, Color32, RichText};
use egui_plot::{Legend, Line, Plot};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const GREEN: Color32 = Color32::from_rgb(18, 199, 156);
const BLUE: Color32 = Color32::from_rgb(90, 160, 255);
const AMBER: Color32 = Color32::from_rgb(255, 180, 40);
const RED: Color32 = Color32::from_rgb(255, 90, 90);
const WINDOW: usize = 500; // 10 s at 50 packets per second
const ALL_SHAPES: [&str; 6] = ["sine", "square", "triangle", "saw", "heart", "flat"];

enum Msg {
    Rx { seq: u32, shape: String, tx_dbm: f64, rssi: f64 },
    Tx { seq: u32, shape: String, tx_dbm: f64 },
    Info(String),
    Closed(String, String),
}

fn parse(line: &str) -> Option<Msg> {
    let line = line.trim();
    let p: Vec<&str> = line.split(',').collect();
    match p.first().copied()? {
        "D" if p.len() >= 5 => Some(Msg::Rx {
            seq: p[1].parse().ok()?,
            shape: p[2].to_string(),
            tx_dbm: p[3].parse().ok()?,
            rssi: p[4].parse().ok()?,
        }),
        "T" if p.len() >= 4 => Some(Msg::Tx {
            seq: p[1].parse().ok()?,
            shape: p[2].to_string(),
            tx_dbm: p[3].parse().ok()?,
        }),
        "I" if line.len() > 2 => Some(Msg::Info(line[2..].to_string())),
        _ => None,
    }
}

struct Link {
    port: String,
    writer: Box<dyn serialport::SerialPort>,
    stop: Arc<AtomicBool>,
}

fn open_link(port: &str, tx: Sender<Msg>, ctx: egui::Context) -> Result<Link, String> {
    let mut sp = serialport::new(port, 115_200)
        .timeout(Duration::from_millis(100))
        .open()
        .map_err(|e| e.to_string())?;
    let _ = sp.write_data_terminal_ready(true);
    let writer = sp.try_clone().map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let (stop2, name) = (stop.clone(), port.to_string());
    std::thread::spawn(move || {
        let (mut buf, mut pending) = ([0u8; 4096], Vec::<u8>::new());
        while !stop2.load(Ordering::Relaxed) {
            match sp.read(&mut buf) {
                Ok(0) => {
                    let _ = tx.send(Msg::Closed(name.clone(), "port closed".into()));
                    break;
                }
                Ok(n) => {
                    pending.extend_from_slice(&buf[..n]);
                    while let Some(i) = pending.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = pending.drain(..=i).collect();
                        if let Some(m) = parse(&String::from_utf8_lossy(&line)) {
                            let _ = tx.send(m);
                        }
                    }
                    ctx.request_repaint();
                }
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => {
                    let _ = tx.send(Msg::Closed(name.clone(), e.to_string()));
                    break;
                }
            }
        }
    });
    Ok(Link { port: port.to_string(), writer, stop })
}

/// Stands in for the two dongles: a transmitter stepping its power in the
/// chosen shape and a receiver seeing it 58 dB weaker, in whole dB, with noise
/// and a few lost packets.
fn spawn_sim(tx: Sender<Msg>, shape: Arc<Mutex<String>>, stop: Arc<AtomicBool>, ctx: egui::Context) {
    std::thread::spawn(move || {
        let mut seed = 0x9E3779B97F4A7C15u64;
        let mut rnd = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        let (start, mut seq) = (Instant::now(), 0u32);
        while !stop.load(Ordering::Relaxed) {
            let name = shape.lock().unwrap().clone();
            let t = seq as f64 / dsp::RATE_HZ;
            let tx_dbm = 2.0 + 18.0 * dsp::shape_value(&name, (t / dsp::period_s(&name)).fract());
            if rnd() > 0.02 {
                let rssi = (tx_dbm - 58.0 + 1.6 * (rnd() - 0.5)).round();
                let _ = tx.send(Msg::Rx { seq, shape: name, tx_dbm, rssi });
            }
            seq += 1;
            ctx.request_repaint();
            let due = start + Duration::from_secs_f64(seq as f64 / dsp::RATE_HZ);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
    });
}

#[derive(Clone, Copy)]
struct Smp {
    seq: u32,
    tx_dbm: f64,
    rssi: Option<f64>,
}

struct App {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    links: Vec<Link>,
    ports: Vec<String>,
    ports_at: Instant,
    sim_stop: Option<Arc<AtomicBool>>,
    sim_shape: Arc<Mutex<String>>,
    buf: VecDeque<Smp>,
    sent_shape: String,
    got: u64,
    lost: u64,
    last_rx: Option<Instant>,
    last_any: Option<Instant>,
    analysis: dsp::Analysis,
    analysed_at: Instant,
    log: VecDeque<String>,
    auto_connect: bool,
}

impl App {
    fn new(simulate: bool, ctx: &egui::Context) -> Self {
        let (tx, rx) = channel();
        let mut app = Self {
            tx,
            rx,
            links: Vec::new(),
            ports: Vec::new(),
            ports_at: Instant::now() - Duration::from_secs(10),
            sim_stop: None,
            sim_shape: Arc::new(Mutex::new("sine".into())),
            buf: VecDeque::new(),
            sent_shape: "-".into(),
            got: 0,
            lost: 0,
            last_rx: None,
            last_any: None,
            analysis: dsp::Analysis::default(),
            analysed_at: Instant::now(),
            log: VecDeque::new(),
            auto_connect: !simulate,
        };
        if simulate {
            app.start_sim(ctx);
        }
        app
    }

    fn note(&mut self, s: String) {
        self.log.push_back(s);
        while self.log.len() > 4 {
            self.log.pop_front();
        }
    }

    fn push(&mut self, s: Smp) {
        if let Some(last) = self.buf.back().copied() {
            if s.seq <= last.seq || s.seq - last.seq > 200 {
                self.buf.clear(); // transmitter restarted, or a long gap
            } else {
                // Keep the trace evenly spaced: lost packets repeat the last value.
                for k in 1..(s.seq - last.seq) {
                    self.lost += 1;
                    self.buf.push_back(Smp { seq: last.seq + k, ..last });
                }
            }
        }
        self.buf.push_back(s);
        self.got += 1;
        while self.buf.len() > WINDOW {
            self.buf.pop_front();
        }
    }

    fn drain(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Rx { seq, shape, tx_dbm, rssi } => {
                    if self.last_rx.is_none() {
                        self.buf.clear();
                    }
                    self.last_rx = Some(Instant::now());
                    self.last_any = self.last_rx;
                    self.sent_shape = shape;
                    self.push(Smp { seq, tx_dbm, rssi: Some(rssi) });
                }
                Msg::Tx { seq, shape, tx_dbm } => {
                    // With a receiver attached its lines already carry what was sent.
                    let rx_live = self.last_rx.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                    if !rx_live {
                        if self.last_rx.take().is_some() {
                            self.buf.clear();
                        }
                        self.last_any = Some(Instant::now());
                        self.sent_shape = shape;
                        self.push(Smp { seq, tx_dbm, rssi: None });
                    }
                }
                Msg::Info(s) => self.note(s),
                Msg::Closed(port, why) => {
                    self.links.retain(|l| l.port != port);
                    self.note(format!("{port} disconnected: {why}"));
                }
            }
        }
    }

    fn set_shape(&mut self, name: &str) {
        *self.sim_shape.lock().unwrap() = name.to_string();
        for l in self.links.iter_mut() {
            let _ = l.writer.write_all(format!("{name}\n").as_bytes());
        }
    }

    fn start_sim(&mut self, ctx: &egui::Context) {
        let stop = Arc::new(AtomicBool::new(false));
        spawn_sim(self.tx.clone(), self.sim_shape.clone(), stop.clone(), ctx.clone());
        self.sim_stop = Some(stop);
        self.buf.clear();
        self.last_rx = None;
    }

    fn stop_sim(&mut self) {
        if let Some(s) = self.sim_stop.take() {
            s.store(true, Ordering::Relaxed);
        }
    }
}

fn big(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text).size(30.0).strong().color(color)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain();
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(Duration::from_millis(100));

        if self.ports_at.elapsed() > Duration::from_secs(1) {
            self.ports_at = Instant::now();
            self.ports = serialport::available_ports()
                .unwrap_or_default()
                .into_iter()
                .map(|p| p.port_name)
                .filter(|n| n.contains("cu.usbmodem") || n.contains("ttyACM") || n.contains("COM"))
                .collect();
            // On start, connect to every dongle that is plugged in.
            if self.auto_connect && !self.ports.is_empty() {
                self.auto_connect = false;
                for port in self.ports.clone() {
                    match open_link(&port, self.tx.clone(), ctx.clone()) {
                        Ok(l) => self.links.push(l),
                        Err(e) => self.note(format!("{port}: {e}")),
                    }
                }
            }
        }

        // ---- connections
        ui.horizontal_wrapped(|ui| {
            ui.heading("MalCom scope");
            ui.separator();
            if self.ports.is_empty() {
                ui.label("No dongle found on USB.");
            }
            for port in self.ports.clone() {
                let open = self.links.iter().any(|l| l.port == port);
                let short = port.rsplit('/').next().unwrap_or(&port).to_string();
                let mark = if open { "connected" } else { "connect" };
                if ui.selectable_label(open, format!("{short}: {mark}")).clicked() {
                    if open {
                        if let Some(l) = self.links.iter().find(|l| l.port == port) {
                            l.stop.store(true, Ordering::Relaxed);
                        }
                        self.links.retain(|l| l.port != port);
                    } else {
                        self.stop_sim();
                        match open_link(&port, self.tx.clone(), ctx.clone()) {
                            Ok(l) => self.links.push(l),
                            Err(e) => self.note(format!("{short}: {e}")),
                        }
                    }
                }
            }
            ui.separator();
            let sim = self.sim_stop.is_some();
            if ui.selectable_label(sim, "Simulate").clicked() {
                if sim {
                    self.stop_sim();
                } else {
                    self.start_sim(&ctx);
                }
            }
            if sim {
                ui.colored_label(AMBER, "simulated data, no radio");
            }
        });

        // ---- shape buttons
        ui.horizontal(|ui| {
            ui.label("Transmit shape:");
            for name in ALL_SHAPES {
                if ui.selectable_label(self.sent_shape == name, name).clicked() {
                    self.set_shape(name);
                }
            }
            ui.weak("(needs the transmitter on USB, or use its BOOT button)");
        });
        ui.separator();

        // ---- analysis, a few times per second
        let rssi: Vec<f64> = self.buf.iter().filter_map(|s| s.rssi).collect();
        let has_rx = rssi.len() == self.buf.len() && !rssi.is_empty();
        if self.analysed_at.elapsed() > Duration::from_millis(250) {
            self.analysed_at = Instant::now();
            self.analysis = if has_rx { dsp::analyse(&rssi) } else { dsp::Analysis::default() };
        }
        let live = self.last_any.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
        let a = self.analysis.clone();

        // ---- headline
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label("Sent");
                ui.label(big(self.sent_shape.to_uppercase(), BLUE));
            });
            ui.add_space(30.0);
            ui.vertical(|ui| {
                ui.label("Detected from signal strength");
                if !live {
                    ui.label(big("NO SIGNAL", RED));
                } else if !has_rx {
                    ui.label(big("NO RECEIVER", AMBER));
                } else if let Some((name, score)) = a.detected() {
                    let ok = name == self.sent_shape;
                    ui.label(big(format!("{} {:.0}%", name.to_uppercase(), score * 100.0), if ok { GREEN } else { AMBER }));
                } else if rssi.len() < 150 {
                    ui.label(big("LISTENING", AMBER));
                } else {
                    ui.label(big("NO SHAPE", Color32::GRAY));
                }
            });
            ui.add_space(30.0);
            ui.vertical(|ui| {
                ui.label("Repeat rate");
                match a.pulse_bpm {
                    Some((bpm, strength)) if live && has_rx => {
                        ui.label(big(format!("{bpm:.0} / min"), if strength > 0.6 { GREEN } else { Color32::GRAY }));
                    }
                    _ => {
                        ui.label(big("-", Color32::GRAY));
                    }
                }
            });
            ui.add_space(30.0);
            ui.vertical(|ui| {
                let tx_v: Vec<f64> = self.buf.iter().map(|s| s.tx_dbm).collect();
                let total = self.got + self.lost;
                ui.label(format!(
                    "sent vs received match: {}",
                    if has_rx { format!("{:.2}", dsp::pearson(&tx_v, &rssi)) } else { "-".into() }
                ));
                ui.label(format!(
                    "signal: {}   swing {:.1} dB",
                    rssi.last().map_or("-".into(), |v| format!("{v:.0} dBm")),
                    a.swing_db
                ));
                ui.label(format!(
                    "packets {}   lost {:.1}%   period {}",
                    self.got,
                    if total > 0 { 100.0 * self.lost as f64 / total as f64 } else { 0.0 },
                    a.period_s.map_or("-".into(), |p| format!("{p:.2} s"))
                ));
            });
        });
        ui.separator();

        // ---- traces
        let t_end = self.buf.back().map_or(0.0, |s| s.seq as f64 / dsp::RATE_HZ);
        let sent: Vec<[f64; 2]> = self.buf.iter().map(|s| [s.seq as f64 / dsp::RATE_HZ - t_end, s.tx_dbm]).collect();
        let recv: Vec<[f64; 2]> = self
            .buf
            .iter()
            .filter_map(|s| s.rssi.map(|r| [s.seq as f64 / dsp::RATE_HZ - t_end, r]))
            .collect();
        let h = ((ui.available_height() - 80.0) / 3.0).max(90.0);
        ui.label("Sent: transmit power (dBm) over the last 10 seconds");
        Plot::new("sent")
            .height(h)
            .allow_scroll(false)
            .allow_drag(false)
            .allow_zoom(false)
            .include_x(-10.0)
            .include_x(0.0)
            .include_y(0.0)
            .include_y(22.0)
            .show(ui, |p| {
                p.line(Line::new("sent", sent).color(BLUE).width(2.0));
            });
        ui.label("Received: signal strength (dBm) measured by the other dongle");
        Plot::new("recv")
            .height(h)
            .allow_scroll(false)
            .allow_drag(false)
            .allow_zoom(false)
            .include_x(-10.0)
            .include_x(0.0)
            .show(ui, |p| {
                p.line(Line::new("received", recv).color(GREEN).width(2.0));
            });
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label("One cycle: received (green) against the detected shape (amber)");
                Plot::new("cycle")
                    .height(h)
                    .width(ui.available_width() * 0.6)
                    .allow_scroll(false)
                    .allow_drag(false)
                    .allow_zoom(false)
                    .include_y(0.0)
                    .include_y(1.0)
                    .legend(Legend::default())
                    .show(ui, |p| {
                        let n = a.cycle.len().max(1) as f64;
                        let got: Vec<[f64; 2]> = a.cycle.iter().enumerate().map(|(i, v)| [(i as f64 + 0.5) / n, *v]).collect();
                        p.line(Line::new("received", got).color(GREEN).width(2.5));
                        if let Some((name, _)) = a.detected() {
                            let tpl: Vec<[f64; 2]> =
                                (0..=200).map(|i| [i as f64 / 200.0, dsp::shape_value(name, i as f64 / 200.0)]).collect();
                            p.line(Line::new(name, tpl).color(AMBER).width(1.5));
                        }
                    });
            });
            ui.vertical(|ui| {
                ui.label("Match with each shape");
                for (name, score) in &a.scores {
                    ui.add(
                        egui::ProgressBar::new(*score as f32)
                            .text(format!("{name} {:.0}%", score * 100.0))
                            .desired_width(220.0),
                    );
                }
                ui.add_space(6.0);
                for l in &self.log {
                    ui.weak(l);
                }
            });
        });
    }
}

fn main() -> eframe::Result {
    let simulate = std::env::args().any(|a| a == "--sim");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 780.0]),
        ..Default::default()
    };
    eframe::run_native(
        "MalCom scope",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(simulate, &cc.egui_ctx)))),
    )
}
