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
mod stream;
mod theme;
mod encrypted;
mod mcp;
mod microphone;
mod morse;
mod sound;

use eframe::egui::{self, Color32, RichText};
use egui_plot::{Legend, Line, Plot};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const GREEN: Color32 = Color32::from_rgb(18, 199, 156);
const BLUE: Color32 = Color32::from_rgb(90, 160, 255);
const AMBER: Color32 = Color32::from_rgb(255, 180, 40);
const RED: Color32 = Color32::from_rgb(255, 90, 90);
/// The other dongle's own account of what it sends.
const VIOLET: Color32 = Color32::from_rgb(178, 140, 255);
const BODY_HZ: f64 = 20.0; // measurements are put on this even grid before analysis
const BODY_MIN_S: f64 = 30.0; // no breathing or heartbeat rate from less than this
const WINDOW: usize = 500; // 10 s at 50 packets per second
const ALL_SHAPES: [&str; 6] = ["sine", "square", "triangle", "saw", "heart", "flat"];

/// `--record <file>`: every line the dongles print is also appended here.
static RECORD: OnceLock<Mutex<std::fs::File>> = OnceLock::new();

/// `--commands <file>`: each line appended to that file is sent to every
/// connected dongle. Lets a script drive the dongles while the scope keeps
/// their ports open (a dongle's port has died when closed and reopened).
static COMMAND_WRITERS: Mutex<Vec<(String, Box<dyn serialport::SerialPort>)>> = Mutex::new(Vec::new());

/// The Mac's serial port jams if a dongle keeps sending while no program has
/// its port open, and then only a replug helps. The dongle cannot see whether
/// the port is open, so the scope tells it: "hello" on connecting, "hb" four
/// times a second while connected, "quiet" before letting go. The dongle
/// stops sending within a second of the last "hb".
fn keep_dongles_talking() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_millis(250));
        let mut writers = COMMAND_WRITERS.lock().unwrap();
        writers.retain_mut(|(_, w)| w.write_all(b"hb\n").is_ok());
    });
}

/// Before closing a dongle's port (one port, or all of them with `None`).
fn quiet_dongles(port: Option<&str>) {
    let mut writers = COMMAND_WRITERS.lock().unwrap();
    for (p, w) in writers.iter_mut() {
        if port.is_none_or(|want| want == p) {
            let _ = w.write_all(b"quiet\n");
            let _ = w.flush();
            mcp::dongle_gone(p);
            STATIONS.lock().unwrap().retain(|s| &s.port != p);
        }
    }
    writers.retain(|(p, _)| port.is_some_and(|want| want != p));
}

/// A connected dongle as seen by whatever is not the window: its port, the
/// role it last reported, and the sender of its lossless stream.
struct Station {
    port: String,
    role: Arc<Mutex<String>>,
    playback: Arc<Mutex<stream::Playback>>,
}

static STATIONS: Mutex<Vec<Station>> = Mutex::new(Vec::new());

/// The scope's state, for the MCP server.
static CORE: OnceLock<Arc<Mutex<Core>>> = OnceLock::new();

/// A dongle in this role is sending: "tx", or "duplex" (sending and receiving).
fn sends(role: &str) -> bool {
    role == "tx" || role == "duplex"
}

/// The other side acknowledged our stream: stop replaying what it has.
fn stream_acknowledged(session: [u8; 4], next: u64) -> bool {
    let stations = STATIONS.lock().unwrap();
    let news = stations.iter().any(|s| s.playback.lock().unwrap().acknowledged(session, next));
    if news {
        mcp::confirmed(next);
    }
    news
}

/// Send an acknowledgement of the other side's stream, if a dongle here is
/// sending as well as receiving. A dongle that only receives cannot.
fn send_stream_ack(frame: String) -> bool {
    let stations = STATIONS.lock().unwrap();
    let Some(station) = stations.iter().find(|s| *s.role.lock().unwrap() == "duplex") else { return false };
    let command = station.playback.lock().unwrap().send_ack(frame);
    if let Some(command) = command {
        write_to_dongles(Some(&station.port), command.trim_end());
    }
    true
}

/// For the MCP server: the lossless stream on this side. `Ok(None)` when it
/// is off; otherwise what the sender is doing and how much is confirmed.
fn lossless_status(port: Option<&str>) -> Result<Option<(String, u64, usize, bool)>, String> {
    let core = CORE.get().ok_or("MalCom Scope is still starting.")?.lock().unwrap();
    if core.stream.is_none() {
        return Ok(None);
    }
    let stations = STATIONS.lock().unwrap();
    let Some(station) = stations.iter().find(|s| port.is_none_or(|p| p == s.port) && sends(&s.role.lock().unwrap())) else {
        return Ok(Some(("No dongle here is sending.".into(), 0, 0, false)));
    };
    let playback = station.playback.lock().unwrap();
    let (confirmed, total) = playback.delivered();
    let confirms = *station.role.lock().unwrap() == "duplex";
    Ok(Some((playback.status().unwrap_or_else(|| "Nothing sent yet.".into()), confirmed, total, confirms)))
}

/// For the MCP server: switch the lossless stream on or off on this side, as
/// the checkbox in the window does.
fn lossless_set(on: bool) -> Result<(), String> {
    let mut core = CORE.get().ok_or("MalCom Scope is still starting.")?.lock().unwrap();
    if core.stream.is_some() == on {
        return Ok(());
    }
    for station in STATIONS.lock().unwrap().iter() {
        let mut playback = station.playback.lock().unwrap();
        if playback.active() {
            *playback = Default::default();
            write_to_dongles(Some(&station.port), "morse-stop");
            mcp::stream_ended();
        }
    }
    core.stream = on.then(stream::Receiver::default);
    let session = core.encrypted.take().map(|s| encrypted::Session::new(s.key));
    core.set_encrypted(session);
    Ok(())
}

/// For the MCP server: add a message to the lossless stream. Returns the
/// message's place in the stream (from 1) and its airtime per pass in seconds.
fn lossless_send(text: &str, port: Option<&str>) -> Result<(u64, f64), String> {
    let core = CORE.get().ok_or("MalCom Scope is still starting.")?.lock().unwrap();
    if core.stream.is_none() {
        return Err("The lossless stream is off on this side.".into());
    }
    if core.encrypted.is_some() {
        return Err("Encrypted Morse is on in the window; the tools send the lossless stream unencrypted. Turn Encrypted Morse off.".into());
    }
    let stations = STATIONS.lock().unwrap();
    let station = stations.iter().find(|s| port.is_none_or(|p| p == s.port) && sends(&s.role.lock().unwrap()))
        .ok_or("No matching dongle is sending. Set its role to both first.")?;
    let mut playback = station.playback.lock().unwrap();
    let position = match playback.next_position() {
        Some(position) => position,
        None => stream::Position::first()?,
    };
    let item = Arc::new(stream::Transfer::new(position, text, None)?);
    let seconds = item.seconds;
    if playback.enqueue(item)? && write_to_dongles(Some(&station.port), "morse-stop") == 0 {
        *playback = Default::default();
        return Err("The dongle is no longer connected.".into());
    }
    Ok((playback.delivered().1 as u64, seconds))
}

/// Write a line to one dongle, or to all of them with `None`. Returns how
/// many it reached. The MCP server sends its commands through here.
fn write_to_dongles(port: Option<&str>, line: &str) -> usize {
    let mut writers = COMMAND_WRITERS.lock().unwrap();
    let mut reached = 0;
    writers.retain_mut(|(p, w)| {
        if port.is_some_and(|want| want != p) {
            return true;
        }
        let written = w.write_all(format!("{line}\n").as_bytes()).is_ok();
        reached += usize::from(written);
        written
    });
    reached
}

fn follow_commands(path: String) {
    std::thread::spawn(move || {
        let mut seen = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) as usize;
        loop {
            std::thread::sleep(Duration::from_millis(200));
            let Ok(text) = std::fs::read(&path) else { continue };
            if text.len() < seen {
                seen = 0; // the file was replaced
            }
            let Some(end) = text[seen..].iter().rposition(|b| *b == b'\n') else { continue };
            let fresh = String::from_utf8_lossy(&text[seen..seen + end + 1]).to_string();
            seen += end + 1;
            for line in fresh.lines().map(str::trim).filter(|l| !l.is_empty()) {
                let mut writers = COMMAND_WRITERS.lock().unwrap();
                writers.retain_mut(|(_, w)| w.write_all(format!("{line}\n").as_bytes()).is_ok());
                println!("COMMAND {line:?} sent to {} dongle(s)", writers.len());
            }
        }
    });
}

enum Msg {
    /// A packet heard; `from` is the sender's address when the receiver reports it.
    /// `unit` is the sender's Morse speed in packets per unit, when the receiver reports it.
    Rx { seq: u32, shape: String, tx_dbm: f64, rssi: f64, from: Option<String>, unit: Option<usize> },
    Tx { seq: u32, shape: String, tx_dbm: f64 },
    Csi { mac: String, ts_us: u64, amps: Vec<f64> },
    /// A message the receiver dongle decoded itself.
    DongleMorse(String),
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
            from: p.get(6).filter(|a| a.len() == 12 && a.chars().all(|c| c.is_ascii_hexdigit())).map(|a| a.to_lowercase()),
            unit: p.get(7).and_then(|u| u.parse().ok()),
        }),
        "T" if p.len() >= 4 => Some(Msg::Tx {
            seq: p[1].parse().ok()?,
            shape: p[2].to_string(),
            tx_dbm: p[3].parse().ok()?,
        }),
        "C" if p.len() >= 5 => {
            let hex = p[4].as_bytes();
            let iq: Option<Vec<u8>> = hex
                .chunks_exact(2)
                .map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok())
                .collect();
            Some(Msg::Csi { mac: p[1].to_string(), ts_us: p[2].parse().ok()?, amps: dsp::amplitudes(&iq?) })
        }
        "M" if line.len() > 2 => Some(Msg::DongleMorse(line[2..].to_string())),
        "I" if line.len() > 2 => Some(Msg::Info(line[2..].to_string())),
        _ => None,
    }
}

struct Link {
    port: String,
    writer: Box<dyn serialport::SerialPort>,
    stop: Arc<AtomicBool>,
    /// What this dongle is doing: "tx", "rx", "idle", or "" until it says.
    role: Arc<Mutex<String>>,
    playback: Arc<Mutex<stream::Playback>>,
}

