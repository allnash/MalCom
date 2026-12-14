//! MCP server: lets an AI agent send and receive text over the MalCom radio
//! link, so that two agents on two machines, each with a dongle, can talk.
//!
//! The running scope owns the dongle, so the scope is the server. It listens
//! on this machine only (127.0.0.1) and answers MCP requests sent as HTTP
//! POSTs to `/mcp`. An agent that can only start a program and talk to it over
//! standard input and output runs `malcom-ui --mcp` instead: that answers the
//! protocol's own questions itself and passes tool calls on to the scope.
//!
//! A message goes out as Morse in the transmit power of the dongle's packets
//! and is read at the other end from signal strength alone, by the scope and,
//! independently, by the receiving dongle. It is slow (about 2.3 s a
//! character), carries only A to Z, 0 to 9 and spaces, and one dongle cannot
//! send and receive at once.

use crate::morse;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

pub const DEFAULT_PORT: u16 = 47800;
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// Longest a tool call keeps its caller waiting, in seconds.
const MAX_WAIT: f64 = 60.0;
/// Two readings of the same message arrive within this long of each other.
const SAME_MESSAGE: Duration = Duration::from_secs(12);

/// A connected dongle: its port, and the role it last reported ("tx", "rx",
/// "idle", or "" until it says).
#[derive(Clone)]
struct Dongle {
    port: String,
    role: Arc<Mutex<String>>,
    morse_done: Arc<AtomicU64>,
}

/// One entry of the mailbox: a message sent from here or read off the air.
/// The mailbox is one list for both directions. An entry is added when the
/// message has finished arriving or has been handed to the dongle, and gets
/// the next number, so the numbers are the order things happened in on this
/// machine, whatever the two machines' clocks say.
struct Received {
    index: u64,
    at: SystemTime,
    text: String,
    /// Sent from here, rather than read off the air.
    outgoing: bool,
    /// Incoming: the sending dongle's address, when the receiver reports it.
    from: Option<String>,
    /// Read by the scope from signal strength, and by the dongle itself.
    scope: bool,
    dongle: bool,
    /// Incoming: arrived on the lossless stream, so checked, complete and in
    /// order. Outgoing on the lossless stream: confirmed by the other side.
    verified: bool,
    /// Outgoing on the lossless stream: its place in our stream, from 1.
    place: Option<u64>,
    /// A dongle saying who it is (`ID <name>`), not a message to answer.
    announcement: bool,
    /// Outgoing: sent by an agent through the MCP tools, not typed in the window.
    agent: bool,
    /// Carried by the sound link (speaker to microphone), not by the dongles.
    sound: bool,
    /// The sender repeated it: how many times it has arrived, when last, and
    /// whether the scope and the dongle have read that last time.
    again: Option<(u32, SystemTime, bool, bool)>,
    /// Outgoing by radio, from the window's box: where it stands until it has
    /// gone out ("waiting to be sent", "on the air now"), or why it did not.
    status: Option<String>,
}

/// A mailbox entry as the window shows it.
#[derive(Clone)]
pub struct Mail {
    /// One of ours that has not gone out yet, or did not.
    pub pending: bool,
    pub number: u64,
    /// How many times it arrived running, and when last, if more than once.
    pub again: Option<(u32, SystemTime)>,
    pub at: SystemTime,
    pub outgoing: bool,
    pub who: String,
    pub text: String,
    /// How it travelled and how sure it is, in a few words.
    pub how: String,
}

/// A dongle heard on the air.
struct Station {
    address: Option<String>,
    /// The name it announced with `ID <name>`.
    name: Option<String>,
    /// A different name heard once; taken up when heard again.
    candidate: Option<String>,
    heard: SystemTime,
    signal: Option<f64>,
    announced: Option<SystemTime>,
}

/// A heard dongle as the window shows it.
#[derive(Clone)]
pub struct Heard {
    pub who: String,
    pub signal: Option<f64>,
    pub heard_seconds_ago: u64,
    pub announced_seconds_ago: Option<u64>,
}

/// A dongle named by the last four characters of its address.
pub fn dongle_name(address: Option<&str>) -> String {
    match address {
        Some(a) if a.len() >= 4 => format!("dongle {}", a[a.len() - 4..].to_uppercase()),
        _ => "the other dongle".to_string(),
    }
}

/// The name a dongle announced if it has, with its address; else its address.
fn who(shared: &Shared, address: Option<&str>) -> String {
    let named = shared.stations.iter().find(|s| s.address.as_deref() == address).and_then(|s| s.name.as_deref());
    match (named, address) {
        (Some(name), Some(_)) => format!("{name} ({})", dongle_name(address)),
        (Some(name), None) => name.to_string(),
        (None, _) => dongle_name(address),
    }
}

/// The name in an announcement, `ID <name>`.
fn announced_name(text: &str) -> Option<&str> {
    let name = text.strip_prefix("ID ")?.trim();
    (!name.is_empty() && name.len() <= MAX_NAME && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())).then_some(name)
}

/// Beep when a message arrives. Switched in the window.
static BEEP: AtomicBool = AtomicBool::new(true);

pub fn set_beep(on: bool) {
    BEEP.store(on, Ordering::SeqCst);
}

pub fn beeps() -> bool {
    BEEP.load(Ordering::SeqCst)
}

/// A short sound from the system, without waiting for it.
fn beep() {
    if !beeps() || cfg!(test) {
        return;
    }
    let mut command = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("afplay");
        c.arg("/System/Library/Sounds/Glass.aiff");
        c
    } else if cfg!(target_os = "windows") {
        let mut c = std::process::Command::new("powershell");
        c.args(["-NoProfile", "-Command", "[console]::beep(880,180)"]);
        c
    } else {
        let mut c = std::process::Command::new("paplay");
        c.arg("/usr/share/sounds/freedesktop/stereo/message.oga");
        c
    };
    let _ = command.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
}

fn sound_who(m: &Received) -> String {
    match m.from.as_deref() {
        Some(OWN_SOUND) => "this machine's own speaker".to_string(),
        Some(tag) => format!("{} (by sound)", tag.split('#').next().unwrap_or(tag)),
        None => "the sound link".to_string(),
    }
}

fn how(m: &Received) -> String {
    if let Some(status) = &m.status {
        return format!("plain · {status}");
    }
    match (m.outgoing, m.place, m.verified, m.scope, m.dongle) {
        _ if m.sound && m.outgoing => {
            let agent = if m.agent { "sent by an agent · " } else { "" };
            match (m.from.as_deref(), m.verified, m.place) {
                (Some(tag), true, _) => format!("{agent}by sound as {tag} · confirmed by the other side"),
                (Some(tag), false, Some(tries)) => format!("{agent}by sound as {tag} · waiting for confirmation, try {tries} of 3"),
                (Some(tag), false, None) => format!("{agent}by sound as {tag} · not confirmed"),
                (None, ..) => format!("{agent}by sound, from this machine's speaker"),
            }
        }
        _ if m.sound && m.from.as_deref() == Some(OWN_SOUND) => "by sound: our own message, heard back by this microphone".to_string(),
        _ if m.sound => match m.from.as_deref() {
            Some(tag) => format!("by sound: verified · {tag}"),
            None => "by sound: verified".to_string(),
        },
        _ if m.announcement && m.outgoing => "our announcement".to_string(),
        _ if m.announcement => "announced itself".to_string(),
        (true, Some(place), true, ..) if m.agent => format!("sent by an agent · lossless, message {place} of our stream, confirmed by the other side"),
        (true, Some(place), false, ..) if m.agent => format!("sent by an agent · lossless, message {place} of our stream, not confirmed yet"),
        (true, None, ..) if m.agent => "sent by an agent · plain, nothing confirms it arrived".to_string(),
        (true, Some(place), true, ..) => format!("lossless, message {place} of our stream, confirmed by the other side"),
        (true, Some(place), false, ..) => format!("lossless, message {place} of our stream, not confirmed yet"),
        (true, None, ..) => "plain, nothing confirms it arrived".to_string(),
        (false, _, true, ..) => "lossless: exact".to_string(),
        (false, _, false, true, true) => "plain, read the same by the scope and the dongle".to_string(),
        (false, _, false, true, false) => "plain, read by the scope".to_string(),
        (false, ..) => "plain, read by the dongle".to_string(),
    }
}

/// Everything sent and received, oldest first.
pub fn mailbox() -> Vec<Mail> {
    let shared = SHARED.lock().unwrap();
    shared
        .inbox
        .iter()
        .map(|m| Mail {
            pending: m.status.is_some(),
            number: m.index,
            again: m.again.map(|(times, last, ..)| (times, last)),
            at: m.at,
            outgoing: m.outgoing,
            who: if m.outgoing { "me".to_string() } else if m.sound { sound_who(m) } else { who(&shared, m.from.as_deref()) },
            text: m.text.clone(),
            how: how(m),
        })
        .collect()
}

/// The dongles heard, the most recently heard first.
pub fn stations() -> Vec<Heard> {
    let shared = SHARED.lock().unwrap();
    let now = SystemTime::now();
    let ago = |t: SystemTime| now.duration_since(t).unwrap_or_default().as_secs();
    let mut all: Vec<Heard> = shared
        .stations
        .iter()
        .map(|s| Heard { who: who(&shared, s.address.as_deref()), signal: s.signal, heard_seconds_ago: ago(s.heard), announced_seconds_ago: s.announced.map(ago) })
        .collect();
    all.sort_by_key(|s| s.heard_seconds_ago);
    all
}

fn station<'a>(shared: &'a mut Shared, address: Option<&str>) -> &'a mut Station {
    let at = match shared.stations.iter().position(|s| s.address.as_deref() == address) {
        Some(at) => at,
        None => {
            if shared.stations.len() >= 16 {
                // Forget the one heard longest ago.
                let oldest = (0..shared.stations.len()).min_by_key(|&i| shared.stations[i].heard).unwrap();
                shared.stations.remove(oldest);
            }
            shared.stations.push(Station { address: address.map(str::to_string), name: None, candidate: None, heard: SystemTime::now(), signal: None, announced: None });
            shared.stations.len() - 1
        }
    };
    &mut shared.stations[at]
}

/// A packet was heard from the dongle with this address.
pub fn heard(address: Option<&str>, signal: Option<f64>) {
    let mut shared = SHARED.lock().unwrap();
    let station = station(&mut shared, address);
    station.heard = SystemTime::now();
    station.signal = signal;
}

// ---- the mailbox on disk, so that it is still there after a restart

/// Where the mailbox and this machine's name are kept; nowhere until
/// `open_store`, so tests and the tools that do not show a window write nothing.
static STORE: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

fn escaped(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
}