/// The dongle's role as one of its lines tells it: (role, whether the dongle
/// said so itself). A dongle that sends and receives prints both kinds of
/// line, so what its lines look like is only a guess, used until it has said.
fn role_of(line: &str) -> Option<(&str, bool)> {
    if let Some(role) = line.trim().strip_prefix("I,malcom role=") {
        Some((role, true))
    } else if line.starts_with("T,") {
        Some(("tx", false))
    } else if line.starts_with("D,") {
        Some(("rx", false))
    } else {
        None
    }
}

fn open_link(port: &str, tx: Sender<Msg>, ctx: egui::Context) -> Result<Link, String> {
    let mut sp = serialport::new(port, 115_200)
        .timeout(Duration::from_millis(100))
        .open()
        .map_err(|e| e.to_string())?;
    let _ = sp.write_data_terminal_ready(true);
    // Tell the dongle a program is listening; see `keep_dongles_talking`.
    let _ = sp.write_all(b"hello\n");
    let writer = sp.try_clone().map_err(|e| e.to_string())?;
    if let Ok(extra) = sp.try_clone() {
        let mut writers = COMMAND_WRITERS.lock().unwrap();
        writers.retain(|(p, _)| p != port);
        writers.push((port.to_string(), extra));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let role = Arc::new(Mutex::new(String::new()));
    let morse_done = mcp::dongle_connected(port, role.clone());
    let playback = Arc::new(Mutex::new(stream::Playback::default()));
    {
        let mut stations = STATIONS.lock().unwrap();
        stations.retain(|s| s.port != port);
        stations.push(Station { port: port.to_string(), role: role.clone(), playback: playback.clone() });
    }
    let serial_playback = playback.clone();
    let (stop2, name, role2) = (stop.clone(), port.to_string(), role.clone());
    std::thread::spawn(move || {
        let (mut buf, mut pending) = ([0u8; 4096], Vec::<u8>::new());
        while !stop2.load(Ordering::Relaxed) {
            {
                let mut player = serial_playback.lock().unwrap();
                if let Some(cmd) = player.retry_if_stalled() {
                    if let Err(e) = sp.write_all(cmd.as_bytes()) {
                        *player = Default::default();
                        let _ = tx.send(Msg::Info(format!("Stream stopped: {e}")));
                    }
                }
            }
            match sp.read(&mut buf) {
                Ok(0) => {
                    mcp::dongle_gone(&name);
                    STATIONS.lock().unwrap().retain(|s| s.port != name);
                    let _ = tx.send(Msg::Closed(name.clone(), "port closed".into()));
                    break;
                }
                Ok(n) => {
                    pending.extend_from_slice(&buf[..n]);
                    while let Some(i) = pending.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = pending.drain(..=i).collect();
                        let line = String::from_utf8_lossy(&line);
                        {
                            let mut pass = serial_playback.lock().unwrap();
                            if let Some(command) = pass.serial(line.trim_end()) {
                                if let Err(e) = sp.write_all(command.as_bytes()) {
                                    *pass = Default::default();
                                    let _ = tx.send(Msg::Info(format!("Stream stopped: {e}")));
                                }
                            }
                        }
                        if let Some(file) = RECORD.get() {
                            let _ = file.lock().unwrap().write_all(line.as_bytes());
                        }
                        mcp::dongle_line(&line, &morse_done);
                        if let Some((r, said)) = role_of(&line) {
                            let mut current = role2.lock().unwrap();
                            if (said || current.is_empty()) && *current != r {
                                *current = r.to_string();
                            }
                        }
                        if let Some(m) = parse(&line) {
                            let _ = tx.send(m);
                        }
                    }
                    ctx.request_repaint();
                }
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => {}
                Err(e) => {
                    mcp::dongle_gone(&name);
                    STATIONS.lock().unwrap().retain(|s| s.port != name);
                    let _ = tx.send(Msg::Closed(name.clone(), e.to_string()));
                    break;
                }
            }
        }
    });
    Ok(Link { port: port.to_string(), writer, stop, role, playback })
}

/// Stands in for the two dongles: a transmitter stepping its power in the
/// chosen shape and a receiver seeing it 58 dB weaker, in whole dB, with noise
/// and a few lost packets.
fn spawn_sim(tx: Sender<Msg>, shape: Arc<Mutex<String>>, body: Arc<AtomicBool>, stop: Arc<AtomicBool>, ctx: egui::Context) {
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
                let _ = tx.send(Msg::Rx { seq, shape: name, tx_dbm, rssi, from: Some("02000000051a".into()), unit: None });
            }
            if body.load(Ordering::Relaxed) {
                // A made-up person: breathing 15 per minute, heartbeat 66 per minute.
                use std::f64::consts::PI;
                let amps = (0..64)
                    .map(|k| {
                        let depth = (k as f64 * 0.37).sin();
                        let breath = 0.6 * depth * (2.0 * PI * 15.0 / 60.0 * t).sin();
                        let heart = 0.03 * depth * (2.0 * PI * 66.0 / 60.0 * t).sin();
                        20.0 + breath + heart + 0.04 * (rnd() - 0.5)
                    })
                    .collect();
                let _ = tx.send(Msg::Csi { mac: "sim".into(), ts_us: (t * 1e6) as u64, amps });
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

/// Everything worked out from the dongles' lines. A background thread keeps it
/// up to date, so decoding carries on while the window is hidden; the window
/// only reads it.
struct Core {
    rx: Receiver<Msg>,
    buf: VecDeque<Smp>,
    /// The shape in `buf`: the other dongle's when it is heard, else our own.
    sent_shape: String,
    /// What this machine's own dongle sends: packet number and power, the
    /// shape, and when it last said so. Kept apart from `buf`, which holds the
    /// other dongle's packets once those are heard.
    own: VecDeque<(u32, f64)>,
    own_shape: String,
    own_at: Option<Instant>,
    got: u64,
    lost: u64,
    last_rx: Option<Instant>,
    last_any: Option<Instant>,
    log: VecDeque<String>,
    csi: VecDeque<(u64, Vec<f64>)>,
    csi_macs: HashMap<String, usize>,
    morse: morse::Decoder,
    encrypted: Option<encrypted::Session>,
    stream: Option<stream::Receiver>,
    dongle_morse: Option<(String, Instant)>,
    /// The address of the dongle last heard, and when it was last reported.
    source: Option<String>,
    heard_at: Instant,
    status_at: Instant,
    printed_messages: usize,
    /// Ports whose reader stopped; the window drops their links.
    closed: Vec<String>,
}

struct App {
    core: Arc<Mutex<Core>>,
    tx: Sender<Msg>,
    links: Vec<Link>,
    ports: Vec<String>,
    ports_at: Instant,
    sim_stop: Option<Arc<AtomicBool>>,
    sim_shape: Arc<Mutex<String>>,
    analysis: dsp::Analysis,
    analysed_at: Instant,
    auto_connect: bool,
    body_on: Arc<AtomicBool>,
    csi_rate: f64,
    breath: dsp::BandResult,
    heart: dsp::BandResult,
    body_at: Instant,
    morse_text: String,
    encrypted_text: String,
    key_entry: zeroize::Zeroizing<String>,
    draft: encrypted::Draft,
    stream_text: String,
    stream_draft: Option<Result<Arc<stream::Transfer>, &'static str>>,
    show_sound: bool,
    sound: Option<sound::Panel>,
    /// `--screenshot <file>`: save a picture of the window after a few seconds and close.
    screenshot: Option<(String, Instant, bool)>,
    /// The Agents tab is showing.
    show_agents: bool,
    /// Why the MCP server could not start, if it could not.
    mcp_problem: Option<String>,
    /// Which settings were last copied, and when, to say so for a moment.
    copied: Option<(&'static str, Instant)>,
    /// The port typed in the Agents tab.
    mcp_port: u16,
    /// The Messages panel: the message being typed, this machine's name as
    /// typed, and the last thing to say about sending (true: a problem).
    /// The sound link's preset and role as last kept for the next start.
    sound_settings: String,
    message_text: String,
    /// The box sends by sound (the laptop's speaker) and not by radio.
    message_by_sound: bool,
    name_text: String,
    message_note: Arc<Mutex<Option<(bool, String)>>>,
}

impl Core {
    fn set_encrypted(&mut self, session: Option<encrypted::Session>) {
        if self.stream.is_some() { self.stream = Some(Default::default()); }
        self.morse = if session.is_some() || self.stream.is_some() { morse::Decoder::for_encrypted_frames() } else { morse::Decoder::default() };
        self.encrypted = session;
        self.printed_messages = 0;
        self.dongle_morse = None;
        self.log.clear();
    }

    fn collect_frame(&mut self) {
        let Some(frame) = self.morse.take_frame() else { return };
        if self.stream.is_some() && let Ok(text) = &frame && let Some((session, next)) = stream::read_ack(text) {
            // The other side confirming what it has of our stream.
            if stream_acknowledged(session, next) {
                self.note(format!("The other side has confirmed {next} of our stream"));
            }
            return;
        }
        if let Some(rx) = &mut self.stream {
            if let Ok(part) = frame {
                let key = self.encrypted.as_ref().and_then(|s| s.key.as_ref());
                let had = rx.receipts.len();
                rx.accept(&part, self.encrypted.is_some(), key);
                for receipt in &rx.receipts[had..] {
                    println!("STREAM {}", receipt.text);
                    mcp::received_verified(&receipt.text, self.source.as_deref());
                }
                if let Some(ack) = rx.take_ack() {
                    send_stream_ack(ack);
                }
            } else {
                rx.rejected += 1;
            }
        } else if let Some(session) = &mut self.encrypted {
            session.receive(frame);
        }
    }

    fn interrupt_morse(&mut self) {
        self.morse.restart();
        self.collect_frame();
    }

    fn new_listening_session(&mut self) {
        if let Some(previous) = self.encrypted.take() {
            self.set_encrypted(Some(encrypted::Session::new(previous.key)));
        } else if self.stream.is_some() {
            self.set_encrypted(None);
        }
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
                self.interrupt_morse();
            } else {
                let gap = (s.seq - last.seq) as f64;
                for k in 1..(s.seq - last.seq) {
                    self.lost += 1;
                    if (self.encrypted.is_none() && self.stream.is_none()) || (last.rssi.is_some() && s.rssi.is_some()) {
                        self.morse.feed(None);
                        self.collect_frame();
                    }
                    // Keep the trace evenly spaced: a straight line across the hole.
                    let f = k as f64 / gap;
                    let rssi = match (last.rssi, s.rssi) {
                        (Some(a), Some(b)) => Some(a + (b - a) * f),
                        _ => last.rssi,
                    };
                    self.buf.push_back(Smp { seq: last.seq + k, tx_dbm: last.tx_dbm + (s.tx_dbm - last.tx_dbm) * f, rssi });
                }
            }
        }
        if s.rssi.is_some() {
            self.morse.feed(s.rssi);
            self.collect_frame();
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
                Msg::Rx { seq, shape, tx_dbm, rssi, from, unit } => {
                    if self.last_rx.is_none() {
                        self.buf.clear();
                    }
                    // The sender says how fast its Morse is; the decoder follows.
                    self.morse.set_unit(unit.unwrap_or(morse::NORMAL));
                    if from != self.source || self.heard_at.elapsed() > Duration::from_millis(500) {
                        self.heard_at = Instant::now();
                        mcp::heard(from.as_deref(), Some(rssi));
                        self.source = from;
                    }
                    self.last_rx = Some(Instant::now());
                    self.last_any = self.last_rx;
                    self.sent_shape = shape;
                    self.push(Smp { seq, tx_dbm, rssi: Some(rssi) });
                }
                Msg::Tx { seq, shape, tx_dbm } => {
                    // Our own transmission, always kept for its own trace.
                    if self.own.back().is_some_and(|b| seq <= b.0 || seq - b.0 > 200) {
                        self.own.clear(); // our dongle restarted, or a long gap
                    }
                    self.own.push_back((seq, tx_dbm));
                    while self.own.len() > WINDOW {
                        self.own.pop_front();
                    }
                    self.own_shape = shape.clone();
                    self.own_at = Some(Instant::now());
                    // With a receiver attached its lines already carry what was sent.
                    // A dongle that also sends prints these all the time: wait out a fade
                    // before giving the other dongle up, since that ends a message being read.
                    let rx_live = self.last_rx.is_some_and(|t| t.elapsed() < Duration::from_secs(6));
                    if !rx_live {
                        if self.last_rx.take().is_some() {
                            self.buf.clear();
                            if self.encrypted.is_some() || self.stream.is_some() { self.interrupt_morse(); }
                        }
                        self.last_any = Some(Instant::now());
                        self.sent_shape = shape;
                        self.push(Smp { seq, tx_dbm, rssi: None });
                    }
                }
                Msg::Csi { mac, ts_us, amps } => {
                    // Other senders' packets are measured too; keep the busiest sender.
                    *self.csi_macs.entry(mac.clone()).or_insert(0) += 1;
                    let top = self.csi_macs.iter().max_by_key(|e| *e.1).map(|e| e.0.clone());
                    if top.as_deref() == Some(mac.as_str()) && amps.len() >= 32 {
                        if self.csi.back().is_some_and(|b| ts_us < b.0) {
                            self.csi.clear(); // the dongle restarted
                        }
                        self.csi.push_back((ts_us, amps));
                        while self.csi.len() > 1500 {
                            self.csi.pop_front();
                        }
                    }
                }
                Msg::DongleMorse(_) if self.encrypted.is_some() || self.stream.is_some() => {}
                Msg::DongleMorse(m) => {
                    println!("DONGLE_MORSE {m}");
                    mcp::received(&m, true, self.source.as_deref());
                    self.dongle_morse = Some((m, Instant::now()));
                }
                Msg::Info(s) if self.encrypted.is_some() => {
                    // Firmware echoes envelopes on TX. Only an RSSI frame may create a receipt.
                    if s == "morse complete" || (s.starts_with("MC1 ") && s.ends_with(" sent")) {
                        self.note("Morse frame sent".into());
                    } else if s == "morse busy" || s == "Morse stopped" {
                        self.note(s);
                    } else if s.starts_with("send failed") {
                        self.note("Radio send failed".into());
                    }
                }
                Msg::Info(s) => self.note(s),
                Msg::Closed(port, why) => {
                    self.note(format!("{port} disconnected: {why}"));
                    self.closed.push(port);
                }
            }
        }
        if (self.encrypted.is_some() || self.stream.is_some()) && self.morse.reading()
            && self.last_rx.is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
            self.interrupt_morse();
        }
    }

    /// Breathing-band and heartbeat-band results from the measurements held.
    fn body(&self) -> (dsp::BandResult, dsp::BandResult) {
        let frames: Vec<(u64, Vec<f64>)> = self.csi.iter().cloned().collect();
        let width = frames.iter().map(|f| f.1.len()).min().unwrap_or(0).min(64);
        let even = dsp::resample(&frames, BODY_HZ, width);
        // A rate read from a few breaths is noise: on 2026-12-13, with nobody
        // known to be between the dongles, 7 to 18 s windows gave 22, 12 and 9
        // breaths per minute in a row. Wait for half a minute of measurements.
        if (even.len() as f64) < BODY_MIN_S * BODY_HZ {
            return (dsp::BandResult::default(), dsp::BandResult::default());
        }
        (dsp::body_band(&even, BODY_HZ, 6.0, 30.0), dsp::body_band(&even, BODY_HZ, 48.0, 130.0))
    }

    /// The same state on the terminal, for logs and for running unattended.
    fn report(&mut self) {
        for m in &self.morse.messages[self.printed_messages..] {
            println!("MORSE {m}");
            mcp::received(m, false, self.source.as_deref());
        }
        self.printed_messages = self.morse.messages.len();
        mcp::link_status(mcp::LinkStatus {
            live: self.last_any.is_some_and(|t| t.elapsed() < Duration::from_secs(1)),
            receiving: self.last_rx.is_some_and(|t| t.elapsed() < Duration::from_secs(1)),
            packets: self.got,
            lost_percent: 100.0 * self.lost as f64 / (self.got + self.lost).max(1) as f64,
            signal_dbm: self.buf.back().and_then(|s| s.rssi),
            reading: (self.encrypted.is_none() && self.morse.armed).then(|| self.morse.partial()).filter(|s| !s.is_empty()),
        });
        if self.status_at.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.status_at = Instant::now();
        if self.csi.len() > 100 {
            let span_s = (self.csi.back().unwrap().0 - self.csi.front().unwrap().0) as f64 / 1e6;
            let (breath, heart) = self.body();
            let show = |r: &dsp::BandResult| r.rate.map_or("-".into(), |(v, s)| format!("{v:.0}/min:{:.0}%", s * 100.0));
            println!(
                "BODY measurements={} over={span_s:.0}s per_second={:.1} breathing={} heartbeat={}",
                self.csi.len(),
                (self.csi.len() - 1) as f64 / span_s.max(1e-9),
                show(&breath),
                show(&heart),
            );
        }
        let rssi: Vec<f64> = self.buf.iter().filter_map(|s| s.rssi).collect();
        let has_rx = rssi.len() == self.buf.len() && !rssi.is_empty();
        let live = self.last_any.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
        let a = if has_rx { dsp::analyse(&rssi) } else { dsp::Analysis::default() };
        let tx_v: Vec<f64> = self.buf.iter().map(|s| s.tx_dbm).collect();
        let total = (self.got + self.lost).max(1);
        println!(
            "STATUS live={live} receiver={has_rx} packets={} lost={:.1}% sent={} detected={} signal={} match={:.2} morse_threshold={} reading={:?}",
            self.got,
            100.0 * self.lost as f64 / total as f64,
            self.sent_shape,
            a.detected().map_or("none".into(), |d| format!("{}:{:.0}%", d.0, d.1 * 100.0)),
            rssi.last().map_or("-".into(), |v| format!("{v:.0}dBm")),
            if has_rx { dsp::pearson(&tx_v, &rssi) } else { 0.0 },
            self.morse.threshold.map_or("-".into(), |t| format!("{t:.1}dBm")),
            (self.encrypted.is_none() && self.morse.armed).then(|| self.morse.partial()),
        );
    }
}

impl Core {
    fn new(rx: Receiver<Msg>) -> Self {
        Self {
            rx,
            buf: VecDeque::new(),
            sent_shape: "-".into(),
            own: VecDeque::new(),
            own_shape: "-".into(),
            own_at: None,
            got: 0,
            lost: 0,
            last_rx: None,
            last_any: None,
            log: VecDeque::new(),
            csi: VecDeque::new(),
            csi_macs: HashMap::new(),
            morse: morse::Decoder::default(),
            encrypted: None,
            stream: None,
            dongle_morse: None,
            source: None,
            heard_at: Instant::now(),
            status_at: Instant::now(),
            printed_messages: 0,
            closed: Vec::new(),
        }
    }
}

impl App {
    fn new(simulate: bool, ctx: &egui::Context) -> Self {
        let (tx, rx) = channel();
        let core = Arc::new(Mutex::new(Core::new(rx)));
        let _ = CORE.set(core.clone());
        // Keeps reading and decoding whether or not the window is being drawn.
        let worker = core.clone();
        std::thread::spawn(move || loop {
            {
                let mut core = worker.lock().unwrap();
                core.drain();
                core.report();
            }
            std::thread::sleep(Duration::from_millis(50));
        });
        let mut app = Self {
            core,
            tx,
            links: Vec::new(),
            ports: Vec::new(),
            ports_at: Instant::now() - Duration::from_secs(10),
            sim_stop: None,
            sim_shape: Arc::new(Mutex::new("sine".into())),
            analysis: dsp::Analysis::default(),
            analysed_at: Instant::now(),
            screenshot: {
                let args: Vec<String> = std::env::args().collect();
                args.iter().position(|a| a == "--screenshot").and_then(|i| args.get(i + 1)).map(|path| (path.clone(), Instant::now(), false))
            },
            show_agents: std::env::args().any(|a| a == "--agents"),
            mcp_port: mcp::ports().0,
            sound_settings: String::new(),
            message_text: String::new(),
            message_by_sound: std::env::args().any(|a| matches!(a.as_str(), "--sound" | "--two-tone" | "--audible")),
            name_text: mcp::name(),
            message_note: Arc::new(Mutex::new(None)),
            mcp_problem: None,
            copied: None,
            auto_connect: !simulate,
            body_on: Arc::new(AtomicBool::new(false)),
            csi_rate: 0.0,
            breath: dsp::BandResult::default(),
            heart: dsp::BandResult::default(),
            body_at: Instant::now(),
            morse_text: "HELLO WORLD".into(),
            encrypted_text: String::new(),
            key_entry: Default::default(),
            draft: Default::default(),
            stream_text: String::new(),
            stream_draft: None,
            show_sound: std::env::args().any(|a| matches!(a.as_str(), "--sound" | "--two-tone" | "--audible")),
            sound: None,
        };
        // The sound link starts as it was left, unless a preset is asked for here.
        if !std::env::args().any(|a| matches!(a.as_str(), "--sim" | "--two-tone" | "--audible"))
            && let Some(settings) = mcp::remembered("sound")
        {
            let mut panel = sound::Panel::new();
            panel.restore(&settings);
            app.sound_settings = panel.settings();
            app.sound = Some(panel);
        }
        if std::env::args().any(|a| a == "--body") {
            app.body_on.store(true, Ordering::Relaxed);
            *app.sim_shape.lock().unwrap() = "flat".into();
        }
        if simulate {
            app.start_sim(ctx);
        }
        app
    }