fn unescaped(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn line_of(m: &Received) -> String {
    let secs = m.at.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
    let flag = |on: bool| if on { '1' } else { '0' };
    format!(
        "{}\t{}\t{}\t{}\t{}{}{}{}{}{}\t{}\t{}\n",
        m.index,
        secs,
        if m.outgoing { "out" } else { "in" },
        m.from.as_deref().unwrap_or("-"),
        flag(m.scope),
        flag(m.dongle),
        flag(m.verified),
        flag(m.announcement),
        flag(m.agent),
        flag(m.sound),
        m.place.map_or("-".to_string(), |p| p.to_string()),
        escaped(&m.text),
    )
}

fn entry_of(line: &str) -> Option<Received> {
    let p: Vec<&str> = line.splitn(7, '\t').collect();
    if p.len() != 7 || p[4].len() < 4 {
        return None;
    }
    // Lines written before a flag existed are shorter: the flag is off.
    let flag = |i: usize| p[4].as_bytes().get(i) == Some(&b'1');
    Some(Received {
        index: p[0].parse().ok()?,
        at: SystemTime::UNIX_EPOCH + Duration::from_secs(p[1].parse().ok()?),
        outgoing: p[2] == "out",
        from: (p[3] != "-").then(|| p[3].to_string()),
        scope: flag(0),
        dongle: flag(1),
        verified: flag(2),
        announcement: flag(3),
        agent: flag(4),
        sound: flag(5),
        again: None,
        status: None,
        // What a stream had not delivered when the program stopped never will be.
        place: p[5].parse().ok().filter(|_| flag(2)),
        text: unescaped(p[6]),
    })
}

/// Keep the mailbox and this machine's name in `folder`, and read back what
/// is there: the last 300 entries, numbered on from the last.
pub fn open_store(folder: std::path::PathBuf) {
    let _ = std::fs::create_dir_all(&folder);
    if let Ok(name) = std::fs::read_to_string(folder.join("name.txt")) {
        if let Ok(name) = station_name(&name) {
            *NAME.lock().unwrap() = name;
        }
    }
    if let Some(n) = std::fs::read_to_string(folder.join("sound-number.txt")).ok().and_then(|n| n.trim().parse().ok()) {
        SOUND_SEQ.store(n, Ordering::SeqCst);
    }
    if let Ok(text) = std::fs::read_to_string(folder.join("mailbox.tsv")) {
        let mut entries: Vec<Received> = text.lines().filter_map(entry_of).collect();
        let keep = entries.len().saturating_sub(300);
        entries.drain(..keep);
        let mut shared = SHARED.lock().unwrap();
        // The names dongles announced are in the mailbox: take them up again,
        // so that their messages still carry them after a restart.
        for entry in entries.iter().filter(|m| !m.outgoing && !m.sound && m.announcement) {
            if let (Some(address), Some(name)) = (entry.from.clone(), announced_name(&entry.text).map(str::to_string)) {
                let at = entry.at;
                let station = station(&mut shared, Some(&address));
                station.name = Some(name);
                station.heard = at;
                station.announced = Some(at);
            }
        }
        shared.inbox = entries;
    }
    *STORE.lock().unwrap() = Some(folder);
}

fn add(shared: &mut Shared, entry: Received) {
    if let Some(folder) = STORE.lock().unwrap().as_ref() {
        use std::io::Write as _;
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(folder.join("mailbox.tsv")) {
            let _ = file.write_all(line_of(&entry).as_bytes());
        }
    }
    shared.inbox.push(entry);
    if shared.inbox.len() > 500 {
        shared.inbox.remove(0);
    }
}

fn outgoing(text: &str, place: Option<u64>, announcement: bool, agent: bool) {
    let mut shared = SHARED.lock().unwrap();
    let index = shared.inbox.last().map_or(1, |m| m.index + 1);
    add(&mut shared, Received { index, at: SystemTime::now(), text: text.to_string(), outgoing: true, from: None, scope: false, dongle: false, verified: false, place, announcement, agent, sound: false, again: None, status: None });
}

/// A plain message was handed to the dongle from the window.
pub fn sent(text: &str) {
    outgoing(text, None, announced_name(text).is_some(), false);
}

/// A message joined our lossless stream at `place` (from 1), from the window.
pub fn sent_lossless(text: &str, place: u64) {
    outgoing(text, Some(place), false, false);
}

// ---- messages by sound carry an ID: who sent it, and which of their messages
//
// `NASH#12 Hi` on the air. The ID tells two messages with the same words
// apart, names the sender, lets the receiver answer `ACK NASH#12`, and lets a
// resend be recognised as the same message. `NASH#12- Hi` says that no backup
// copy follows. A machine without a name uses four characters made up once.

/// This machine's made-up ID, for when it has no name.
static TAG: Mutex<String> = Mutex::new(String::new());
/// The number of the last message sent by sound.
static SOUND_SEQ: AtomicU64 = AtomicU64::new(0);

/// What this machine's messages go out under: its name, or a made-up ID.
pub fn sender_id() -> String {
    let name = name();
    if !name.is_empty() {
        return name;
    }
    let mut tag = TAG.lock().unwrap();
    if tag.is_empty() {
        let folder = STORE.lock().unwrap().clone();
        let kept = folder.as_ref().and_then(|f| std::fs::read_to_string(f.join("id.txt")).ok()).map(|t| t.trim().to_string()).filter(|t| is_id(t));
        *tag = kept.unwrap_or_else(|| {
            use std::hash::{BuildHasher, RandomState};
            let random = RandomState::new().hash_one(SystemTime::now());
            let made: String = (0..4).map(|i| b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789"[((random >> (5 * i)) & 31) as usize] as char).collect();
            if let Some(folder) = &folder {
                let _ = std::fs::write(folder.join("id.txt"), &made);
            }
            made
        });
    }
    tag.clone()
}

fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_NAME && id.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

fn is_tag(tag: &str) -> bool {
    tag.split_once('#').is_some_and(|(id, n)| is_id(id) && !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The ID for the next message by sound and what goes on the air for `text`.
pub fn sound_wire(text: &str, backup: bool) -> (String, String) {
    let n = SOUND_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    if let Some(folder) = STORE.lock().unwrap().as_ref() {
        let _ = std::fs::write(folder.join("sound-number.txt"), n.to_string());
    }
    let tag = format!("{}#{n}", sender_id());
    let wire = format!("{tag}{} {text}", if backup { "" } else { "-" });
    (tag, wire)
}

/// A message heard by sound, taken apart: its ID if it has one, whether it
/// came as a single copy, and its text.
pub fn sound_parts(wire: &str) -> (Option<&str>, bool, &str) {
    if let Some((head, text)) = wire.split_once(' ') {
        let (tag, single) = match head.strip_suffix('-') {
            Some(tag) => (tag, true),
            None => (head, false),
        };
        if is_tag(tag) && !text.trim().is_empty() {
            return (Some(tag), single, text);
        }
    }
    (None, false, wire)
}

/// The ID an acknowledgement confirms, if `wire` is one.
pub fn sound_ack(wire: &str) -> Option<&str> {
    wire.strip_prefix("ACK ").map(str::trim).filter(|tag| is_tag(tag))
}

/// `tag` is on a message this machine sent.
pub fn sound_is_ours(tag: &str) -> bool {
    let shared = SHARED.lock().unwrap();
    shared.inbox.iter().rev().take(80).any(|m| m.sound && m.outgoing && m.from.as_deref() == Some(tag))
}

/// A message was played through this machine's speaker on the sound link
/// under `tag`. `awaiting`: this machine is listening, so a confirmation can
/// arrive.
pub fn sent_sound(text: &str, agent: bool, tag: &str, awaiting: bool) {
    let mut shared = SHARED.lock().unwrap();
    let index = shared.inbox.last().map_or(1, |m| m.index + 1);
    add(&mut shared, Received { index, at: SystemTime::now(), text: text.to_string(), outgoing: true, from: Some(tag.to_string()), scope: false, dongle: false, verified: false, place: awaiting.then_some(1), announcement: false, agent, sound: true, again: None, status: None });
}

fn sound_sent<'a>(shared: &'a mut Shared, tag: &str) -> Option<&'a mut Received> {
    shared.inbox.iter_mut().rev().take(80).find(|m| m.sound && m.outgoing && m.from.as_deref() == Some(tag))
}

/// The other side confirmed our message `tag`. True if it was ours.
pub fn sound_confirmed(tag: &str) -> bool {
    let mut shared = SHARED.lock().unwrap();
    match sound_sent(&mut shared, tag) {
        Some(m) => {
            m.verified = true;
            m.place = None;
            true
        }
        None => false,
    }
}

/// Our message `tag` is being sent for the `tries`th time.
pub fn sound_try(tag: &str, tries: u64) {
    let mut shared = SHARED.lock().unwrap();
    if let Some(m) = sound_sent(&mut shared, tag) {
        m.place = Some(tries);
    }
}

/// No confirmation came for our message `tag`, and no more tries follow.
pub fn sound_gave_up(tag: &str) {
    let mut shared = SHARED.lock().unwrap();
    if let Some(m) = sound_sent(&mut shared, tag) {
        m.place = None;
    }
}

/// Marks a message heard by sound as this machine's own, heard back.
const OWN_SOUND: &str = "self";
/// How long after sending by sound the same text heard is taken for our own,
/// when the message carries no ID to tell by.
const OWN_SOUND_WITHIN: Duration = Duration::from_secs(180);

/// A message was heard and verified on the sound link. A microphone that
/// listens while this machine's speaker sends hears that too: a message with
/// one of our IDs, or without an ID the same text as one just sent from here,
/// is listed as our own and does not beep.
pub fn received_sound(wire: &str) {
    let (tag, _, text) = sound_parts(wire);
    let own = {
        let mut shared = SHARED.lock().unwrap();
        let now = SystemTime::now();
        let own = match tag {
            Some(tag) => shared.inbox.iter().rev().take(80).any(|m| m.sound && m.outgoing && m.from.as_deref() == Some(tag)),
            None => {
                shared.inbox.iter().rev().take(12).any(|m| m.sound && m.outgoing && m.text == text && now.duration_since(m.at).unwrap_or_default() < OWN_SOUND_WITHIN)
                    && !shared.inbox.iter().rev().take(12).any(|m| m.sound && !m.outgoing && m.text == text && m.from.as_deref() == Some(OWN_SOUND) && now.duration_since(m.at).unwrap_or_default() < OWN_SOUND_WITHIN)
            }
        };
        let from = if own { Some(OWN_SOUND.to_string()) } else { tag.map(str::to_string) };
        let index = shared.inbox.last().map_or(1, |m| m.index + 1);
        add(&mut shared, Received { index, at: now, text: text.to_string(), outgoing: false, from, scope: false, dongle: false, verified: true, place: None, announcement: false, agent: false, sound: true, again: None, status: None });
        own
    };
    if !own {
        beep();
    }
}

// ---- the sound link, which lives in the window: agents ask through here

/// Something an agent wants of the sound link.
pub enum SoundAsk {
    Send(String),
    /// "send", "receive", "both" or "stop".
    Role(String),
}

struct SoundDesk {
    next: u64,
    asked: Vec<(u64, SoundAsk)>,
    answered: Vec<(u64, Result<String, String>)>,
    /// The role and whether the speaker is playing, as the window last said.
    state: Option<(&'static str, bool)>,
}

static SOUND: Mutex<SoundDesk> = Mutex::new(SoundDesk { next: 0, asked: Vec::new(), answered: Vec::new(), state: None });

/// For the window, every frame: what agents have asked of the sound link.
pub fn take_sound_asks() -> Vec<(u64, SoundAsk)> {
    std::mem::take(&mut SOUND.lock().unwrap().asked)
}

pub fn answer_sound(id: u64, result: Result<String, String>) {
    SOUND.lock().unwrap().answered.push((id, result));
}

/// For the window, every frame: what the sound link is doing.
pub fn sound_state(role: &'static str, playing: bool) {
    SOUND.lock().unwrap().state = Some((role, playing));
}

/// Hand a request to the window and wait for its answer.
fn ask_sound(ask: SoundAsk) -> Result<String, String> {
    let id = {
        let mut desk = SOUND.lock().unwrap();
        desk.next += 1;
        let id = desk.next;
        desk.asked.push((id, ask));
        id
    };
    let until = Instant::now() + Duration::from_secs(6);
    loop {
        {
            let mut desk = SOUND.lock().unwrap();
            if let Some(at) = desk.answered.iter().position(|(i, _)| *i == id) {
                return desk.answered.remove(at).1;
            }
            if Instant::now() > until {
                desk.asked.retain(|(i, _)| *i != id);
                return Err("MalCom Scope's window did not take the request. It handles sound while its window is open; bring it to the front and try again.".into());
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The other side has confirmed the first `count` messages of our stream.
pub fn confirmed(count: u64) {
    let mut shared = SHARED.lock().unwrap();
    for m in shared.inbox.iter_mut().filter(|m| m.outgoing && !m.sound && m.place.is_some_and(|p| p <= count)) {
        m.verified = true;
    }
}

/// Our lossless stream was stopped: what it had not delivered never will be.
pub fn stream_ended() {
    let mut shared = SHARED.lock().unwrap();
    for m in shared.inbox.iter_mut().filter(|m| m.outgoing && !m.sound) {
        m.place = m.place.filter(|_| m.verified);
    }
}

// ---- this machine's name, and announcing it

/// The longest name: it is spelled out in Morse every time.
pub const MAX_NAME: usize = 8;

static NAME: Mutex<String> = Mutex::new(String::new());
/// The dongle is repeating `ID <name>`.
static ANNOUNCING: AtomicBool = AtomicBool::new(false);

fn station_name(name: &str) -> Result<String, String> {
    let name = name.trim().to_uppercase();
    if name.is_empty() {
        return Err("Give this machine a name first: letters and digits, up to 8.".into());
    }
    if name.len() > MAX_NAME || !name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
        return Err(format!("A name is up to {MAX_NAME} letters and digits, with no spaces: it is spelled out in Morse every time."));
    }
    Ok(name)
}

/// This machine's name on the air; empty until one is given.
pub fn name() -> String {
    NAME.lock().unwrap().clone()
}

pub fn set_name(name: &str) -> Result<String, String> {
    let name = station_name(name)?;
    *NAME.lock().unwrap() = name.clone();
    if let Some(folder) = STORE.lock().unwrap().as_ref() {
        let _ = std::fs::write(folder.join("name.txt"), &name);
    }
    if announcing() && !SENDING.load(Ordering::SeqCst) {
        // The dongle takes up the new name at the end of the frame on the air.
        write_line(None, &format!("morse-loop ID {name}"));
    }
    Ok(name)
}

pub fn announcing() -> bool {
    ANNOUNCING.load(Ordering::SeqCst)
}

/// Start or stop repeating `ID <name>`. The dongle has to send for that; one
/// that only receives is put in the role that does both, so it still hears.
pub fn announce(on: bool) -> Result<String, String> {
    if !on {
        if ANNOUNCING.swap(false, Ordering::SeqCst) {
            write_line(None, "morse-stop");
        }
        return Ok("Not announcing.".into());
    }
    let name = station_name(&name())?;
    if matches!(crate::lossless_status(None), Ok(Some(_))) {
        return Err("The lossless stream is on, and it uses the same channel. Turn it off to announce.".into());
    }
    let Dongle { port, role, .. } = dongle(None)?;
    let now = role.lock().unwrap().clone();
    if now != "tx" && now != "duplex" {
        if write_line(Some(&port), "duplex") == 0 {
            return Err("The dongle is no longer connected.".into());
        }
        if !wait_for_role(&role, "duplex", 8.0) {
            return Err("The dongle did not switch to sending and receiving. It may be running firmware from before that role; reload it with tools/deploy.sh.".into());
        }
    }
    // A message on its way out is not cut off; its end starts the repeating.
    ANNOUNCING.store(true, Ordering::SeqCst);
    if !SENDING.load(Ordering::SeqCst) {
        write_line(Some(&port), &format!("morse-loop ID {name}"));
    }
    Ok(format!("Repeating ID {name}, every {:.0} seconds.", morse::airtime_seconds(&format!("ID {name}"))))
}

/// What the scope last knew about the link.
#[derive(Clone, Default)]
pub struct LinkStatus {
    pub live: bool,
    pub receiving: bool,
    pub packets: u64,
    pub lost_percent: f64,
    pub signal_dbm: Option<f64>,
    /// The message being read right now, if one is arriving.
    pub reading: Option<String>,
}

#[derive(Default)]
struct Shared {
    dongles: Vec<Dongle>,
    inbox: Vec<Received>,
    stations: Vec<Station>,
    link: LinkStatus,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { dongles: Vec::new(), inbox: Vec::new(), stations: Vec::new(), link: LinkStatus { live: false, receiving: false, packets: 0, lost_percent: 0.0, signal_dbm: None, reading: None } });
/// A message is on its way out.
static SENDING: AtomicBool = AtomicBool::new(false);
/// Agents may use the tools. Switched in the window's Agents tab; while off
/// the server still answers, and every tool says it is switched off.
static ENABLED: AtomicBool = AtomicBool::new(true);
/// The port asked for, and the port being listened on once the server is up.
static PORTS: Mutex<(u16, Option<u16>)> = Mutex::new((DEFAULT_PORT, None));
/// What an agent asked and what it was told.
#[derive(Clone)]
pub struct Request {
    pub at: SystemTime,
    /// The tool, or the protocol's own question (`initialize`, `tools/list`).
    pub what: String,
    /// The tool's arguments, as the agent sent them.
    pub arguments: String,
    pub worked: bool,
    /// The start of the answer.
    pub answer: String,
}

/// The last requests, oldest first.
static ACTIVITY: Mutex<Vec<Request>> = Mutex::new(Vec::new());
/// The running server's stop switch and its thread.
static SERVER: Mutex<Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)>> = Mutex::new(None);

fn log(what: &str, arguments: &Value, worked: bool, answer: &str) {
    let short = |text: String, limit: usize| if text.chars().count() > limit { format!("{}…", text.chars().take(limit).collect::<String>()) } else { text };
    let mut activity = ACTIVITY.lock().unwrap();
    activity.push(Request {
        at: SystemTime::now(),
        what: what.to_string(),
        arguments: if arguments.is_null() || arguments.as_object().is_some_and(|o| o.is_empty()) { String::new() } else { short(arguments.to_string(), 160) },
        worked,
        answer: short(answer.split_whitespace().collect::<Vec<_>>().join(" "), 400),
    });
    if activity.len() > 200 {
        activity.remove(0);
    }
}

/// One line about each tool, for the window.
pub const TOOLS: [(&str, &str); 7] = [
    ("status", "the dongle's role, whether the other dongle is heard, the lossless stream's progress"),
    ("send_message", "a plain Morse message, or with lossless: true a message that is repeated until confirmed"),
    ("receive_messages", "what has arrived, with a wait for the next message"),
    ("set_role", "receive, send, both at once, or stop"),
    ("set_lossless", "the lossless stream on or off on this machine"),
    ("announce", "keep sending this machine's name, ID <name>, so the other side knows who is there"),
    ("set_speed", "how fast this machine sends Morse: normal, fast (2×) or fastest (3.3×)"),
];

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::SeqCst);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

/// The port to listen on, before `start`.
pub fn set_port(port: u16) {
    PORTS.lock().unwrap().0 = port;
}

/// (the port asked for, the port being listened on if the server is up)
pub fn ports() -> (u16, Option<u16>) {
    *PORTS.lock().unwrap()
}

/// Start listening, if not already. Returns the port.
pub fn start() -> Result<u16, String> {
    let (wanted, listening) = ports();
    if let Some(port) = listening {
        return Ok(port);
    }
    let port = serve_http(wanted)?;
    PORTS.lock().unwrap().1 = Some(port);
    Ok(port)
}

/// Stop listening: the port is closed, and agents can no longer connect.
/// Requests already being answered finish.
pub fn stop() {
    let server = SERVER.lock().unwrap().take();
    if let Some((stop, thread)) = server {
        stop.store(true, Ordering::SeqCst);
        let _ = thread.join();
    }
    PORTS.lock().unwrap().1 = None;
}

/// Listen on another port from now on, and remember it for the next start
/// of the program. A running server moves to it.
pub fn change_port(port: u16) -> Result<u16, String> {
    let was_listening = ports().1.is_some();
    stop();
    set_port(port);
    if let Some(folder) = STORE.lock().unwrap().as_ref() {
        let _ = std::fs::write(folder.join("mcp-port.txt"), port.to_string());
    }
    if was_listening { start() } else { Ok(port) }
}

/// Keep a small setting of the window's for the next start.
pub fn remember(what: &str, value: &str) {
    if let Some(folder) = STORE.lock().unwrap().as_ref() {
        let _ = std::fs::write(folder.join(format!("{what}.txt")), value);
    }
}

pub fn remembered(what: &str) -> Option<String> {
    let folder = STORE.lock().unwrap().clone()?;
    Some(std::fs::read_to_string(folder.join(format!("{what}.txt"))).ok()?.trim().to_string())
}

/// The port chosen in the window on an earlier run, if any.
pub fn remembered_port() -> Option<u16> {
    let folder = STORE.lock().unwrap().clone()?;
    std::fs::read_to_string(folder.join("mcp-port.txt")).ok()?.trim().parse().ok()
}

/// What agents asked and were told, newest first.
pub fn activity() -> Vec<Request> {
    ACTIVITY.lock().unwrap().iter().rev().cloned().collect()
}

// ------------------------------------------------- settings for an agent

fn port_arguments(port: u16) -> Vec<String> {
    let mut arguments = vec!["--mcp".to_string()];
    if port != DEFAULT_PORT {
        arguments.extend(["--mcp-port".to_string(), port.to_string()]);
    }
    arguments
}

/// Claude Code, connecting to the running scope directly.
pub fn claude_command(port: u16) -> String {
    format!("claude mcp add --transport http malcom http://127.0.0.1:{port}/mcp")
}

/// Claude Desktop, or a `.mcp.json` file: the server as a program to start.
pub fn claude_json(program: &str, port: u16) -> String {
    serde_json::to_string_pretty(&json!({ "mcpServers": { "malcom": { "command": program, "args": port_arguments(port) } } })).unwrap_or_default()
}

/// Codex, in `~/.codex/config.toml`.
pub fn codex_toml(program: &str, port: u16) -> String {
    // A literal string keeps a Windows path's backslashes as they are.
    let command = if program.contains('\'') {
        format!("\"{}\"", program.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        format!("'{program}'")
    };
    let arguments: Vec<String> = port_arguments(port).iter().map(|a| format!("\"{a}\"")).collect();
    format!("[mcp_servers.malcom]\ncommand = {command}\nargs = [{}]\n", arguments.join(", "))
}

/// How the server writes a line to a dongle: (port or None for all, line) -> dongles reached.
static WRITE: Mutex<Option<fn(Option<&str>, &str) -> usize>> = Mutex::new(None);

// ------------------------------------------------------------- scope's side

/// The scope tells the server how to reach the dongles.
pub fn set_writer(write: fn(Option<&str>, &str) -> usize) {
    *WRITE.lock().unwrap() = Some(write);
}

pub fn dongle_connected(port: &str, role: Arc<Mutex<String>>) -> Arc<AtomicU64> {
    let mut shared = SHARED.lock().unwrap();
    let morse_done = Arc::new(AtomicU64::new(0));
    shared.dongles.retain(|d| d.port != port);
    shared.dongles.push(Dongle { port: port.to_string(), role, morse_done: morse_done.clone() });
    morse_done
}

pub fn dongle_gone(port: &str) {
    SHARED.lock().unwrap().dongles.retain(|d| d.port != port);
}

/// Every line a dongle prints passes through here.
/// "I,morse busy" lines: a dongle refused a message because one was on the air.
static MORSE_BUSY: AtomicU64 = AtomicU64::new(0);

pub fn dongle_line(line: &str, morse_done: &AtomicU64) {
    let line = line.trim();
    if line == "I,morse complete" {
        morse_done.fetch_add(1, Ordering::SeqCst);
    }
    if line == "I,morse busy" {
        MORSE_BUSY.fetch_add(1, Ordering::SeqCst);
    }
    // A dongle that changes role forgets what it was repeating: one that still
    // sends is told again, and one that only receives is no longer announcing.
    if line.starts_with("I,malcom role=") {
        // A dongle just connected or restarted is at the ordinary speed, or
        // at whatever it was last told: tell it what the window shows.
        write_line(None, &format!("speed {}", morse::speed()));
    }
    if let Some(role) = line.strip_prefix("I,malcom role=") {
        if announcing() && !SENDING.load(Ordering::SeqCst) {
            if role == "tx" || role == "duplex" {
                write_line(None, &format!("morse-loop ID {}", name()));
            } else {
                ANNOUNCING.store(false, Ordering::SeqCst);
            }
        }
    }
}

pub fn link_status(status: LinkStatus) {
    SHARED.lock().unwrap().link = status;
}

/// A message was read off the air, by the scope (`by_dongle` false) or by the
/// receiving dongle itself. The two read the same signal independently, so
/// the same text from both within a few seconds is one message, confirmed.
/// `from` is the sending dongle's address, when the receiver reports it.
///
/// `ID <name>` is a dongle saying who it is. The first time, and when the
/// name changes, it goes in the mailbox; repeats only refresh the list of
/// dongles heard. A changed name has to be heard twice, since a wrong letter
/// on a weak link would otherwise rename the dongle.
pub fn received(text: &str, by_dongle: bool, from: Option<&str>) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    {
        let mut shared = SHARED.lock().unwrap();
        let now = SystemTime::now();
        let mut announcement = false;
        if let Some(name) = announced_name(text) {
            let station = station(&mut shared, from);
            station.announced = Some(now);
            if station.name.as_deref() == Some(name) {
                station.candidate = None;
                return;
            }
            if station.name.is_some() && station.candidate.as_deref() != Some(name) {
                station.candidate = Some(name.to_string());
                return;
            }
            station.name = Some(name.to_string());
            station.candidate = None;
            announcement = true;
        } else if text.strip_prefix("ID ").is_some_and(|rest| !rest.trim().contains(' ')) && shared.stations.iter().any(|s| s.address.as_deref() == from && s.name.is_some()) {
            // A damaged announcement (one word after ID, not a readable name)
            // from a dongle that keeps announcing.
            return;
        }
        // The same text again from the same dongle with nothing in between: the
        // sender is repeating it. One entry, counted, and no beep after the first.
        // Each time may be read twice, by the scope and by the dongle.
        if let Some(last) = shared.inbox.last_mut().filter(|m| !m.outgoing && !m.sound && !m.verified && !announcement && m.text == text && m.from.as_deref() == from) {
            let (times, latest, scope, dongle) = last.again.unwrap_or((1, last.at, last.scope, last.dongle));
            let read_already = if by_dongle { dongle } else { scope };
            last.again = if !read_already && now.duration_since(latest).unwrap_or_default() < SAME_MESSAGE {
                // The other reader's reading of the same time.
                (times > 1).then_some((times, latest, scope || !by_dongle, dongle || by_dongle))
            } else {
                Some((times + 1, now, !by_dongle, by_dongle))
            };
            if by_dongle { last.dongle = true } else { last.scope = true }
            return;
        }
        if let Some(same) = shared.inbox.iter_mut().rev().take(4).find(|m| {
            !m.outgoing && !m.verified && m.text == text && now.duration_since(m.at).unwrap_or_default() < SAME_MESSAGE && if by_dongle { !m.dongle } else { !m.scope }
        }) {
            if by_dongle { same.dongle = true } else { same.scope = true }
            return;
        }
        let index = shared.inbox.last().map_or(1, |m| m.index + 1);
        add(&mut shared, Received { index, at: now, text: text.to_string(), outgoing: false, from: from.map(str::to_string), scope: !by_dongle, dongle: by_dongle, verified: false, place: None, announcement, agent: false, sound: false, again: None, status: None });
    }
    beep();
}

/// A message arrived on the lossless stream: every part checked, the whole
/// message matched against its fingerprint, and delivered in order.
pub fn received_verified(text: &str, from: Option<&str>) {
    {
        let mut shared = SHARED.lock().unwrap();
        let index = shared.inbox.last().map_or(1, |m| m.index + 1);
        add(&mut shared, Received { index, at: SystemTime::now(), text: text.to_string(), outgoing: false, from: from.map(str::to_string), scope: true, dongle: false, verified: true, place: None, announcement: false, agent: false, sound: false, again: None, status: None });
    }
    beep();
}

// ------------------------------------------------------------------- tools

fn tools() -> Value {
    let serial_port = json!({"type": "string", "description": "Exact connected serial port from status, for example COM3 or /dev/ttyACM0. Omit to use the default dongle."});
    json!([
        {
            "name": "status",
            "description": "The state of the MalCom radio link on this machine: the dongle and whether it is sending, receiving or stopped; whether packets from the other dongle are arriving, how strong and how many are lost; and any message arriving right now. Call this first.",
            "inputSchema": { "type": "object", "properties": { "port": { "type": "string", "description": "Show lossless sender progress for this connected serial port. The remaining link and inbox fields cover the scope." } }, "additionalProperties": false }
        },
        {
            "name": "send_message",
            "description": "Send a text to the other machine over the radio, as Morse in the dongle's transmit power. Two ways. Plain (the default): letters A to Z, digits and spaces only (lower case is sent as upper case), 80 characters at most, about 2.3 seconds a character, and nothing confirms delivery: the other side has to answer. Lossless (`lossless: true`): any text up to 80 UTF-8 bytes, exact or not at all, repeated until the other side confirms it; much slower, about two minutes for each 12 bytes and more on a poor link, so the call returns at once and `status` reports progress. Lossless needs `set_lossless` on at both ends. A dongle that only sends or only receives cannot hear while it sends, so take turns; a dongle in the 'both' role does not need to.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "What to send. Plain: A to Z, 0 to 9 and spaces, up to 80 characters. Lossless: any text, up to 80 UTF-8 bytes." },
                    "port": serial_port,
                    "lossless": { "type": "boolean", "description": "Send on the lossless stream instead of as a plain message. Default false." },
                    "by_sound": { "type": "boolean", "description": "Play the text through this machine's speaker on the sound link instead of sending it by radio: any text, up to 120 UTF-8 bytes, a few seconds. The other machine's sound link must be listening. Default false." },
                    "wait": { "type": "boolean", "description": "Plain messages only: wait until it has been sent (the default). A message that takes longer than a minute is sent in the background either way." }
                },
                "required": ["text"],
                "additionalProperties": false
            }
        },
        {
            "name": "receive_messages",
            "description": "Messages read off the air on this machine, oldest first. Each has an index, its number in this machine's mailbox of everything sent and received, so indices only ever go up and tell the order; `from` names the sending dongle. A message the sender keeps repeating is one entry with `times` counting up, not a new index each time. Pass the last index you have seen as `after` to get only newer ones, and `wait_seconds` to wait for one to arrive (up to 60). A plain message can have a letter that could not be made out, shown as '?'; `read_by` says who read it: the scope, the receiving dongle, or both, and since the two read the same signal independently, both agreeing means the text is right. A message with `verified: true` came on the lossless stream and is exact. Messages only arrive while the dongle is receiving (role 'receive' or 'both').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "after": { "type": "integer", "description": "Return only messages with an index greater than this. Leave out for the ten most recent." },
                    "wait_seconds": { "type": "number", "description": "If there is nothing newer, wait this long for a message. 0 to 60; default 0." }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "set_role",
            "description": "Put the dongle on this machine into a role: 'receive' to listen for the other dongle, 'send' to transmit, 'both' to send and receive at the same time (full duplex: needed for the lossless stream to confirm delivery, and lets both sides talk without taking turns), 'stop' to turn its radio off. A plain send_message switches roles by itself.",
            "inputSchema": {
                "type": "object",
                "properties": { "role": { "type": "string", "enum": ["receive", "send", "both", "stop"] }, "port": serial_port, "link": { "type": "string", "enum": ["radio", "sound"], "description": "Which link: the dongle (the default) or the laptop's sound link, where receive and both switch the microphone on. The first time, a person has to allow the microphone in a macOS prompt." } },
                "required": ["role"],
                "additionalProperties": false
            }
        },
        {
            "name": "set_lossless",
            "description": "Turn the lossless stream on or off on this machine. On: the dongle is put in the 'both' role, messages sent with `lossless: true` are repeated until the other side confirms them, and lossless messages from the other side are received and confirmed back. While it is on, plain messages are not read on this machine. Both ends must turn it on.",
            "inputSchema": {
                "type": "object",
                "properties": { "on": { "type": "boolean" }, "port": { "type": "string", "description": "When enabling the stream, put this connected serial port in the both role. Disabling the stream applies to the whole scope." } },
                "required": ["on"],
                "additionalProperties": false
            }
        },
        {
            "name": "announce",
            "description": "Start or stop announcing who this machine is: the dongle keeps repeating `ID <name>` between messages, and a machine that hears it lists the name against the dongle's address and labels its messages with it. `name` (letters and digits, up to 8) sets this machine's name. A dongle that only receives is put in the 'both' role. `status` lists the dongles heard and the names they announced. Not available while the lossless stream is on.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "on": { "type": "boolean" },
                    "name": { "type": "string", "description": "This machine's name: letters and digits, up to 8." }
                },
                "required": ["on"],
                "additionalProperties": false
            }
        },
        {
            "name": "set_speed",
            "description": "Set how fast this machine's dongle sends Morse: `normal` (about 2.3 s a character, stands a weak link), `fast` (twice that speed, for a strong link) or `fastest` (3.3 times, only for a very strong link and still misread now and then). The receiving side follows the sender's speed by itself when its firmware and scope are up to date. Applies to plain messages, announcements and the lossless stream.",
            "inputSchema": {
                "type": "object",
                "properties": { "speed": { "type": "string", "enum": ["normal", "fast", "fastest"] } },
                "required": ["speed"],
                "additionalProperties": false
            }
        }
    ])
}

const INSTRUCTIONS: &str = "MalCom carries text between two machines over a radio link made of two USB dongles: the sender changes its transmit power in Morse and the receiver reads it from signal strength. Use `status` to see whether this machine's dongle is connected and hearing the other one, `send_message` to send, and `receive_messages` (with `after` and `wait_seconds`) to wait for a reply. Plain messages are quick to set up but slow (about 2.3 s per character), carry only A-Z, 0-9 and spaces, and are lost now and then with nothing to say so: keep them short and send again if no answer comes. For text that must arrive exactly, both ends call `set_lossless` on and send with `lossless: true`: any UTF-8 text, repeated until the other side confirms it, at minutes per message. `set_role both` lets a dongle send and receive at once, so the two sides need not take turns. Each received message says which dongle it came from; `announce` makes this machine keep saying its name (`ID <name>`), and `status` lists the dongles heard with the names they announced.";

fn write_line(port: Option<&str>, line: &str) -> usize {
    let write = *WRITE.lock().unwrap();
    write.map_or(0, |w| w(port, line))
}

/// An omitted port keeps the original default. Reject malformed explicit targets.
fn requested_port(args: &Value) -> Result<Option<&str>, String> {
    args.get("port").map(|value| {
        value.as_str().map(str::trim).filter(|port| !port.is_empty())
            .ok_or_else(|| "Give a serial port from status, such as COM3.".to_string())
    }).transpose()
}