    fn set_shape(&mut self, name: &str) {
        *self.sim_shape.lock().unwrap() = name.to_string();
        for l in self.links.iter_mut() {
            let _ = l.writer.write_all(format!("{name}\n").as_bytes());
        }
    }

    fn start_sim(&mut self, ctx: &egui::Context) {
        let stop = Arc::new(AtomicBool::new(false));
        spawn_sim(self.tx.clone(), self.sim_shape.clone(), self.body_on.clone(), stop.clone(), ctx.clone());
        self.sim_stop = Some(stop);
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
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BACKGROUND.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self) {
        quiet_dongles(None);
        std::thread::sleep(Duration::from_millis(150)); // let "quiet" reach the dongles
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        for port in std::mem::take(&mut self.core.lock().unwrap().closed) {
            self.links.retain(|l| l.port != port);
        }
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
                        Ok(mut l) => {
                            if self.body_on.load(Ordering::Relaxed) {
                                let _ = l.writer.write_all(b"csi\n"); // started with --body
                            }
                            self.links.push(l)
                        }
                        Err(e) => self.core.lock().unwrap().note(format!("{port}: {e}")),
                    }
                }
            }
        }

        // What agents have asked of the sound link, which lives in this window.
        for (id, ask) in mcp::take_sound_asks() {
            let panel = self.sound.get_or_insert_with(sound::Panel::new);
            let result = match ask {
                mcp::SoundAsk::Send(text) => panel.send_text(&text, true).map(|seconds| format!("{seconds:.1}")),
                mcp::SoundAsk::Role(role) => {
                    panel.set_role(match role.as_str() {
                        "receive" => sound::LinkRole::Receiving,
                        "both" => sound::LinkRole::Both,
                        "stop" => sound::LinkRole::Stopped,
                        _ => sound::LinkRole::Sending,
                    });
                    match panel.microphone_problem() {
                        Some(why) => Err(why),
                        None => Ok(panel.role().name().to_string()),
                    }
                }
            };
            mcp::answer_sound(id, result);
        }
        if let Some(sound) = &mut self.sound {
            sound.poll();
            mcp::sound_state(sound.role().name(), sound.playing());
            // The preset and the role are kept, so the next start is as this one was left.
            let settings = sound.settings();
            if settings != self.sound_settings {
                mcp::remember("sound", &settings);
                self.sound_settings = settings;
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some((path, started, asked)) = &mut self.screenshot {
            let after = std::env::args().skip_while(|a| a != "--screenshot-after").nth(1).and_then(|s| s.parse().ok()).unwrap_or(6.0);
            if !*asked && started.elapsed().as_secs_f64() > after {
                *asked = true;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            let picture = ui.ctx().input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(picture) = picture {
                let [width, height] = picture.size;
                match image::save_buffer(&*path, picture.as_raw(), width as u32, height as u32, image::ColorType::Rgba8) {
                    Ok(()) => println!("SCREENSHOT {path}"),
                    Err(e) => println!("SCREENSHOT failed: {e}"),
                }
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ui.ctx().request_repaint();
        }
        // The mailbox stays at the right whichever tab is open.
        egui::Panel::right("messages").default_size(390.0).size_range(300.0..=640.0).show(ui, |ui| self.messages(ui));
        let frame = egui::Frame::central_panel(ui.style()).fill(Color32::TRANSPARENT);
        egui::CentralPanel::default().frame(frame).show(ui, |ui| self.scope(ui));
    }
}

impl App {
    fn cancel_stream(&mut self, core: &mut Core) {
        for link in &mut self.links {
            let mut playback = link.playback.lock().unwrap();
            if playback.active() {
                *playback = Default::default();
                mcp::stream_ended();
                if let Err(e) = link.writer.write_all(b"morse-stop\n") {
                    core.note(format!("{}: {e}", link.port));
                }
            }
        }
    }

    fn stream_controls(&mut self, ui: &mut egui::Ui, core: &mut Core) {
        let private = core.encrypted.is_some();
        let key = core.encrypted.as_ref().and_then(|s| s.key.as_ref());
        let tx_index = self.links.iter().position(|l| sends(&l.role.lock().unwrap()));
        let next = tx_index.and_then(|i| self.links[i].playback.lock().unwrap().next_position());
        let ready = !private || key.is_some();
        ui.horizontal_wrapped(|ui| {
            let label = ui.label("Message");
            if ui.add(egui::TextEdit::multiline(&mut self.stream_text)
                .id(egui::Id::new("stream-message")).desired_rows(1).desired_width(230.0))
                .labelled_by(label.id).changed() {
                self.stream_draft = None;
            }
            let limit = if private { encrypted::MAX_BYTES } else { stream::MAX_TEXT };
            ui.label(format!("{}/{limit} UTF-8 bytes", self.stream_text.len()));
        });
        if let Some(Ok(draft)) = &self.stream_draft {
            if !draft.matches_next(next) { self.stream_draft = None; }
        }
        let message = if self.stream_text.is_empty() || !ready {
            if !ready { ui.weak("Enter the shared key to send encrypted messages."); }
            None
        } else {
            let draft = self.stream_draft.get_or_insert_with(|| {
                let position = match next { Some(p) => p, None => stream::Position::first()? };
                stream::Transfer::new(position, &self.stream_text, key).map(Arc::new)
            });
            match draft {
                Ok(item) => Some(item.clone()),
                Err(e) => { ui.colored_label(AMBER, *e); None }
            }
        };
        ui.horizontal_wrapped(|ui| {
            let enabled = self.sim_stop.is_none() && tx_index.is_some()
                && message.is_some() && !self.body_on.load(Ordering::Relaxed);
            let label = if next.is_some() { "Add to stream" } else { "Start stream" };
            if ui.add_enabled(enabled, egui::Button::new(label)).clicked()
                && let (Some(i), Some(item)) = (tx_index, &message) {
                let link = &mut self.links[i];
                let mut player = link.playback.lock().unwrap();
                let queued = match player.enqueue(item.clone()) {
                    Ok(true) => match link.writer.write_all(b"morse-stop\n") {
                        Ok(()) => true,
                        Err(e) => { *player = Default::default(); core.note(format!("{}: {e}", link.port)); false }
                    },
                    Ok(false) => true,
                    Err(e) => { core.note(e.to_owned()); false }
                };
                if queued {
                    mcp::sent_lossless(self.stream_text.trim(), player.delivered().1 as u64);
                    self.stream_text.clear();
                }
                self.stream_draft = None;
            }
            if ui.add_enabled(next.is_some(), egui::Button::new("Stop stream")).clicked() {
                self.cancel_stream(core);
                self.stream_draft = None;
            }
            if let Some(item) = &message { ui.weak(format!("{:.1} s per transmission", item.seconds)); }
        });
        if let Some(i) = tx_index && let Some(status) = self.links[i].playback.lock().unwrap().status() {
            ui.label(status);
            if *self.links[i].role.lock().unwrap() != "duplex" {
                ui.weak("Delivery is confirmed only when both dongles send and receive: choose Start both on each side.");
            }
        }
    }

    /// The Agents tab: the MCP server's switch, the settings to give an agent,
    /// and what agents have been doing.
    /// The mailbox, always at the right: who is on the air, everything sent
    /// and received in one order, and a box to send from.
    fn messages(&mut self, ui: &mut egui::Ui) {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        let ago = |seconds: u64| if seconds < 90 { format!("{seconds} s ago") } else if seconds < 5400 { format!("{} min ago", seconds / 60) } else { format!("{} h ago", seconds / 3600) };
        let say = |note: &Arc<Mutex<Option<(bool, String)>>>, result: Result<String, String>| {
            *note.lock().unwrap() = Some(match result {
                Ok(text) => (false, text),
                Err(why) => (true, why),
            });
        };
        ui.horizontal(|ui| {
            ui.heading("Messages");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut beep = mcp::beeps();
                if ui.checkbox(&mut beep, "Beep").on_hover_text("A sound when a message arrives.").changed() {
                    mcp::set_beep(beep);
                }
            });
        });

        // ---- who is on the air
        let stations = mcp::stations();
        if stations.is_empty() {
            ui.weak("No other dongle heard yet. It has to be sending: Start sending or Start both on the other side.");
        }
        for station in stations.iter().take(4) {
            ui.horizontal_wrapped(|ui| {
                let live = station.heard_seconds_ago < 3;
                // A dot: green while its packets are arriving.
                let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 14.0), egui::Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.5, if live { GREEN } else { Color32::from_gray(90) });
                ui.label(RichText::new(&station.who).strong());
                ui.weak(match (live, station.signal) {
                    (true, Some(dbm)) => format!("on the air, {dbm:.0} dBm"),
                    _ => format!("last heard {}", ago(station.heard_seconds_ago)),
                });
                if let Some(seconds) = station.announced_seconds_ago {
                    ui.weak(format!("· said its name {}", ago(seconds)));
                }
            });
        }

        // ---- this machine's name, and saying it on the air
        ui.horizontal_wrapped(|ui| {
            ui.label("This machine");
            let edit = ui.add(egui::TextEdit::singleline(&mut self.name_text).desired_width(84.0).char_limit(mcp::MAX_NAME).hint_text("NAME"))
                .on_hover_text("Letters and digits, up to 8. Sent as ID <name>.");
            if edit.changed() {
                self.name_text = self.name_text.to_uppercase();
            }
            if edit.lost_focus() && !self.name_text.is_empty() && self.name_text != mcp::name() {
                if let Err(why) = mcp::set_name(&self.name_text) {
                    say(&self.message_note, Err(why));
                }
            }
            let named = !mcp::name().is_empty();
            if ui.add_enabled(named, egui::Button::new("Say once")).on_hover_text("Send ID <name> one time.").clicked() {
                say(&self.message_note, mcp::send_from_window(&format!("ID {}", mcp::name())).map(|(text, seconds, _)| format!("Sending {text}: {seconds:.0} s.")));
            }
            let mut keep = mcp::announcing();
            if ui.add_enabled(named, egui::Checkbox::new(&mut keep, "Keep saying")).on_hover_text("The dongle repeats ID <name> between messages, so anyone listening knows who is here. It is put in the Start both role so that it still hears.").changed() {
                // Switching the dongle's role can take seconds: not on the window's thread.
                let note = self.message_note.clone();
                std::thread::spawn(move || {
                    let result = mcp::announce(keep);
                    *note.lock().unwrap() = Some(match result {
                        Ok(text) => (false, text),
                        Err(why) => (true, why),
                    });
                });
            }
        });
        ui.separator();

        // ---- the box to send from, at the bottom
        let lossless = matches!(lossless_status(None), Ok(Some(_)));
        let sending = mcp::sending();
        egui::Panel::bottom("message-box").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Send by");
                ui.selectable_value(&mut self.message_by_sound, false, "Radio").on_hover_text("Through the dongle, as Morse in its transmit power.");
                ui.selectable_value(&mut self.message_by_sound, true, "Sound").on_hover_text("Through this laptop's speaker, with the preset chosen in the Sound tab. The other laptop has to be listening.");
            });
            let by_sound = self.message_by_sound;
            let sending = if by_sound { self.sound.as_ref().is_some_and(|s| s.playing()) } else { sending };
            ui.horizontal(|ui| {
                let hint = if by_sound { "Any text, through the speaker" } else if lossless { "Any text, on the lossless stream" } else { "Letters, digits and spaces" };
                let width = (ui.available_width() - 70.0).max(80.0);
                let edit = ui.add(egui::TextEdit::singleline(&mut self.message_text).desired_width(width).hint_text(hint));
                let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                // A message is taken at any time and waits its turn.
                let ready = !self.message_text.trim().is_empty();
                let click = ui.add_enabled(ready, egui::Button::new("Send")).clicked();
                if ready && (enter || click) {
                    let text = self.message_text.trim().to_string();
                    let result = if by_sound {
                        self.sound.get_or_insert_with(sound::Panel::new).send_text(&text, false).map(|seconds| if seconds > 0.0 { format!("Playing through the speaker: {seconds:.0} s.") } else { "Plays when the speaker is free.".to_string() })
                    } else if lossless {
                        lossless_send(&text, None).map(|(place, seconds)| {
                            mcp::sent_lossless(&text, place);
                            format!("Message {place} of the lossless stream: {seconds:.0} s a pass, repeated until confirmed.")
                        })
                    } else {
                        mcp::send_from_window(&text).map(|(text, seconds, ahead)| match ahead {
                            0 => format!("Sending {text}: {seconds:.0} s on the air."),
                            1 => format!("{text} goes out after the message on the air now."),
                            n => format!("{text} goes out after {n} others."),
                        })
                    };
                    if result.is_ok() {
                        self.message_text.clear();
                    }
                    say(&self.message_note, result);
                    edit.request_focus();
                }
            });
            match (sending, self.message_note.lock().unwrap().as_ref()) {
                (_, Some((true, why))) => ui.colored_label(AMBER, why),
                (true, Some((false, note))) => ui.colored_label(BLUE, match mcp::waiting_to_send() {
                    0 => format!("SENDING · {note}"),
                    n => format!("SENDING · {n} more waiting · {note}"),
                }),
                (true, None) => ui.colored_label(BLUE, "SENDING…"),
                (false, Some((false, note))) => ui.weak(note),
                (false, None) if by_sound => ui.weak(match self.sound.as_ref().map(|s| s.role()) {
                    Some(sound::LinkRole::Both) => "Goes through the speaker with this machine's ID, and again until the other side confirms it.",
                    Some(sound::LinkRole::Receiving) => "The sound link is set to receive only: choose Start both in the Sound tab.",
                    Some(sound::LinkRole::Stopped) => "The sound link is stopped: choose Start sending or Start both in the Sound tab.",
                    _ => "Goes through the speaker once. This laptop is not listening: Start both in the Sound tab to hear answers and confirmations.",
                }),
                (false, None) => ui.weak(if lossless { "Goes on the lossless stream: exact, slow, repeated until confirmed.".to_string() } else { format!("Goes as plain Morse: about {:.1} s a character, nothing confirms it arrived.", 2.3 * morse::speed() as f64 / 10.0) }),
            };
            ui.add_space(2.0);
        });

        // ---- everything sent and received, in the order it happened here
        let mail = mcp::mailbox();
        egui::ScrollArea::vertical().id_salt("mailbox").stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            if mail.is_empty() {
                ui.weak("Nothing sent or received yet.");
            } else {
                ui.weak("Numbered in the order sent or received on this machine.");
            }
            let mut day = None;
            for entry in &mail {
                let at: chrono::DateTime<chrono::Local> = entry.at.into();
                if day != Some(at.date_naive()) {
                    day = Some(at.date_naive());
                    ui.add_space(4.0);
                    ui.weak(at.format("%A %-d %B").to_string());
                }
                ui.add_space(4.0);
                let colour = if entry.outgoing { BLUE } else { GREEN };
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("#{}", entry.number)).monospace().weak());
                    ui.label(RichText::new(at.format("%H:%M:%S").to_string()).monospace().weak());
                    if entry.pending {
                        let state = entry.how.trim_start_matches("plain · ");
                        ui.colored_label(if state.starts_with("not sent") { RED } else { AMBER }, RichText::new(state.to_uppercase()).strong());
                    } else {
                        ui.colored_label(colour, if entry.outgoing { "sent".to_string() } else { format!("from {}", entry.who) });
                    }
                    if let Some((times, last)) = entry.again {
                        let last: chrono::DateTime<chrono::Local> = last.into();
                        ui.colored_label(AMBER, format!("×{times}, last {}", last.format("%H:%M:%S"))).on_hover_text("The sender is repeating this message. It is listed once.");
                    }
                });
                ui.add(egui::Label::new(RichText::new(&entry.text).size(16.0).color(colour)).wrap().selectable(true));
                ui.label(RichText::new(&entry.how).small().weak());
            }
        });
    }

    fn agents(&mut self, ui: &mut egui::Ui) {
        ui.ctx().request_repaint_after(Duration::from_millis(500));
        egui::ScrollArea::vertical().id_salt("agents-page").show(ui, |ui| self.agents_page(ui));
    }

    fn agents_page(&mut self, ui: &mut egui::Ui) {
        ui.heading("Agents");
        ui.label("MalCom Scope is an MCP server: an AI agent connected to it can send text over the radio link and read what arrives, so two agents on two machines, each with a dongle, can talk.");
        ui.add_space(4.0);

        let (wanted, listening) = mcp::ports();
        ui.horizontal_wrapped(|ui| {
            match listening {
                Some(_) => {
                    if ui.button("Stop MCP server").on_hover_text("Close the port. Agents can no longer connect until it is started again.").clicked() {
                        mcp::stop();
                        self.mcp_problem = None;
                    }
                }
                None => {
                    if ui.button("Start MCP server").clicked() {
                        mcp::set_enabled(true);
                        mcp::set_port(self.mcp_port);
                        self.mcp_problem = mcp::start().err();
                    }
                }
            }
            ui.label("Port");
            ui.add(egui::DragValue::new(&mut self.mcp_port).range(1024..=65535).speed(1.0)).on_hover_text("The port agents connect to on this machine. Change it if another program has this one.");
            if self.mcp_port != wanted {
                let label = if listening.is_some() { format!("Move to port {}", self.mcp_port) } else { format!("Use port {}", self.mcp_port) };
                if ui.button(label).clicked() {
                    self.mcp_problem = mcp::change_port(self.mcp_port).err();
                }
            }
            match (mcp::ports().1, &self.mcp_problem) {
                (_, Some(why)) => ui.colored_label(RED, format!("Could not listen: {why}. Another program has the port; choose another.")),
                (Some(port), _) if mcp::enabled() => ui.colored_label(GREEN, format!("Running on http://127.0.0.1:{port}/mcp, this machine only")),
                (Some(_), _) => ui.colored_label(AMBER, "Running, with every tool switched off"),
                (None, _) => ui.colored_label(Color32::GRAY, "Stopped: agents cannot connect"),
            };
        });
        ui.weak("Anything running on this machine can connect while it runs, and so can make the dongle transmit. Requests from web pages are refused. Agents' settings below hold the port: copy them again after changing it.");
        ui.separator();

        // ---- settings to copy
        let port = listening.unwrap_or(wanted);
        let program = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "malcom-ui".into());
        ui.heading("Connect an agent");
        ui.label("Keep this window's program running; the agent talks to it.");
        let settings: [(&'static str, &str, &str, String); 3] = [
            ("claude-code", "Claude Code", "Run this once in a terminal:", mcp::claude_command(port)),
            ("claude-json", "Claude Desktop, or a .mcp.json file in a project", "Add this to the settings file:", mcp::claude_json(&program, port)),
            ("codex", "Codex", "Add this to ~/.codex/config.toml:", mcp::codex_toml(&program, port)),
        ];
        for (key, name, how, text) in settings {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).strong());
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(text.clone());
                    self.copied = Some((key, Instant::now()));
                }
                if self.copied.is_some_and(|(k, at)| k == key && at.elapsed() < Duration::from_secs(2)) {
                    ui.colored_label(GREEN, "Copied");
                }
            });
            ui.weak(how);
            ui.add(egui::Label::new(RichText::new(text).monospace()).selectable(true).wrap());
        }
        ui.separator();

        // ---- what agents can do, and have done
        ui.columns(2, |columns| {
            columns[0].heading("Tools");
            for (name, what) in mcp::TOOLS {
                columns[0].horizontal_wrapped(|ui| {
                    ui.label(RichText::new(name).monospace().color(GREEN));
                    ui.label(what);
                });
            }
            columns[0].weak("Limits and a worked conversation are in docs/MCP.md.");
            columns[1].heading("MCP messages");
            let recent = mcp::activity();
            if recent.is_empty() {
                columns[1].weak("No agent has connected yet.");
            }
            for request in recent.iter().take(40) {
                let at: chrono::DateTime<chrono::Local> = request.at.into();
                columns[1].horizontal_wrapped(|ui| {
                    ui.label(RichText::new(at.format("%H:%M:%S").to_string()).monospace().weak());
                    ui.label(RichText::new(&request.what).monospace().color(if request.worked { GREEN } else { AMBER }));
                    if !request.arguments.is_empty() {
                        ui.label(RichText::new(&request.arguments).monospace());
                    }
                });
                if !request.answer.is_empty() {
                    let answer = if request.worked { RichText::new(&request.answer).small().weak() } else { RichText::new(&request.answer).small().color(AMBER) };
                    columns[1].add(egui::Label::new(answer).wrap().selectable(true));
                }
            }
        });
    }

    fn scope(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading("MalCom Scope");
            ui.separator();
            if ui.selectable_label(!self.show_sound && !self.show_agents, "Radio scope").clicked() {
                (self.show_sound, self.show_agents) = (false, false);
            }
            if ui.selectable_label(self.show_sound && !self.show_agents, "Sound").clicked() {
                (self.show_sound, self.show_agents) = (true, false);
            }
            if ui.selectable_label(self.show_agents, "Agents").clicked() {
                self.show_agents = true;
            }
            if (!self.show_sound || self.show_agents) && let Some(panel) = &self.sound {
                panel.show_activity(ui);
            }
        });
        ui.separator();
        if self.show_agents {
            self.agents(ui);
            return;
        }
        if self.show_sound {
            self.sound.get_or_insert_with(sound::Panel::new).show(ui);
            return;
        }

        let ctx = ui.ctx().clone();
        let core_arc = self.core.clone();
        let mut core = core_arc.lock().unwrap();
        core.drain();
        // ---- radio connections
        ui.horizontal_wrapped(|ui| {
            if self.ports.is_empty() {
                ui.label("No dongle found on USB.");
            }
            for port in self.ports.clone() {
                let open = self.links.iter().any(|l| l.port == port);
                let short = port.rsplit('/').next().unwrap_or(&port).to_string();
                let mark = if open { "connected" } else { "connect" };
                if ui.selectable_label(open, format!("{short}: {mark}")).clicked() {
                    if open {
                        quiet_dongles(Some(&port));
                        if let Some(l) = self.links.iter().find(|l| l.port == port) {
                            l.stop.store(true, Ordering::Relaxed);
                        }
                        self.links.retain(|l| l.port != port);
                    } else {
                        self.stop_sim();
                        match open_link(&port, self.tx.clone(), ctx.clone()) {
                            Ok(l) => self.links.push(l),
                            Err(e) => core.note(format!("{short}: {e}")),
                        }
                    }
                }
                // What this dongle is doing, and the buttons that change it.
                let mut failed = None;
                if let Some(l) = self.links.iter_mut().find(|l| l.port == port) {
                    let role = l.role.lock().unwrap().clone();
                    let (text, color) = match role.as_str() {
                        "tx" => ("SENDING", BLUE),
                        "duplex" => ("SENDING + RECEIVING", AMBER),
                        "rx" => ("RECEIVING", GREEN),
                        "idle" => ("STOPPED", Color32::GRAY),
                        _ => ("...", Color32::GRAY),
                    };
                    ui.label(RichText::new(text).strong().color(color));
                    for (label, command, active) in [
                        ("Start sending", "tx", role == "tx"),
                        ("Start receiving", "rx", role == "rx"),
                        ("Start both", "duplex", role == "duplex"),
                        ("Stop", "idle", role == "idle"),
                    ] {
                        if ui.add_enabled(!active, egui::Button::new(label)).clicked() {
                            if let Err(e) = l.writer.write_all(format!("{command}\n").as_bytes()) {
                                failed = Some(format!("{short}: {e}"));
                            } else if command == "rx" || command == "duplex" {
                                core.new_listening_session();
                            }
                        }
                    }
                }
                if let Some(f) = failed {
                    core.note(f);
                }
                ui.separator();
            }
            ui.separator();
            let sim = self.sim_stop.is_some();
            if ui.selectable_label(sim, "Simulate").clicked() {
                self.cancel_stream(&mut core);
                core.new_listening_session();
                if sim {
                    self.stop_sim();
                } else {
                    self.start_sim(&ctx);
                    core.buf.clear();
                    core.last_rx = None;
                }
            }
            if sim {
                ui.colored_label(AMBER, "simulated data, no radio");
            }
        });

        let mut private = core.encrypted.is_some();
        ui.horizontal_wrapped(|ui| {
            if ui.checkbox(&mut private, "Encrypted Morse").changed() {
                use zeroize::Zeroize;
                self.cancel_stream(&mut core);
                self.stream_draft = None;
                self.stream_text.clear();
                self.key_entry.zeroize();
                self.draft = Default::default();
                core.set_encrypted(private.then(encrypted::Session::default));
            }
            if private {
                let label = ui.label("Shared key (64 hex digits)");
                if ui.add(egui::TextEdit::singleline(&mut *self.key_entry)
                    .id(egui::Id::new("mc1-key")).password(true).hint_text("Enter shared key"))
                    .labelled_by(label.id).changed() {
                    self.cancel_stream(&mut core);
                    self.stream_draft = None;
                    core.set_encrypted(Some(encrypted::Session::new(encrypted::parse_key(&self.key_entry))));
                    self.draft = Default::default();
                }
            }
            let mut reliable = core.stream.is_some();
            if ui.checkbox(&mut reliable, "Lossless stream").changed() {
                self.cancel_stream(&mut core);
                self.stream_draft = None;
                core.stream = reliable.then(stream::Receiver::default);
                let session = core.encrypted.take().map(|s| encrypted::Session::new(s.key));
                core.set_encrypted(session);
            }
        });
        if core.stream.is_some() {
            self.stream_controls(ui, &mut core);
        } else {
        ui.horizontal_wrapped(|ui| {
            let label = ui.label("Morse message");
            let wire = if let Some(session) = &core.encrypted {
                let edit = egui::TextEdit::multiline(&mut self.encrypted_text)
                    .id(egui::Id::new("mc1-message")).hint_text("Type a message")
                    .desired_rows(1).desired_width(230.0);
                if ui.add(edit).labelled_by(label.id).changed() {
                    self.draft = Default::default();
                }
                let size = self.encrypted_text.len();
                ui.label(format!("{size}/19 UTF-8 bytes"));
                if let Some(key) = &session.key {
                    match self.draft.prepare(key, &self.encrypted_text) {
                        Ok(wire) => {
                            ui.label(format!("Estimated airtime {:.1} s", morse::airtime_seconds(wire)));
                            Some(wire.to_owned())
                        }
                        Err(e) => {
                            ui.colored_label(AMBER, e);
                            None
                        }
                    }
                } else {
                    ui.weak("Enter the shared key on this laptop.");
                    None
                }
            } else {
                ui.add(egui::TextEdit::singleline(&mut self.morse_text).desired_width(230.0))
                    .labelled_by(label.id);
                let text = self.morse_text.trim();
                let valid = !text.is_empty() && text.len() <= 80
                    && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b' ');
                if !valid { ui.weak("Use 1–80 letters, digits or spaces."); }
                valid.then(|| text.to_owned())
            };
            let repeat_wire = if private { self.draft.repeat() } else { wire.as_deref() };
            if let Some(retry) = repeat_wire && private && Some(retry) != wire.as_deref() {
                ui.label(format!("Repeat {:.1} s/frame", morse::airtime_seconds(retry)));
            }
            let connected = self.sim_stop.is_none() && self.links.iter()
                .any(|l| !private || sends(&l.role.lock().unwrap()));
            let send = ui.add_enabled(connected && wire.is_some(), egui::Button::new("Send once")).clicked();
            let repeat = ui.add_enabled(connected && repeat_wire.is_some(), egui::Button::new("Repeat message")).clicked();
            let stop = ui.add_enabled(connected, egui::Button::new("Stop Morse")).clicked();
            let command = if send {
                wire.as_ref().map(|w| format!("morse {w}\n"))
            } else if repeat {
                repeat_wire.map(|w| format!("morse-loop {w}\n"))
            } else if stop {
                Some(String::from("morse-stop\n"))
            } else {
                None
            };
            if let Some(line) = command {
                let mut errors = Vec::new();
                let mut submitted = false;
                for link in &mut self.links {
                    if private && !sends(&link.role.lock().unwrap()) { continue; }
                    if let Err(e) = link.writer.write_all(line.as_bytes()) {
                        errors.push(format!("{}: {e}", link.port));
                    } else {
                        submitted = true;
                    }
                }
                for error in errors {
                    core.note(error);
                }
                if send && !private && submitted && let Some(text) = &wire {
                    mcp::sent(&text.to_uppercase());
                }
                if private && submitted && !stop {
                    let sent = if repeat { repeat_wire } else { wire.as_deref() };
                    if let Some(w) = sent { self.draft.submitted(w.to_owned()); }
                }
            }
        });
        }
        ui.horizontal(|ui| {
            ui.label("Morse speed:").on_hover_text("How fast this machine's dongle sends Morse. The other side follows by itself if its dongle and scope are up to date; faster needs a stronger link.");
            for (unit, label, hint) in [
                (10, "1×", "10 packets a unit, about 2.3 s a character. Stands a weak link."),
                (5, "2×", "5 packets a unit, about 1.2 s a character. For a strong link: a few packets in a hundred lost."),
                (3, "3.3×", "3 packets a unit, about 0.7 s a character. Only for a very strong link, and still misreads now and then."),
            ] {
                if ui.selectable_label(morse::speed() == unit, label).on_hover_text(hint).clicked() {
                    mcp::set_speed(unit);
                }
            }
            ui.separator();
            ui.label("Transmit shape:");
            for name in ALL_SHAPES {
                let ours = if core.own_at.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) { &core.own_shape } else { &core.sent_shape };
                if ui.selectable_label(ours == name, name).clicked() {
                    self.set_shape(name);
                }
            }
            ui.weak("(needs the transmitter on USB, or use its BOOT button)");
            ui.separator();
            let on = self.body_on.load(Ordering::Relaxed);
            if ui.selectable_label(on, "Body sensing").clicked() {
                if !on { self.cancel_stream(&mut core); }
                self.body_on.store(!on, Ordering::Relaxed);
                core.csi.clear();
                core.csi_macs.clear();
                self.breath = dsp::BandResult::default();
                self.heart = dsp::BandResult::default();
                let cmd = if on { "nocsi\n" } else { "csi\n" };
                for l in self.links.iter_mut() {
                    let _ = l.writer.write_all(cmd.as_bytes());
                }
                if !on {
                    self.set_shape("flat"); // steady power, so only the body changes the signal
                }
            }
        });
        ui.separator();

        // ---- analysis, a few times per second
        let rssi: Vec<f64> = core.buf.iter().filter_map(|s| s.rssi).collect();
        let has_rx = rssi.len() == core.buf.len() && !rssi.is_empty();
        if self.analysed_at.elapsed() > Duration::from_millis(250) {
            self.analysed_at = Instant::now();
            self.analysis = if has_rx { dsp::analyse(&rssi) } else { dsp::Analysis::default() };
        }
        let live = core.last_any.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
        let listening = self.links.iter().any(|l| matches!(l.role.lock().unwrap().as_str(), "rx" | "duplex"));
        let a = self.analysis.clone();

        // ---- headline
        // Our own dongle is sending, and another dongle is heard as well.
        let we_send = core.own_at.is_some_and(|t| t.elapsed() < Duration::from_secs(1));
        ui.horizontal(|ui| {
            if has_rx && we_send {
                ui.vertical(|ui| {
                    ui.label("We send");
                    ui.label(big(core.own_shape.to_uppercase(), BLUE));
                });
                ui.add_space(30.0);
            }
            ui.vertical(|ui| {
                ui.label(if has_rx { "They send" } else { "We send" });
                ui.label(big(core.sent_shape.to_uppercase(), if has_rx { VIOLET } else { BLUE }));
            });
            ui.add_space(30.0);
            ui.vertical(|ui| {
                ui.label(if has_rx { "Detected in what we receive from them" } else { "Detected from signal strength" });
                if !live {
                    ui.label(big("NO SIGNAL", RED));
                } else if !has_rx && listening {
                    ui.label(big("NOBODY HEARD", AMBER)).on_hover_text("This dongle is listening and no packet from another dongle is arriving. The other dongle has to be sending (Start sending or Start both there) and in range.");
                } else if !has_rx {
                    ui.label(big("SENDING ONLY", AMBER)).on_hover_text("This dongle only sends, so nothing is received here to detect a shape in. Start both makes it listen as well.");
                } else if let Some((name, score)) = a.detected() {
                    let ok = name == core.sent_shape;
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
                let tx_v: Vec<f64> = core.buf.iter().map(|s| s.tx_dbm).collect();
                let total = core.got + core.lost;
                ui.label(format!(
                    "their sent vs our received match: {}",
                    if has_rx { format!("{:.2}", dsp::pearson(&tx_v, &rssi)) } else { "-".into() }
                ));
                ui.label(format!(
                    "signal: {}   swing {:.1} dB",
                    rssi.last().map_or("-".into(), |v| format!("{v:.0} dBm")),
                    a.swing_db
                ));
                ui.label(format!(
                    "packets {}   lost {:.1}%   period {}",
                    core.got,
                    if total > 0 { 100.0 * core.lost as f64 / total as f64 } else { 0.0 },
                    a.period_s.map_or("-".into(), |p| format!("{p:.2} s"))
                ));
            });
        });
        ui.separator();

        // ---- Morse
        if core.stream.is_some() {
            let rx = core.stream.as_ref().unwrap();
            ui.label("Received stream");
            if rx.gaps() > 0 {
                ui.weak(format!("Waiting for an earlier message · {} buffered", rx.gaps()));
            } else if rx.receipts.is_empty() {
                ui.weak("Listening for the first verified message.");
            }
            if rx.rejected > 0 { ui.weak(format!("Rejected frames: {}", rx.rejected)); }
            egui::ScrollArea::vertical().id_salt("stream-history").stick_to_bottom(true).max_height(110.0).show(ui, |ui| {
                for item in &rx.receipts {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(GREEN, "Verified");
                        ui.monospace(&item.text);
                        if item.repaired > 0 || item.reconstructed { ui.weak("recovered"); }
                    });
                }
            });
        } else if let Some(session) = &core.encrypted {
            ui.horizontal_wrapped(|ui| {
                ui.label("Encrypted Morse receiver");
                if session.failed {
                    ui.colored_label(AMBER, "Message could not be verified.");
                } else if core.morse.reading() {
                    ui.label("Receiving frame…");
                } else if session.verified.is_empty() {
                    ui.weak("Waiting for a verified frame.");
                }
            });
            egui::ScrollArea::vertical().id_salt("verified-morse").max_height(90.0).show(ui, |ui| {
                for (n, text) in session.verified.iter().enumerate() {
                    ui.push_id(n, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(GREEN, format!("Verified · {} bytes", text.len()));
                            ui.monospace(text);
                        });
                        ui.collapsing("UTF-8 bytes", |ui| {
                            ui.monospace(data_encoding::HEXLOWER.encode(text.as_bytes()));
                        });
                    });
                }
            });
        } else {
            ui.horizontal(|ui| {
                ui.label("Morse read from signal strength:");
                match core.morse.messages.last() {
                    Some(m) => ui.label(RichText::new(m).size(22.0).strong().color(GREEN)),
                    None => ui.label(RichText::new("nothing yet").size(22.0).color(Color32::GRAY)),
                };
                if core.morse.armed {
                    ui.colored_label(AMBER, format!("reading: {}", core.morse.partial()));
                }
                if let Some((m, at)) = &core.dongle_morse {
                    ui.separator();
                    ui.label(format!("dongle read: {m} ({:.0} s ago)", at.elapsed().as_secs_f64()));
                }
                if core.morse.messages.len() > 1 {
                    let n = core.morse.messages.len();
                    ui.weak(format!("earlier: {}", core.morse.messages[n.saturating_sub(4)..n - 1].join(" | ")));
                }
            });
        }
        ui.separator();

        // ---- traces
        // Once another dongle is heard, `buf` is its transmission: the power it
        // states in each packet, and how strongly each arrived here. Our own
        // transmission is a third thing, drawn first when we are sending too.
        let t_end = core.buf.back().map_or(0.0, |s| s.seq as f64 / dsp::RATE_HZ);
        let sent: Vec<[f64; 2]> = core.buf.iter().map(|s| [s.seq as f64 / dsp::RATE_HZ - t_end, s.tx_dbm]).collect();
        let recv: Vec<[f64; 2]> = core
            .buf
            .iter()
            .filter_map(|s| s.rssi.map(|r| [s.seq as f64 / dsp::RATE_HZ - t_end, r]))
            .collect();
        let own_end = core.own.back().map_or(0.0, |s| s.0 as f64 / dsp::RATE_HZ);
        let own: Vec<[f64; 2]> = core.own.iter().map(|s| [s.0 as f64 / dsp::RATE_HZ - own_end, s.1]).collect();
        let both = has_rx && we_send;
        let body_on = self.body_on.load(Ordering::Relaxed);
        let rows = 3.0 + f32::from(u8::from(body_on)) + f32::from(u8::from(both));
        let h = ((ui.available_height() - 110.0 - if both { 24.0 } else { 0.0 }) / rows).max(70.0);
        let power = |ui: &mut egui::Ui, id: &str, points: Vec<[f64; 2]>, color: Color32| {
            Plot::new(id.to_string())
                .height(h)
                .allow_scroll(false)
                .allow_drag(false)
                .allow_zoom(false)
                .include_x(-10.0)
                .include_x(0.0)
                .include_y(0.0)
                .include_y(22.0)
                .show(ui, |p| {
                    p.line(Line::new(id.to_string(), points).color(color).width(2.0));
                });
        };
        if both {
            ui.label("We send: this dongle's transmit power (dBm) over the last 10 seconds");
            power(ui, "we-send", own, BLUE);
        }
        if has_rx {
            ui.label("They send: the other dongle's transmit power (dBm), as its packets state it");
            power(ui, "sent", sent, VIOLET);
            ui.label("We receive: how strongly those packets arrive here (dBm)");
        } else {
            ui.label("We send: this dongle's transmit power (dBm) over the last 10 seconds");
            power(ui, "sent", sent, BLUE);
            ui.label(if listening { "We receive: nothing yet. No other dongle's packets are arriving." } else { "We receive: nothing. This dongle only sends." });
        }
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
                for l in &core.log {
                    ui.weak(l);
                }
            });
        });

        // ---- body sensing
        if body_on {
            if self.body_at.elapsed() > Duration::from_millis(1000) && core.csi.len() > 200 {
                self.body_at = Instant::now();
                let span_s = (core.csi.back().unwrap().0 - core.csi.front().unwrap().0) as f64 / 1e6;
                self.csi_rate = if span_s > 0.0 { (core.csi.len() - 1) as f64 / span_s } else { 0.0 };
                let (breath, heart) = core.body();
                self.breath = breath;
                self.heart = heart;
            }
            ui.separator();
            ui.horizontal(|ui| {
                let rate = self.csi_rate;
                let half = ui.available_width() / 2.0 - 8.0;
                for (title, res, color) in [("Breathing", &self.breath, GREEN), ("Heartbeat (experimental)", &self.heart, RED)] {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(title);
                            match res.rate {
                                Some((per_min, strength)) => {
                                    let c = if strength > 0.5 { color } else { Color32::GRAY };
                                    ui.label(RichText::new(format!("{per_min:.0} / min")).size(22.0).strong().color(c));
                                    ui.weak(format!("repeat strength {:.0}%, subcarrier {}", strength * 100.0, res.subcarrier));
                                }
                                None => {
                                    ui.label(RichText::new("-").size(22.0).color(Color32::GRAY));
                                    ui.weak(format!("{} measurements, {rate:.0} per second; needs {BODY_MIN_S:.0} s of them", core.csi.len()));
                                }
                            }
                        });
                        Plot::new(title).height(h - 30.0).width(half).allow_scroll(false).allow_drag(false).allow_zoom(false).show_axes([true, false]).show(ui, |p| {
                            let n = res.trace.len();
                            let pts: Vec<[f64; 2]> =
                                res.trace.iter().enumerate().map(|(i, v)| [(i as f64 - n as f64) / BODY_HZ, *v]).collect();
                            p.line(Line::new(title, pts).color(color).width(1.8));
                        });
                    });
                }
            });
        }
    }
}