fn dongle(port: Option<&str>) -> Result<Dongle, String> {
    let shared = SHARED.lock().unwrap();
    match port {
        Some(port) => shared.dongles.iter().find(|d| d.port == port).cloned()
            .ok_or_else(|| format!("Serial port {port} is not connected. Call status to see the connected ports.")),
        None => shared.dongles.first().cloned().ok_or_else(|| "No dongle is connected to MalCom Scope on this machine. Plug one in and connect it in the Radio scope tab.".to_string()),
    }
}

fn role_name(role: &str) -> &'static str {
    match role {
        "tx" => "sending",
        "duplex" => "sending and receiving",
        "rx" => "receiving",
        "idle" => "stopped",
        _ => "not yet known",
    }
}

fn wait_for_role(role: &Arc<Mutex<String>>, want: &str, seconds: f64) -> bool {
    let until = Instant::now() + Duration::from_secs_f64(seconds);
    while Instant::now() < until {
        if *role.lock().unwrap() == want {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    *role.lock().unwrap() == want
}

fn status(port: Option<&str>) -> Value {
    let stream = crate::lossless_status(port);
    let shared = SHARED.lock().unwrap();
    let dongles: Vec<Value> = shared
        .dongles
        .iter()
        .map(|d| json!({ "port": d.port, "role": role_name(&d.role.lock().unwrap()) }))
        .collect();
    let link = &shared.link;
    json!({
        "dongles": dongles,
        "sending_a_message_now": SENDING.load(Ordering::SeqCst),
        "hearing_the_other_dongle": link.live && link.receiving,
        "signal_dbm": link.signal_dbm,
        "packets_seen": link.packets,
        "packets_lost_percent": (link.lost_percent * 10.0).round() / 10.0,
        "message_arriving_now": link.reading,
        "sound_link": match SOUND.lock().unwrap().state {
            Some((role, playing)) => json!({ "role": role, "speaker_playing": playing }),
            None => json!({ "role": "sending", "speaker_playing": false }),
        },
        "morse_speed": speed_name(morse::speed()),
        "my_name": name(),
        "announcing_my_name": announcing(),
        "dongles_heard": shared.stations.iter().map(|s| json!({
            "who": who(&shared, s.address.as_deref()),
            "address": s.address,
            "name": s.name,
            "signal_dbm": s.signal,
            "heard_seconds_ago": SystemTime::now().duration_since(s.heard).unwrap_or_default().as_secs(),
        })).collect::<Vec<_>>(),
        "messages_received": shared.inbox.iter().filter(|m| !m.outgoing).count(),
        "last_message_index": shared.inbox.last().map(|m| m.index),
        "lossless_stream": match stream {
            Ok(Some((doing, confirmed, total, confirms))) => json!({
                "on": true,
                "sender": doing,
                "messages_handed_over": total,
                "confirmed_by_the_other_side": confirmed,
                "delivery_can_be_confirmed": confirms,
            }),
            _ => json!({ "on": false }),
        },
    })
}

/// What can go out as Morse: A to Z, 0 to 9, single spaces between words.
fn morse_text(text: &str) -> Result<String, String> {
    let upper = text.split_whitespace().collect::<Vec<_>>().join(" ").to_uppercase();
    if upper.is_empty() {
        return Err("There is nothing to send.".into());
    }
    if let Some(bad) = upper.chars().find(|c| !(c.is_ascii_uppercase() || c.is_ascii_digit() || *c == ' ')) {
        return Err(format!("The radio link carries only A to Z, 0 to 9 and spaces; it cannot send {bad:?}. Spell it out or leave it out."));
    }
    if upper.chars().count() > 80 {
        return Err(format!("That is {} characters; the limit is 80. Send it in pieces.", upper.chars().count()));
    }
    Ok(upper)
}

/// Switch to sending, send, switch back to receiving. Returns how long it took.
/// Send one plain message and wait until the dongle reports it sent.
/// `listed`: the mailbox entry that already stands for it, from the window's
/// box; otherwise an entry is added once it has gone out.
fn transmit(dongle: &Dongle, text: &str, airtime: f64, agent: bool, listed: Option<u64>) -> Result<f64, String> {
    let port = dongle.port.as_str();
    let role = &dongle.role;
    let started = Instant::now();
    // A dongle that sends and receives stays as it is; one that only receives
    // is switched to sending for the message and back afterwards.
    let before = role.lock().unwrap().clone();
    if before != "tx" && before != "duplex" {
        if write_line(Some(port), "tx") == 0 {
            return Err("The dongle is no longer connected.".into());
        }
        if !wait_for_role(role, "tx", 8.0) {
            return Err("The dongle did not switch to sending. It may be running firmware from before role switching; reload it with tools/deploy.sh.".into());
        }
    }
    if announcing() {
        // The dongle refuses a message while it is repeating one.
        write_line(Some(port), "morse-stop");
        std::thread::sleep(Duration::from_millis(400));
    }
    // The dongle takes one message at a time and refuses another while one is
    // on the air, such as one sent with the Radio scope tab's own button:
    // wait for that to end and hand ours over again, for up to a minute.
    let give_up = Instant::now() + Duration::from_secs(60);
    let mut sent = false;
    let mut refused = false;
    loop {
        let done = dongle.morse_done.load(Ordering::SeqCst);
        let busy = MORSE_BUSY.load(Ordering::SeqCst);
        if write_line(Some(port), &format!("morse {text}")) == 0 {
            break;
        }
        // Its answer comes within a moment: busy, or nothing and the frame starts.
        std::thread::sleep(Duration::from_millis(600));
        refused = MORSE_BUSY.load(Ordering::SeqCst) != busy;
        if refused {
            if Instant::now() > give_up {
                break;
            }
            std::thread::sleep(Duration::from_millis(900));
            continue;
        }
        let until = Instant::now() + Duration::from_secs_f64(airtime + 12.0);
        while dongle.morse_done.load(Ordering::SeqCst) == done && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(100));
        }
        sent = dongle.morse_done.load(Ordering::SeqCst) != done;
        break;
    }
    if before != "duplex" {
        // Back to receiving either way, so that an answer can be heard.
        write_line(Some(port), "rx");
        wait_for_role(role, "rx", 8.0);
    } else if announcing() {
        write_line(Some(port), &format!("morse-loop ID {}", name()));
    }
    if sent {
        if listed.is_none() {
            outgoing(text, None, announced_name(text).is_some(), agent);
        }
        Ok(started.elapsed().as_secs_f64())
    } else if refused {
        Err("the dongle is busy repeating a message; press Stop Morse in the Radio scope tab and send it again".into())
    } else {
        Err("the dongle did not report it as sent".into())
    }
}