/// `--replay <file>`: run the Morse decoder over recorded receiver lines and
/// print what it reads, without opening a window.
fn replay(path: &str) {
    let text = std::fs::read_to_string(path).expect("cannot read the recording");
    // Three readers over the same slots: the ordinary decoder on the received
    // signal, the frame decoder on the received signal (what encrypted Morse
    // and the lossless test use), and the frame decoder on a clean signal
    // rebuilt from each packet's own record of its transmit power, which is
    // what the transmitter actually sent.
    let mut plain = morse::Decoder::default();
    plain.verbose = true;
    let mut heard = morse::Decoder::for_encrypted_frames();
    let mut truth = morse::Decoder::for_encrypted_frames();
    let mut lossless = stream::Receiver::default();
    let mut sent: Vec<(u64, String)> = Vec::new();
    let mut read: Vec<(u64, Option<String>, &'static str)> = Vec::new();
    let (mut last, mut packets, mut lost, mut slot) = (None::<u32>, 0u32, 0u32, 0u64);
    let mut level;
    let mut step = |rssi: Option<f64>, level: Option<f64>, slot: &mut u64| {
        *slot += 1;
        plain.feed(rssi);
        heard.feed(rssi);
        truth.feed(level);
        if let Some(Ok(frame)) = truth.take_frame() {
            sent.push((*slot, frame));
        }
        if let Some(frame) = heard.take_frame() {
            let mut outcome = "";
            if let Ok(text) = &frame {
                if text.starts_with("RD1 ") || text.starts_with("RS1 ") {
                    let (before, had) = (lossless.rejected, lossless.receipts.len());
                    lossless.accept_recorded(text);
                    outcome = if lossless.rejected > before {
                        "lossless test rejected it"
                    } else if lossless.receipts.len() > had {
                        "lossless test accepted it and verified the whole message"
                    } else {
                        "lossless test accepted it"
                    };
                }
            }
            read.push((*slot, frame.ok(), outcome));
        }
    };
    for line in text.lines() {
        if let Some(Msg::Rx { seq, rssi, tx_dbm, .. }) = parse(line) {
            if let Some(l) = last {
                if seq > l && seq - l < 200 {
                    for _ in l + 1..seq {
                        // A lost packet's power is unknown, and it is more often a
                        // low-power one; the decoder's vote of neighbours decides.
                        step(None, None, &mut slot);
                        lost += 1;
                    }
                } else {
                    println!("transmitter restarted at packet {seq}");
                }
            }
            level = if tx_dbm > 10.0 { -60.0 } else { -80.0 };
            step(Some(rssi), Some(level), &mut slot);
            packets += 1;
            last = Some(seq);
        }
    }
    println!("{packets} packets, {lost} lost ({:.1}%)", 100.0 * lost as f64 / (packets + lost).max(1) as f64);
    for m in &plain.messages {
        println!("MORSE {m}");
    }
    println!("unfinished: {:?}", plain.partial());

    println!("\nFrame by frame: what was sent, and what the frame decoder read from the signal");
    let (mut exact, mut one_off, mut accepted, mut used) = (0, 0, 0, vec![false; read.len()]);
    let (mut chars, mut wrong) = (0usize, 0usize);
    let mut errors: Vec<Option<usize>> = Vec::new();
    for (end, text) in &sent {
        // An unreadable letter ('?') in the rebuilt text counts as a short one.
        let seconds = morse::airtime_seconds(text.replace('?', "E").trim());
        let start = end.saturating_sub((seconds * dsp::RATE_HZ) as u64);
        // Of the readings that finished while this frame was on the air (or just
        // after), the one closest to what was sent.
        let near = read
            .iter()
            .enumerate()
            .filter(|(i, r)| !used[*i] && r.0 > start + 50 && r.0 < end + 150)
            .min_by_key(|(_, r)| r.1.as_deref().map_or(usize::MAX, |got| edit_distance(text, got)));
        let n = text.chars().count();
        match near {
            Some((i, (_, Some(got), outcome))) => {
                used[i] = true;
                let d = edit_distance(text, got);
                errors.push(Some(d));
                chars += n;
                wrong += d.min(n);
                exact += usize::from(d == 0);
                one_off += usize::from(d == 1);
                accepted += usize::from(outcome.contains("accepted"));
                let how = match d {
                    0 => "exactly.".to_string(),
                    _ => format!("with {d} of {n} characters wrong, as {got:?}."),
                };
                println!("  sent {seconds:>4.0} s {text:?}\n      read {how} {outcome}");
            }
            Some((i, (_, None, _))) => {
                used[i] = true;
                errors.push(None);
                println!("  sent {seconds:>4.0} s {text:?}\n      given up on part-way.");
            }
            None => {
                errors.push(None);
                println!("  sent {seconds:>4.0} s {text:?}\n      not read at all.");
            }
        }
    }
    let stray = read.iter().enumerate().filter(|(i, r)| !used[*i] && r.1.is_some()).count();
    println!(
        "SUMMARY {} frames sent in full; {exact} read exactly; {one_off} read with one character wrong; {accepted} accepted by the lossless test; {} whole message(s) verified; {stray} stray reading(s); {wrong} of {chars} characters wrong in the frames that were read",
        sent.len(),
        lossless.receipts.len()
    );
    let count = |want: Option<usize>| errors.iter().filter(|e| **e == want).count();
    println!(
        "ERRORS per sent frame: none {}, one {}, two {}, three {}, more {}, not read or given up {}",
        count(Some(0)),
        count(Some(1)),
        count(Some(2)),
        count(Some(3)),
        errors.iter().filter(|e| e.is_some_and(|d| d > 3)).count(),
        count(None)
    );
    for r in &lossless.receipts {
        println!("LOSSLESS {} verified: {:?} ({} data parts, {} repaired, missing part rebuilt: {})", data_encoding::HEXUPPER.encode(&r.id), r.text, r.parts, r.repaired, r.reconstructed);
    }
    for (id, have, need) in lossless.incomplete() {
        println!("LOSSLESS {} incomplete: {have} of {need} data parts", data_encoding::HEXUPPER.encode(id));
    }
}

/// How many single-character insertions, deletions or replacements turn `a` into `b`.
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut diagonal = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let above = row[j];
            row[j] = if a[i - 1] == b[j - 1] { diagonal } else { 1 + diagonal.min(above).min(row[j - 1]) };
            diagonal = above;
        }
    }
    row[b.len()]
}