fn send_lossless(text: &str, port: Option<&str>) -> Result<Value, String> {
    if text.is_empty() {
        return Err("There is nothing to send.".into());
    }
    match crate::lossless_status(port)? {
        None => return Err("The lossless stream is off on this machine. Call set_lossless with on: true here, and have the other side do the same.".into()),
        Some((_, _, _, false)) => {}
        Some(_) => {}
    }
    let (place, seconds) = crate::lossless_send(text, port)?;
    outgoing(text, Some(place), false, true);
    let confirms = matches!(crate::lossless_status(port), Ok(Some((_, _, _, true))));
    Ok(json!({
        "queued": text,
        "place_in_stream": place,
        "seconds_on_the_air_per_pass": seconds.round(),
        "delivery_can_be_confirmed": confirms,
        "note": if confirms {
            "It is repeated until the other side confirms it. `status` shows confirmed_by_the_other_side; when that reaches this place in the stream, it has arrived."
        } else {
            "This dongle is not in the 'both' role, so it cannot hear a confirmation: the message is repeated indefinitely. Use set_role both (or set_lossless on) at both ends."
        },
    }))
}

fn set_lossless(args: &Value) -> Result<Value, String> {
    let on = args["on"].as_bool().ok_or("`on` must be true or false.")?;
    let port = requested_port(args)?;
    if on {
        let Dongle { port, role, .. } = dongle(port)?;
        crate::lossless_set(true)?;
        if *role.lock().unwrap() != "duplex" {
            if write_line(Some(&port), "duplex") == 0 {
                return Err("The dongle is no longer connected.".into());
            }
            if !wait_for_role(&role, "duplex", 8.0) {
                return Err("The lossless stream is on, but the dongle did not switch to sending and receiving. Its firmware may be from before that role existed; reload it with tools/deploy.sh. Until then it cannot confirm or be confirmed.".into());
            }
        }
        Ok(json!({ "lossless_stream": "on", "dongle_is_now": role_name(&role.lock().unwrap()), "note": "The other side has to turn it on too." }))
    } else {
        crate::lossless_set(false)?;
        Ok(json!({ "lossless_stream": "off" }))
    }
}

/// Messages typed in the window's box, in the order they are to go out:
/// the mailbox entry that stands for each, and its text.
static OUTBOX: Mutex<VecDeque<(u64, String)>> = Mutex::new(VecDeque::new());
static OUTBOX_THREAD: std::sync::Once = std::sync::Once::new();

fn set_status(index: u64, status: Option<String>) {
    let mut shared = SHARED.lock().unwrap();
    if let Some(m) = shared.inbox.iter_mut().rev().take(120).find(|m| m.index == index) {
        m.status = status;
        if m.status.is_none() {
            m.at = SystemTime::now(); // the time it went out
        }
    }
}

/// From the window's message box: a plain message to send. It is listed in
/// the mailbox at once and goes out when the dongle is free, after any typed
/// before it, so that nothing typed while another message is on the air is
/// lost. Returns the text as it goes out, its time on the air in seconds, and
/// how many are waiting ahead of it.
pub fn send_from_window(text: &str) -> Result<(String, f64, usize), String> {
    let text = morse_text(text)?;
    dongle(None)?;
    let airtime = morse::airtime_seconds(&text);
    let index = {
        let mut shared = SHARED.lock().unwrap();
        let index = shared.inbox.last().map_or(1, |m| m.index + 1);
        let announcement = announced_name(&text).is_some();
        add(&mut shared, Received { index, at: SystemTime::now(), text: text.clone(), outgoing: true, from: None, scope: false, dongle: false, verified: false, place: None, announcement, agent: false, sound: false, again: None, status: Some("waiting to be sent".into()) });
        index
    };
    let ahead = {
        let mut outbox = OUTBOX.lock().unwrap();
        outbox.push_back((index, text.clone()));
        outbox.len() - 1 + usize::from(SENDING.load(Ordering::SeqCst))
    };
    OUTBOX_THREAD.call_once(|| {
        std::thread::spawn(|| {
            loop {
                let next = OUTBOX.lock().unwrap().pop_front();
                let Some((index, text)) = next else {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                // One at a time, also with what an agent is sending.
                while SENDING.swap(true, Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(200));
                }
                set_status(index, Some("on the air now".into()));
                // Whatever goes wrong with one message, the queue lives on for the next.
                let result = std::panic::catch_unwind(|| dongle(None).and_then(|dongle| transmit(&dongle, &text, morse::airtime_seconds(&text), false, Some(index))))
                    .unwrap_or_else(|_| Err("something went wrong in the program while sending it".into()));
                SENDING.store(false, Ordering::SeqCst);
                set_status(index, result.err().map(|why| format!("not sent: {why}")));
            }
        });
    });
    Ok((text, airtime, ahead))
}

/// Messages from the window's box that have not gone out yet.
pub fn waiting_to_send() -> usize {
    OUTBOX.lock().unwrap().len()
}

/// A message is on its way out.
pub fn sending() -> bool {
    SENDING.load(Ordering::SeqCst)
}

fn send_by_sound(text: &str) -> Result<Value, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("There is nothing to send.".into());
    }
    let seconds: f64 = ask_sound(SoundAsk::Send(text.to_string()))?.parse().unwrap_or(0.0);
    Ok(json!({
        "playing": text,
        "seconds": seconds.round(),
        "note": "Being played through this machine's speaker with an ID in front, as in NASH#12 text. The other machine has to be listening. If both machines' sound links are in the both role, the other side confirms it and it is sent again up to three times until then; the Messages panel and `receive_messages` on the other side show the result. If this machine is listening it also hears its own message, listed as from this machine's own speaker."
    }))
}

fn send_message(args: &Value) -> Result<Value, String> {
    if args["by_sound"].as_bool().unwrap_or(false) {
        return send_by_sound(args["text"].as_str().ok_or("`text` is missing.")?);
    }
    let port = requested_port(args)?;
    if args["lossless"].as_bool().unwrap_or(false) {
        return send_lossless(args["text"].as_str().ok_or("`text` is missing.")?, port);
    }
    let text = morse_text(args["text"].as_str().ok_or("`text` is missing.")?)?;
    let wait = args["wait"].as_bool().unwrap_or(true);
    let dongle = dongle(port)?;
    let airtime = morse::airtime_seconds(&text);
    if SENDING.swap(true, Ordering::SeqCst) {
        return Err("A message is already being sent. Wait for it to finish (see `status`).".into());
    }
    if wait && airtime + 10.0 <= MAX_WAIT {
        let result = transmit(&dongle, &text, airtime, true, None);
        SENDING.store(false, Ordering::SeqCst);
        let seconds = result?;
        Ok(json!({ "sent": text, "port": dongle.port, "seconds": seconds.round(), "dongle_is_now": role_name(&dongle.role.lock().unwrap()) }))
    } else {
        let background = text.clone();
        let port = dongle.port.clone();
        std::thread::spawn(move || {
            let _ = transmit(&dongle, &background, airtime, true, None);
            SENDING.store(false, Ordering::SeqCst);
        });
        Ok(json!({
            "sending": text,
            "port": port,
            "on_the_air_for_seconds": airtime.round(),
            "note": "Being sent in the background. `status` shows sending_a_message_now until it is done; the dongle then goes back to receiving."
        }))
    }
}