/// Where this program keeps what should outlast it.
fn data_folder() -> Option<std::path::PathBuf> {
    let home = |name: &str| std::env::var_os(name).map(std::path::PathBuf::from);
    if cfg!(target_os = "macos") {
        Some(home("HOME")?.join("Library/Application Support/MalCom Scope"))
    } else if cfg!(target_os = "windows") {
        Some(home("APPDATA")?.join("MalCom Scope"))
    } else {
        Some(home("XDG_DATA_HOME").or_else(|| home("HOME").map(|h| h.join(".local/share")))?.join("malcom-scope"))
    }
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    let after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    if args.iter().any(|a| a == "--microphone-status") {
        // No window: say where this program stands with the microphone and stop.
        println!("microphone: {:?}", microphone::access());
        return Ok(());
    }
    if args.iter().any(|a| a == "--mcp") {
        let mcp_port = after("--mcp-port").and_then(|p| p.parse().ok()).unwrap_or(mcp::DEFAULT_PORT);
        // No window: speak MCP on standard input and output for an agent, and
        // pass its tool calls to the scope running on this machine.
        mcp::run_stdio(mcp_port);
        return Ok(());
    }
    if let Some(path) = after("--replay") {
        replay(&path);
        return Ok(());
    }
    if let Some(path) = after("--record") {
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path).expect("cannot open the record file");
        let _ = RECORD.set(Mutex::new(file));
    }
    keep_dongles_talking();
    mcp::set_writer(write_to_dongles);
    // The mailbox, this machine's name and the MCP port are kept between runs;
    // a simulation keeps nothing.
    if !args.iter().any(|a| a == "--sim") {
        if let Some(folder) = data_folder() {
            mcp::open_store(folder);
        }
    }
    let mcp_port = after("--mcp-port").and_then(|p| p.parse().ok()).or_else(mcp::remembered_port).unwrap_or(mcp::DEFAULT_PORT);
    mcp::set_port(mcp_port);
    if args.iter().any(|a| a == "--no-mcp") {
        mcp::set_enabled(false); // it can be switched on in the Agents tab
    } else {
        match mcp::start() {
            Ok(port) => println!("MCP listening on http://127.0.0.1:{port}/mcp"),
            Err(why) => println!("MCP not started ({why}); another MalCom Scope may be running"),
        }
    }
    if let Some(path) = after("--commands") {
        follow_commands(path);
    }
    let simulate = std::env::args().any(|a| a == "--sim");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1560.0, 900.0]),
        ..Default::default()
    };
    eframe::run_native(
        "MalCom Scope",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.enable_accesskit();
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(App::new(simulate, &cc.egui_ctx)))
        }),
    )
}

#[cfg(test)]
mod encrypted_input_tests {
    use super::*;

    #[test]
    fn stream_receipts_ignore_dongle_text_and_sender_echoes() {
        let (tx, rx) = channel();
        let mut core = Core::new(rx);
        core.stream = Some(stream::Receiver::default());
        core.set_encrypted(None);
        let trial = stream::Transfer::new(stream::Position::first().unwrap(), "Hello World", None).unwrap();
        for part in trial.parts {
            tx.send(parse(&format!("M,{part}")).unwrap()).unwrap();
            tx.send(parse("I,morse complete").unwrap()).unwrap();
        }
        core.drain();
        let stream = core.stream.as_ref().unwrap();
        assert!(stream.receipts.is_empty());
    }

    #[test]
    fn simulated_serial_echoes_cannot_produce_a_verified_receipt() {
        let (tx, rx) = channel();
        let mut core = Core::new(rx);
        let mut key = encrypted::Key::default();
        getrandom::fill(&mut key[..]).unwrap();
        let wire = encrypted::seal(&key, "Hello World").unwrap();
        core.set_encrypted(Some(encrypted::Session::new(Some(key))));
        for line in [format!("M,{wire}"), format!("I,{wire} - frame 1 sent"), "T,1,sine,20".into()] {
            tx.send(parse(&line).unwrap()).unwrap();
        }
        core.drain();
        assert!(core.encrypted.as_ref().unwrap().verified.is_empty());
        assert!(core.dongle_morse.is_none());
        assert_eq!(core.log.back().map(String::as_str), Some("Morse frame sent"));
    }
}