fn receive_messages(args: &Value) -> Result<Value, String> {
    let after = args["after"].as_u64();
    let wait = args["wait_seconds"].as_f64().unwrap_or(0.0).clamp(0.0, MAX_WAIT);
    let until = Instant::now() + Duration::from_secs_f64(wait);
    loop {
        {
            let shared = SHARED.lock().unwrap();
            let incoming = shared.inbox.iter().filter(|m| !m.outgoing);
            let fresh: Vec<&Received> = match after {
                Some(after) => incoming.filter(|m| m.index > after).collect(),
                None => {
                    let all: Vec<&Received> = incoming.collect();
                    all[all.len().saturating_sub(10)..].to_vec()
                }
            };
            if !fresh.is_empty() || Instant::now() >= until {
                let now = SystemTime::now();
                let messages: Vec<Value> = fresh
                    .iter()
                    .map(|m| {
                        json!({
                            "index": m.index,
                            "text": m.text,
                            "from": if m.sound { sound_who(m) } else { who(&shared, m.from.as_deref()) },
                            "id": if m.sound { m.from.clone().filter(|tag| is_tag(tag)) } else { None },
                            "announcement": m.announcement,
                            "times": m.again.map_or(1, |a| a.0),
                            "last_seconds_ago": m.again.map(|a| now.duration_since(a.1).unwrap_or_default().as_secs()),
                            "seconds_ago": now.duration_since(m.at).unwrap_or_default().as_secs(),
                            "read_by": match (m.verified, m.scope, m.dongle) {
                                _ if m.sound => "sound link",
                                (true, ..) => "lossless stream",
                                (_, true, true) => "scope and dongle",
                                (_, true, false) => "scope",
                                _ => "dongle",
                            },
                            "verified": m.verified,
                        })
                    })
                    .collect();
                let last = shared.inbox.last().map(|m| m.index).or(after).unwrap_or(0);
                return Ok(json!({
                    "messages": messages,
                    "last_index": last,
                    "message_arriving_now": shared.link.reading,
                    "hearing_the_other_dongle": shared.link.live && shared.link.receiving,
                }));
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// How fast this machine's dongle sends Morse, in packets per unit.
pub fn set_speed(unit: usize) {
    morse::set_speed(unit);
    write_line(None, &format!("speed {}", morse::speed()));
}

fn speed_name(unit: usize) -> &'static str {
    match unit {
        5 => "fast",
        3 => "fastest",
        _ => "normal",
    }
}

fn set_speed_tool(args: &Value) -> Result<Value, String> {
    let unit = match args["speed"].as_str() {
        Some("normal") => 10,
        Some("fast") => 5,
        Some("fastest") => 3,
        _ => return Err("`speed` must be \"normal\", \"fast\" or \"fastest\".".into()),
    };
    dongle(None)?;
    if SENDING.load(Ordering::SeqCst) {
        return Err("A message is being sent; change the speed when it is done.".into());
    }
    set_speed(unit);
    Ok(json!({
        "morse_speed": speed_name(unit),
        "seconds_per_character": (23.0 * unit as f64 / 10.0).round() / 10.0,
        "note": "This is the speed this machine sends at. The other side reads it at that speed by itself if its dongle firmware and scope are from 2026-12-13 evening or later; an older receiver reads nonsense. Faster needs a stronger link: go back to normal if messages come out wrong."
    }))
}

fn announce_tool(args: &Value) -> Result<Value, String> {
    if let Some(name) = args["name"].as_str() {
        set_name(name)?;
    }
    let Some(on) = args["on"].as_bool() else {
        return Err("`on` must be true or false.".into());
    };
    let said = announce(on)?;
    Ok(json!({ "announcing": announcing(), "my_name": name(), "note": said }))
}

fn set_role(args: &Value) -> Result<Value, String> {
    if args["link"].as_str() == Some("sound") {
        let role = match args["role"].as_str() {
            Some(role @ ("receive" | "send" | "both" | "stop")) => role,
            _ => return Err("`role` must be 'receive', 'send', 'both' or 'stop'.".into()),
        };
        let now = ask_sound(SoundAsk::Role(role.to_string()))?;
        return Ok(json!({ "sound_link_is_now": now }));
    }
    let (word, want) = match args["role"].as_str() {
        Some("receive") => ("rx", "rx"),
        Some("send") => ("tx", "tx"),
        Some("both") => ("duplex", "duplex"),
        Some("stop") => ("idle", "idle"),
        _ => return Err("`role` must be 'receive', 'send', 'both' or 'stop'.".into()),
    };
    let Dongle { port, role, .. } = dongle(requested_port(args)?)?;
    if write_line(Some(&port), word) == 0 {
        return Err("The dongle is no longer connected.".into());
    }
    if !wait_for_role(&role, want, 8.0) {
        return Err("The dongle did not answer the change of role.".into());
    }
    Ok(json!({ "port": port, "dongle_is_now": role_name(want) }))
}

fn call(name: &str, args: &Value) -> Value {
    let result = if !enabled() {
        Err("The MCP server is switched off in MalCom Scope. Someone at that machine can switch it on in the Agents tab.".to_string())
    } else {
        run_tool(name, args)
    };
    match &result {
        // Spread out, so that the window can wrap it at the spaces.
        Ok(value) => log(name, args, true, &serde_json::to_string_pretty(value).unwrap_or_default()),
        Err(why) => log(name, args, false, why),
    }
    match result {
        Ok(value) => json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&value).unwrap_or_default() }], "isError": false }),
        Err(why) => json!({ "content": [{ "type": "text", "text": why }], "isError": true }),
    }
}

fn run_tool(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "status" => Ok(status(requested_port(args)?)),
        "send_message" => send_message(args),
        "receive_messages" => receive_messages(args),
        "set_role" => set_role(args),
        "set_lossless" => set_lossless(args),
        "announce" => announce_tool(args),
        "set_speed" => set_speed_tool(args),
        other => Err(format!("There is no tool called {other:?}.")),
    }
}

// ---------------------------------------------------------------- protocol

fn reply(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

/// Answer one JSON-RPC message. None for a notification, which gets no answer.
pub fn handle(message: &Value) -> Option<Value> {
    let id = message.get("id")?;
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    Some(match message["method"].as_str().unwrap_or("") {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or("");
            let version = if VERSIONS.contains(&asked) { asked } else { VERSIONS[0] };
            let client = params["clientInfo"]["name"].as_str().unwrap_or("an agent");
            log("initialize", &Value::Null, true, &format!("{client} connected"));
            reply(id, json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "malcom", "title": "MalCom radio link", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => reply(id, json!({})),
        "tools/list" => {
            log("tools/list", &Value::Null, true, "the list of tools");
            reply(id, json!({ "tools": tools() }))
        }
        "tools/call" => match params["name"].as_str() {
            Some(name) => reply(id, call(name, params.get("arguments").unwrap_or(&Value::Null))),
            None => failure(id, -32602, "tools/call needs a tool name"),
        },
        other => failure(id, -32601, &format!("method not found: {other}")),
    })
}

// -------------------------------------------------------------------- HTTP

/// Serve MCP on 127.0.0.1 only. Returns the port, or why it could not listen.
pub fn serve_http(port: u16) -> Result<u16, String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("port {port}: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    // Not waiting in `accept`, so that the stop switch is seen.
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let stopped = stop.clone();
    let thread = std::thread::Builder::new()
        .name("mcp".into())
        .spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        std::thread::spawn(move || {
                            // On some systems a connection takes after its listener.
                            let _ = stream.set_nonblocking(false);
                            let _ = connection(stream, port);
                        });
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(40)),
                }
            }
        })
        .map_err(|e| e.to_string())?;
    if let Some((old, _)) = SERVER.lock().unwrap().replace((stop, thread)) {
        old.store(true, Ordering::SeqCst); // a server started some other way
    }
    Ok(port)
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

fn connection(mut stream: TcpStream, port: u16) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(15)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut parts = request.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (mut length, mut origin) = (0usize, None::<String>);
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            match name.trim().to_ascii_lowercase().as_str() {
                "content-length" => length = value.trim().parse().unwrap_or(0),
                "origin" => origin = Some(value.trim().to_string()),
                _ => {}
            }
        }
    }
    // A web page open in a browser on this machine could otherwise make the
    // dongle transmit: browsers say where a request comes from, and only this
    // server's own address is let through. Programs send no Origin at all.
    let own = [format!("http://127.0.0.1:{port}"), format!("http://localhost:{port}")];
    if origin.is_some_and(|o| !own.contains(&o)) {
        return respond(&mut stream, "403 Forbidden", r#"{"error":"requests from web pages are refused"}"#);
    }
    if path.split('?').next() != Some("/mcp") {
        return respond(&mut stream, "404 Not Found", r#"{"error":"the MCP endpoint is /mcp"}"#);
    }
    if method != "POST" {
        write!(stream, "HTTP/1.1 405 Method Not Allowed\r\nAllow: POST\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return stream.flush();
    }
    if length > 1_000_000 {
        return respond(&mut stream, "413 Payload Too Large", r#"{"error":"request too large"}"#);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let answer = match serde_json::from_slice::<Value>(&body) {
        Ok(Value::Array(batch)) => {
            let answers: Vec<Value> = batch.iter().filter_map(handle).collect();
            (!answers.is_empty()).then(|| Value::Array(answers))
        }
        Ok(message) => handle(&message),
        Err(_) => Some(failure(&Value::Null, -32700, "the request is not JSON")),
    };
    match answer {
        Some(answer) => respond(&mut stream, "200 OK", &answer.to_string()),
        None => {
            // A notification: accepted, nothing to say.
            write!(stream, "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
            stream.flush()
        }
    }
}

// ------------------------------------------------------------------- stdio

/// Send one request to the scope running on this machine and return its answer.
fn ask_scope(port: u16, body: &str) -> Option<Value> {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs_f64(MAX_WAIT + 30.0))).ok()?;
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    serde_json::from_str(answer.split_once("\r\n\r\n")?.1).ok()
}

/// `malcom-ui --mcp`: speak MCP on standard input and output, one JSON
/// message per line. The protocol's own questions are answered here; tool
/// calls go to the scope, which has the dongle.
pub fn run_stdio(port: u16) {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(&line) {
            Err(_) => Some(failure(&Value::Null, -32700, "the request is not JSON")),
            Ok(message) if message["method"] == "tools/call" && message.get("id").is_some() => {
                Some(ask_scope(port, &line).unwrap_or_else(|| {
                    reply(&message["id"], json!({
                        "content": [{ "type": "text", "text": "MalCom Scope is not running on this machine, so there is no radio to use. Start it with ./start.sh (start.bat on Windows) from the MalCom folder, connect the dongle, and try again." }],
                        "isError": true
                    }))
                }))
            }
            Ok(message) => handle(&message),
        };
        if let Some(answer) = answer {
            if writeln!(stdout, "{answer}").and_then(|_| stdout.flush()).is_err() {
                break;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The tests share the server's one inbox and one list of dongles.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    /// The mailbox is shared by the whole program: a test that touches it,
    /// in this file or another, holds this for as long as it runs.
    pub(crate) fn fresh() -> std::sync::MutexGuard<'static, ()> {
        let guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *SHARED.lock().unwrap() = Shared::default();
        SENDING.store(false, Ordering::SeqCst);
        set_enabled(true);
        ACTIVITY.lock().unwrap().clear();
        NAME.lock().unwrap().clear();
        ANNOUNCING.store(false, Ordering::SeqCst);
        guard
    }

    fn tool(name: &str, arguments: Value) -> (bool, String) {
        let answer = handle(&json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": { "name": name, "arguments": arguments } })).unwrap();
        let result = &answer["result"];
        (result["isError"].as_bool().unwrap(), result["content"][0]["text"].as_str().unwrap().to_string())
    }

    #[test]
    fn answers_the_protocols_own_questions() {
        let _guard = fresh();
        let hello = handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } } })).unwrap();
        assert_eq!(hello["result"]["protocolVersion"], "2025-03-26");
        assert!(hello["result"]["capabilities"]["tools"].is_object());
        let newer = handle(&json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": { "protocolVersion": "2099-01-01" } })).unwrap();
        assert_eq!(newer["result"]["protocolVersion"], VERSIONS[0]);
        // A notification gets no answer; an unknown method gets an error.
        assert!(handle(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).is_none());
        assert_eq!(handle(&json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/list" })).unwrap()["error"]["code"], -32601);
        assert_eq!(handle(&json!({ "jsonrpc": "2.0", "id": 4, "method": "ping" })).unwrap()["result"], json!({}));
        let list = handle(&json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list" })).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["status", "send_message", "receive_messages", "set_role", "set_lossless", "announce", "set_speed"]);
        // The window lists the same tools.
        assert_eq!(names, TOOLS.map(|t| t.0));
        for t in list["result"]["tools"].as_array().unwrap() {
            assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
            assert!(t["description"].as_str().unwrap().len() > 40);
        }
    }

    #[test]
    fn switched_off_every_tool_says_so_and_the_window_sees_the_calls() {
        let _guard = fresh();
        set_enabled(false);
        let (error, why) = tool("status", json!({}));
        assert!(error && why.contains("switched off"), "{why}");
        // The protocol's own questions are still answered, so the agent sees why.
        assert!(handle(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).unwrap()["result"]["tools"].is_array());
        set_enabled(true);
        let (error, _) = tool("status", json!({}));
        assert!(!error);
        let seen: Vec<(String, bool)> = activity().into_iter().map(|r| (r.what, r.worked)).collect();
        assert_eq!(seen, [("status".to_string(), true), ("tools/list".to_string(), true), ("status".to_string(), false)]);
        assert!(activity()[2].answer.contains("switched off"));
        // What the agent sent is kept with the answer.
        tool("receive_messages", json!({ "after": 3 }));
        assert_eq!(activity()[0].arguments, r#"{"after":3}"#);
        assert!(activity()[0].answer.contains("messages"), "{}", activity()[0].answer);
    }

    #[test]
    fn settings_for_claude_and_codex() {
        assert_eq!(claude_command(47800), "claude mcp add --transport http malcom http://127.0.0.1:47800/mcp");
        let mac = "/Users/me/MalCom/ui/target/apps/MalCom Scope.app/Contents/MacOS/malcom-ui";
        let settings: Value = serde_json::from_str(&claude_json(mac, DEFAULT_PORT)).unwrap();
        assert_eq!(settings["mcpServers"]["malcom"], json!({ "command": mac, "args": ["--mcp"] }));
        assert_eq!(codex_toml(mac, DEFAULT_PORT), format!("[mcp_servers.malcom]\ncommand = '{mac}'\nargs = [\"--mcp\"]\n"));
        // Another port is passed on, and a Windows path keeps its backslashes.
        let windows = r"C:\Users\me\MalCom\ui\target\release\malcom-ui.exe";
        assert_eq!(codex_toml(windows, 5000), format!("[mcp_servers.malcom]\ncommand = '{windows}'\nargs = [\"--mcp\", \"--mcp-port\", \"5000\"]\n"));
        let settings: Value = serde_json::from_str(&claude_json(windows, 5000)).unwrap();
        assert_eq!(settings["mcpServers"]["malcom"]["command"], windows);
        assert_eq!(settings["mcpServers"]["malcom"]["args"], json!(["--mcp", "--mcp-port", "5000"]));
        assert!(codex_toml("/it's/here", DEFAULT_PORT).contains("command = \"/it's/here\""));
    }

    #[test]
    fn only_what_morse_can_carry_is_sent() {
        let _guard = fresh();
        assert_eq!(morse_text("  hello   world 73 ").unwrap(), "HELLO WORLD 73");
        assert!(morse_text("what?").unwrap_err().contains("'?'"));
        assert!(morse_text("   ").is_err());
        assert!(morse_text(&"A".repeat(81)).unwrap_err().contains("80"));
        // The tool says so rather than sending something else, and says when there is no dongle.
        let (error, why) = tool("send_message", json!({ "text": "café" }));
        assert!(error && why.contains("A to Z"), "{why}");
        let (error, why) = tool("send_message", json!({ "text": "hello" }));
        assert!(error && why.contains("No dongle"), "{why}");
        let (error, why) = tool("set_role", json!({ "role": "louder" }));
        assert!(error && why.contains("'receive'"), "{why}");
        let (error, _) = tool("no_such_tool", json!({}));
        assert!(error);
    }

    #[test]
    fn sending_switches_the_dongle_over_and_back() {
        let _guard = fresh();
        static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
        // A stand-in dongle: it takes a role when told to, and reports a message sent.
        fn respond(port: Option<&str>, line: &str) -> usize {
            assert_eq!(port, Some("port-a"));
            let target = dongle(port).unwrap();
            SAID.lock().unwrap().push(line.to_string());
            match line {
                "tx" | "rx" | "idle" => *target.role.lock().unwrap() = line.to_string(),
                l if l.starts_with("morse ") => dongle_line("I,morse complete\n", &target.morse_done),
                _ => {}
            }
            1
        }
        let role = Arc::new(Mutex::new("rx".to_string()));
        SAID.lock().unwrap().clear();
        set_writer(respond);
        dongle_connected("port-a", role.clone());
        let (error, text) = tool("send_message", json!({ "text": "hi there" }));
        assert!(!error, "{text}");
        assert!(text.contains("HI THERE") && text.contains("receiving"), "{text}");
        assert_eq!(*SAID.lock().unwrap(), ["tx", "morse HI THERE", "rx"]);
        assert_eq!(*role.lock().unwrap(), "rx");
        // Stopping, and the status that follows.
        let (error, text) = tool("set_role", json!({ "role": "stop" }));
        assert!(!error && text.contains("stopped"), "{text}");
        let (_, text) = tool("status", json!({}));
        assert!(text.contains("port-a") && text.contains("stopped"), "{text}");
        dongle_gone("port-a");
        assert!(tool("status", json!({})).1.contains("\"dongles\": []"));
    }

    #[test]
    fn explicit_port_routes_to_the_second_dongle_and_never_falls_back() {
        let _guard = fresh();
        let first = dongle_connected("COM10", Arc::new(Mutex::new("idle".into())));
        let target = dongle_connected("COM3", Arc::new(Mutex::new("rx".into())));
        dongle_line("I,morse complete", &first);
        assert_eq!(target.load(Ordering::SeqCst), 0);
        set_writer(|port, line| {
            assert_eq!(port, Some("COM3"));
            let target = dongle(port).unwrap();
            match line {
                "tx" | "rx" | "idle" => *target.role.lock().unwrap() = line.to_string(),
                "morse N HERE" => dongle_line("I,morse complete", &target.morse_done),
                _ => panic!("unexpected command {line}"),
            }
            1
        });
        let (error, answer) = tool("send_message", json!({"port":"COM3","text":"N here"}));
        assert!(!error, "{answer}");
        let answer: Value = serde_json::from_str(&answer).unwrap();
        assert_eq!(answer["port"], "COM3");
        assert_eq!(answer["sent"], "N HERE");
        assert_eq!(answer["dongle_is_now"], "receiving");
        assert!(!tool("set_role", json!({"port":"COM3","role":"stop"})).0);
        dongle_gone("COM3");
        for port in [json!("COM3"), json!(""), json!(3), Value::Null] {
            assert!(tool("send_message", json!({"port":port,"text":"N HERE"})).0);
        }
        assert_eq!(first.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn two_readings_of_one_message_are_one_message() {
        let _guard = fresh();
        received("HELLO WORLD", false, None);
        received("HELLO WORLD", true, None); // the dongle read the same
        received("HELLO WORLD", false, None); // sent again: the same entry, counted twice
        received("HELLO WORLB", true, None); // the dongle read this one differently
        received("  ", false, None);
        let (_, text) = tool("receive_messages", json!({}));
        let got: Value = serde_json::from_str(&text).unwrap();
        let list: Vec<(u64, &str, &str, u64)> = got["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (m["index"].as_u64().unwrap(), m["text"].as_str().unwrap(), m["read_by"].as_str().unwrap(), m["times"].as_u64().unwrap()))
            .collect();
        assert_eq!(list, [(1, "HELLO WORLD", "scope and dongle", 2), (2, "HELLO WORLB", "dongle", 1)]);
        assert_eq!(got["last_index"], 2);
        // Only what is newer than the caller has seen; and waiting returns as soon as something arrives.
        let (_, text) = tool("receive_messages", json!({ "after": 1 }));
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["messages"].as_array().unwrap().len(), 1);
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            received("LATE", false, None);
        });
        let started = Instant::now();
        let (_, text) = tool("receive_messages", json!({ "after": 2, "wait_seconds": 20 }));
        assert!(text.contains("LATE") && started.elapsed() < Duration::from_secs(5), "{text}");
        let started = Instant::now();
        let (_, text) = tool("receive_messages", json!({ "after": 3, "wait_seconds": 0.5 }));
        assert!(text.contains("\"messages\": []") && started.elapsed() >= Duration::from_millis(450), "{text}");
    }

    #[test]
    fn the_mailbox_keeps_one_order_for_what_is_sent_and_received() {
        let _guard = fresh();
        let other = Some("30eda0d785a4");
        received("HELLO", false, other);
        sent("WHO ARE YOU");
        received_verified("exact text", other);
        sent_lossless("ours", 1);
        let numbers: Vec<(u64, bool, String, String)> = mailbox().into_iter().map(|m| (m.number, m.outgoing, m.who, m.text)).collect();
        assert_eq!(numbers, [
            (1, false, "dongle 85A4".to_string(), "HELLO".to_string()),
            (2, true, "me".to_string(), "WHO ARE YOU".to_string()),
            (3, false, "dongle 85A4".to_string(), "exact text".to_string()),
            (4, true, "me".to_string(), "ours".to_string()),
        ]);
        assert!(mailbox()[3].how.contains("not confirmed yet"));
        confirmed(1);
        assert!(mailbox()[3].how.contains("confirmed by the other side"));
        // An agent is given what arrived, numbered as in the mailbox, with the sender.
        let (_, text) = tool("receive_messages", json!({}));
        let got: Value = serde_json::from_str(&text).unwrap();
        let list: Vec<(u64, &str, &str)> = got["messages"].as_array().unwrap().iter().map(|m| (m["index"].as_u64().unwrap(), m["text"].as_str().unwrap(), m["from"].as_str().unwrap())).collect();
        assert_eq!(list, [(1, "HELLO", "dongle 85A4"), (3, "exact text", "dongle 85A4")]);
        // A receiver that does not report addresses still gives a sender.
        received("OLD FIRMWARE", false, None);
        assert_eq!(mailbox()[4].who, "the other dongle");
    }

    #[test]
    fn a_message_typed_in_the_box_is_listed_at_once_and_says_where_it_stands() {
        let _guard = fresh();
        // In this test no dongle takes a command, whatever an earlier test left in place.
        set_writer(|_, _| 0);
        // No dongle: refused, and nothing listed.
        assert!(send_from_window("hello").is_err() && mailbox().is_empty());
        let role = Arc::new(Mutex::new("duplex".to_string()));
        let _done = dongle_connected("test-port", role);
        // Not Morse: refused before anything is listed.
        assert!(send_from_window("no, commas").is_err() && mailbox().is_empty());
        let (text, seconds, _) = send_from_window("hey there").unwrap();
        assert_eq!(text, "HEY THERE");
        assert!(seconds > 10.0);
        let listed = mailbox();
        assert_eq!((listed.len(), listed[0].text.as_str(), listed[0].outgoing, listed[0].pending), (1, "HEY THERE", true, true));
        assert!(listed[0].how == "plain · waiting to be sent" || listed[0].how == "plain · on the air now" || listed[0].how.starts_with("plain · not sent"), "{}", listed[0].how);
        // Nothing takes the command in a test, so it ends as not sent, with the reason, and stays listed.
        let until = Instant::now() + Duration::from_secs(5);
        while !mailbox()[0].how.starts_with("plain · not sent") && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(mailbox()[0].how.starts_with("plain · not sent"), "{}", mailbox()[0].how);
        dongle_gone("test-port");
        // Once it has gone out the entry reads as any sent message does.
        set_status(1, None);
        assert_eq!(mailbox()[0].how, "plain, nothing confirms it arrived");
        assert!(!mailbox()[0].pending);
    }

    #[test]
    fn a_message_the_sender_keeps_repeating_is_one_entry() {
        let _guard = fresh();
        let other = Some("30eda0d76cf8");
        // HERE, again and again, each time read by the dongle and then by the scope.
        for _ in 0..5 {
            received("HERE", true, other);
            received("HERE", false, other);
        }
        let all = mailbox();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].number, all[0].text.as_str(), all[0].again.map(|a| a.0)), (1, "HERE", Some(5)));
        assert_eq!(all[0].how, "plain, read the same by the scope and the dongle");
        let (_, text) = tool("receive_messages", json!({}));
        let got: Value = serde_json::from_str(&text).unwrap();
        assert_eq!((got["messages"].as_array().unwrap().len(), &got["messages"][0]["times"]), (1, &json!(5)));
        // An agent that has seen it is not told again for each repeat.
        received("HERE", false, other);
        let (_, text) = tool("receive_messages", json!({ "after": 1 }));
        assert!(text.contains("\"messages\": []"), "{text}");
        // A different text, another sender, or something of ours in between starts a new entry.
        received("HEIRE", false, other);
        received("HERE", false, other);
        received("HERE", false, Some("30eda0d71234"));
        sent("STOP THAT");
        received("HERE", false, Some("30eda0d71234"));
        let texts: Vec<(String, Option<u32>)> = mailbox().into_iter().map(|m| (m.text, m.again.map(|a| a.0))).collect();
        assert_eq!(texts, [("HERE".to_string(), Some(6)), ("HEIRE".to_string(), None), ("HERE".to_string(), None), ("HERE".to_string(), None), ("STOP THAT".to_string(), None), ("HERE".to_string(), None)]);
    }

    #[test]
    fn a_dongle_that_announces_itself_is_named_once() {
        let _guard = fresh();
        let (a, b) = (Some("30eda0d785a4"), Some("30eda0d71234"));
        heard(a, Some(-61.0));
        received("FIRST", false, a);
        received("ID NILLI", false, a);
        received("ID NILLI", true, a); // the dongle's own reading of the same announcement
        for _ in 0..5 {
            received("ID NILLI", false, a); // it keeps announcing
        }
        received("ID NILL?", false, a); // damaged on the way
        received("ID NJLLI", false, a); // a wrong letter, once: not a new name
        received("ID NILLI", false, a);
        received("ID SANTI", false, b);
        received("AFTER", false, a);
        let seen: Vec<(u64, String, String, String)> = mailbox().into_iter().map(|m| (m.number, m.who, m.text, m.how)).collect();
        // Named messages carry the name, also those from before the announcement.
        assert_eq!(seen, [
            (1, "NILLI (dongle 85A4)".to_string(), "FIRST".to_string(), "plain, read by the scope".to_string()),
            (2, "NILLI (dongle 85A4)".to_string(), "ID NILLI".to_string(), "announced itself".to_string()),
            (3, "SANTI (dongle 1234)".to_string(), "ID SANTI".to_string(), "announced itself".to_string()),
            (4, "NILLI (dongle 85A4)".to_string(), "AFTER".to_string(), "plain, read by the scope".to_string()),
        ]);
        let who: Vec<String> = stations().into_iter().map(|s| s.who).collect();
        assert_eq!(who.len(), 2);
        assert!(who.contains(&"NILLI (dongle 85A4)".to_string()) && who.contains(&"SANTI (dongle 1234)".to_string()), "{who:?}");
        // A new name is taken up when it is heard twice.
        received("ID NELLY", false, a);
        assert_eq!(mailbox().len(), 4);
        received("ID NELLY", false, a);
        assert_eq!(mailbox().last().unwrap().who, "NELLY (dongle 85A4)");
        let (_, text) = tool("status", json!({}));
        assert!(text.contains("\"name\": \"NELLY\"") && text.contains("\"address\": \"30eda0d785a4\""), "{text}");
        // Text that only begins like an announcement is an ordinary message.
        received("ID LIKE TO KNOW", false, b);
        assert_eq!(mailbox().last().unwrap().text, "ID LIKE TO KNOW");
    }

    #[test]
    fn the_mailbox_is_read_back_as_it_was_written() {
        let entry = Received { index: 41, at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000), text: "tab\there\nnew line \\ back".into(), outgoing: false, from: Some("30eda0d785a4".into()), scope: true, dongle: false, verified: true, place: None, announcement: false, agent: false, sound: false, again: None, status: None };
        let line = line_of(&entry);
        assert_eq!(line.matches('\n').count(), 1, "{line:?}");
        let back = entry_of(line.trim_end_matches('\n')).unwrap();
        assert_eq!((back.index, back.at, back.text.as_str(), back.outgoing, back.from.as_deref(), back.scope, back.dongle, back.verified, back.announcement), (41, entry.at, "tab\there\nnew line \\ back", false, Some("30eda0d785a4"), true, false, true, false));
        // Our own lossless message that was never confirmed is no longer waiting after a restart.
        let ours = Received { index: 42, at: entry.at, text: "ours".into(), outgoing: true, from: None, scope: false, dongle: false, verified: false, place: Some(3), announcement: false, agent: false, sound: false, again: None, status: None };
        let back = entry_of(line_of(&ours).trim_end_matches('\n')).unwrap();
        assert!(back.outgoing && back.place.is_none() && back.from.is_none());
        assert!(entry_of("not a line").is_none());
    }

    #[test]
    fn the_sound_link_shares_the_mailbox() {
        let _guard = fresh();
        *NAME.lock().unwrap() = "NASH".into();
        received("BY RADIO", false, Some("30eda0d785a4"));
        // A message with an ID says who sent it; the ID is not part of the text.
        received_sound("GABBY#7 Café 22");
        let (tag, wire) = sound_wire("our answer", true);
        assert_eq!(wire, format!("{tag} our answer"));
        assert!(tag.starts_with("NASH#"), "{tag}");
        sent_sound("our answer", false, &tag, true);
        let seen: Vec<(u64, bool, String, String, String)> = mailbox().into_iter().map(|m| (m.number, m.outgoing, m.who, m.text, m.how)).collect();
        assert_eq!(seen[1], (2, false, "GABBY (by sound)".to_string(), "Café 22".to_string(), "by sound: verified · GABBY#7".to_string()));
        assert_eq!(seen[2], (3, true, "me".to_string(), "our answer".to_string(), format!("by sound as {tag} · waiting for confirmation, try 1 of 3")));
        let (_, text) = tool("receive_messages", json!({ "after": 1 }));
        let got: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(got["messages"][0]["read_by"], "sound link");
        assert_eq!(got["messages"][0]["from"], "GABBY (by sound)");
        assert_eq!(got["messages"][0]["id"], "GABBY#7");
        // A microphone listening while our own speaker sends hears our message: ours by its ID.
        assert!(sound_is_ours(&tag) && !sound_is_ours("GABBY#7"));
        received_sound(&wire);
        let last = mailbox().pop().unwrap();
        assert_eq!((last.who.as_str(), last.text.as_str(), last.how.as_str()), ("this machine's own speaker", "our answer", "by sound: our own message, heard back by this microphone"));
        // The same words from the other machine are theirs, whenever they come.
        received_sound("GABBY#8 our answer");
        assert_eq!(mailbox().pop().unwrap().who, "GABBY (by sound)");
        // The second try, then the confirmation; a confirmation of somebody else's message is not ours.
        sound_try(&tag, 2);
        assert!(mailbox()[2].how.ends_with("waiting for confirmation, try 2 of 3"));
        assert!(!sound_confirmed("GABBY#8"));
        assert!(sound_confirmed(&tag));
        assert!(mailbox()[2].how.ends_with("confirmed by the other side"));
        // One that is never confirmed says so, and a lossless confirmation does not touch it.
        let (lost, _) = sound_wire("unheard", false);
        sent_sound("unheard", true, &lost, true);
        confirmed(5);
        assert!(mailbox().pop().unwrap().how.contains("waiting for confirmation"));
        sound_gave_up(&lost);
        assert_eq!(mailbox().pop().unwrap().how, format!("sent by an agent · by sound as {lost} · not confirmed"));
        // Messages from a sender without IDs are still listed, and our own told by text and time.
        sent_sound("old style", false, "NASH#0", false);
        SHARED.lock().unwrap().inbox.last_mut().unwrap().from = None;
        received_sound("old style");
        assert_eq!(mailbox().pop().unwrap().who, "this machine's own speaker");
        received_sound("from an old sender");
        assert_eq!(mailbox().pop().unwrap().who, "the sound link");
        // An agent's request waits for the window, which is not there in a test.
        let asked = std::thread::spawn(|| tool("send_message", json!({ "text": "by sound", "by_sound": true })));
        let mut taken = Vec::new();
        for _ in 0..100 {
            taken = take_sound_asks();
            if !taken.is_empty() { break; }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(matches!(&taken[0].1, SoundAsk::Send(text) if text == "by sound"));
        answer_sound(taken[0].0, Ok("4.2".into()));
        let (error, text) = asked.join().unwrap();
        assert!(!error && text.contains("\"seconds\": 4.0"), "{text}");
        sound_state("sending and receiving", false);
        assert!(tool("status", json!({})).1.contains("\"role\": \"sending and receiving\""));
        // A line from before the sound flag existed still reads, as a radio message.
        let old = entry_of("7\t1800000000\tin\t-\t10000\t-\tOLD").unwrap();
        assert!(!old.sound && old.scope && old.text == "OLD");
        let new = entry_of(line_of(&Received { index: 8, at: SystemTime::UNIX_EPOCH, text: "s".into(), outgoing: false, from: None, scope: false, dongle: false, verified: true, place: None, announcement: false, agent: false, sound: true, again: None, status: None }).trim_end()).unwrap();
        assert!(new.sound && new.verified);
    }

    #[test]
    fn an_id_on_a_message_by_sound() {
        assert_eq!(sound_parts("NASH#12 Hi there"), (Some("NASH#12"), false, "Hi there"));
        assert_eq!(sound_parts("M7K2#3- single copy"), (Some("M7K2#3"), true, "single copy"));
        // Not IDs: no number, lower case, too long, nothing after it, or no ID at all.
        for plain in ["NASH# Hi", "nash#12 Hi", "TOOLONGNAME#1 Hi", "NASH#12", "NASH#12 ", "Hi there", "#12 Hi", "A#1x Hi"] {
            assert_eq!(sound_parts(plain), (None, false, plain), "{plain:?}");
        }
        assert_eq!(sound_ack("ACK NASH#12"), Some("NASH#12"));
        for not in ["ACK", "ACK NASH", "ACK nash#1", "NASH#12", "ACK NASH#12 more"] {
            assert_eq!(sound_ack(not), None, "{not:?}");
        }
        // Two messages with the same words get different IDs; a machine without a name makes one up and keeps it.
        let _guard = fresh();
        let (first, a) = sound_wire("Hi", true);
        let (second, b) = sound_wire("Hi", true);
        assert!(first != second && a != b);
        assert!(is_id(&sender_id()) && sender_id() == sender_id());
        assert!(sound_wire("x", false).1.contains("- x"));
    }

    #[test]
    fn names_announced_before_a_restart_are_known_after_it() {
        let _guard = fresh();
        let folder = std::env::temp_dir().join(format!("malcom-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let line = |index: u64, flags: &str, text: &str| format!("{index}\t1800000000\tin\t30eda0d76cf8\t{flags}\t-\t{text}\n");
        std::fs::write(folder.join("mailbox.tsv"), [line(73, "100100", "ID NILLI"), line(80, "110000", "NILLI")].concat()).unwrap();
        open_store(folder.clone());
        *STORE.lock().unwrap() = None; // nothing more is written by this or other tests
        let seen: Vec<(u64, String, String)> = mailbox().into_iter().map(|m| (m.number, m.who, m.text)).collect();
        assert_eq!(seen, [(73, "NILLI (dongle 6CF8)".to_string(), "ID NILLI".to_string()), (80, "NILLI (dongle 6CF8)".to_string(), "NILLI".to_string())]);
        assert_eq!(stations()[0].who, "NILLI (dongle 6CF8)");
        // A new message from that dongle carries the name too, and numbers go on from the last.
        received("HELLO", false, Some("30eda0d76cf8"));
        let last = mailbox().pop().unwrap();
        assert_eq!((last.number, last.who.as_str()), (81, "NILLI (dongle 6CF8)"));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_name_is_short_letters_and_digits() {
        assert_eq!(station_name(" nash1 ").unwrap(), "NASH1");
        for bad in ["", "TOO LONG A NAME", "NASH GADRE", "N-1", "ABCDEFGHI"] {
            assert!(station_name(bad).is_err(), "{bad:?}");
        }
        assert_eq!(announced_name("ID NASH1"), Some("NASH1"));
        for not in ["ID", "ID ", "IDNASH", "ID NASH GADRE", "ID NA?H", "HELLO ID NASH"] {
            assert_eq!(announced_name(not), None, "{not:?}");
        }
        // Announcing needs a name, and a dongle.
        let _guard = fresh();
        assert!(tool("announce", json!({ "on": true })).1.contains("name first"));
        let (error, text) = tool("announce", json!({ "on": true, "name": "nash1" }));
        assert!(error && text.contains("No dongle"), "{text}");
        assert_eq!(name(), "NASH1");
        assert!(!announcing());
    }

    #[test]
    fn http_answers_programs_and_refuses_web_pages() {
        let _guard = fresh();
        let port = serve_http(0).unwrap();
        let ask = |request: String| -> String {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream.write_all(request.as_bytes()).unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            answer
        };
        let post = |body: &str, extra: &str| {
            ask(format!("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len()))
        };
        let list = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let answer = post(list, "");
        assert!(answer.starts_with("HTTP/1.1 200") && answer.contains("send_message"), "{answer}");
        // The stdio side reaches the same server.
        assert!(ask_scope(port, list).unwrap()["result"]["tools"].is_array());
        assert!(post(list, "Origin: https://example.com\r\n").starts_with("HTTP/1.1 403"));
        assert!(post(list, &format!("Origin: http://127.0.0.1:{port}\r\n")).starts_with("HTTP/1.1 200"));
        assert!(post(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, "").starts_with("HTTP/1.1 202"));
        assert!(post("not json", "").contains("-32700"));
        assert!(ask(format!("GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")).starts_with("HTTP/1.1 405"));
        assert!(ask(format!("POST /else HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\n\r\n")).starts_with("HTTP/1.1 404"));
    }
}
