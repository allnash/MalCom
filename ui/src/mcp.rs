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
struct Dongle {
    port: String,
    role: Arc<Mutex<String>>,
}

/// A message read off the air.
struct Received {
    index: u64,
    at: SystemTime,
    text: String,
    /// Read by the scope from signal strength, and by the dongle itself.
    scope: bool,
    dongle: bool,
    /// Arrived on the lossless stream: checked, complete and in order.
    verified: bool,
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
    link: LinkStatus,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared { dongles: Vec::new(), inbox: Vec::new(), link: LinkStatus { live: false, receiving: false, packets: 0, lost_percent: 0.0, signal_dbm: None, reading: None } });
/// "I,morse complete" lines seen from any dongle.
static MORSE_DONE: AtomicU64 = AtomicU64::new(0);
/// A message is on its way out.
static SENDING: AtomicBool = AtomicBool::new(false);
/// Agents may use the tools. Switched in the window's Agents tab; while off
/// the server still answers, and every tool says it is switched off.
static ENABLED: AtomicBool = AtomicBool::new(true);
/// The port asked for, and the port being listened on once the server is up.
static PORTS: Mutex<(u16, Option<u16>)> = Mutex::new((DEFAULT_PORT, None));
/// The last few tool calls: when, which tool, and whether it worked.
static ACTIVITY: Mutex<Vec<(SystemTime, String, bool)>> = Mutex::new(Vec::new());

/// One line about each tool, for the window.
pub const TOOLS: [(&str, &str); 5] = [
    ("status", "the dongle's role, whether the other dongle is heard, the lossless stream's progress"),
    ("send_message", "a plain Morse message, or with lossless: true a message that is repeated until confirmed"),
    ("receive_messages", "what has arrived, with a wait for the next message"),
    ("set_role", "receive, send, both at once, or stop"),
    ("set_lossless", "the lossless stream on or off on this machine"),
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

/// The last tool calls, newest first: seconds ago, tool, whether it worked.
pub fn activity() -> Vec<(u64, String, bool)> {
    let now = SystemTime::now();
    ACTIVITY.lock().unwrap().iter().rev().map(|(at, tool, ok)| (now.duration_since(*at).unwrap_or_default().as_secs(), tool.clone(), *ok)).collect()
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

pub fn dongle_connected(port: &str, role: Arc<Mutex<String>>) {
    let mut shared = SHARED.lock().unwrap();
    shared.dongles.retain(|d| d.port != port);
    shared.dongles.push(Dongle { port: port.to_string(), role });
}

pub fn dongle_gone(port: &str) {
    SHARED.lock().unwrap().dongles.retain(|d| d.port != port);
}

/// Every line a dongle prints passes through here.
pub fn dongle_line(line: &str) {
    if line.trim() == "I,morse complete" {
        MORSE_DONE.fetch_add(1, Ordering::SeqCst);
    }
}

pub fn link_status(status: LinkStatus) {
    SHARED.lock().unwrap().link = status;
}

/// A message was read off the air, by the scope (`by_dongle` false) or by the
/// receiving dongle itself. The two read the same signal independently, so
/// the same text from both within a few seconds is one message, confirmed.
pub fn received(text: &str, by_dongle: bool) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let mut shared = SHARED.lock().unwrap();
    let now = SystemTime::now();
    if let Some(same) = shared.inbox.iter_mut().rev().take(4).find(|m| {
        m.text == text && now.duration_since(m.at).unwrap_or_default() < SAME_MESSAGE && if by_dongle { !m.dongle } else { !m.scope }
    }) {
        if by_dongle { same.dongle = true } else { same.scope = true }
        return;
    }
    let index = shared.inbox.last().map_or(1, |m| m.index + 1);
    shared.inbox.push(Received { index, at: now, text: text.to_string(), scope: !by_dongle, dongle: by_dongle, verified: false });
    if shared.inbox.len() > 500 {
        shared.inbox.remove(0);
    }
}

/// A message arrived on the lossless stream: every part checked, the whole
/// message matched against its fingerprint, and delivered in order.
pub fn received_verified(text: &str) {
    let mut shared = SHARED.lock().unwrap();
    let index = shared.inbox.last().map_or(1, |m| m.index + 1);
    shared.inbox.push(Received { index, at: SystemTime::now(), text: text.to_string(), scope: true, dongle: false, verified: true });
    if shared.inbox.len() > 500 {
        shared.inbox.remove(0);
    }
}

// ------------------------------------------------------------------- tools

fn tools() -> Value {
    json!([
        {
            "name": "status",
            "description": "The state of the MalCom radio link on this machine: the dongle and whether it is sending, receiving or stopped; whether packets from the other dongle are arriving, how strong and how many are lost; and any message arriving right now. Call this first.",
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        },
        {
            "name": "send_message",
            "description": "Send a text to the other machine over the radio, as Morse in the dongle's transmit power. Two ways. Plain (the default): letters A to Z, digits and spaces only (lower case is sent as upper case), 80 characters at most, about 2.3 seconds a character, and nothing confirms delivery: the other side has to answer. Lossless (`lossless: true`): any text up to 80 UTF-8 bytes, exact or not at all, repeated until the other side confirms it; much slower, about two minutes for each 12 bytes and more on a poor link, so the call returns at once and `status` reports progress. Lossless needs `set_lossless` on at both ends. A dongle that only sends or only receives cannot hear while it sends, so take turns; a dongle in the 'both' role does not need to.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "What to send. Plain: A to Z, 0 to 9 and spaces, up to 80 characters. Lossless: any text, up to 80 UTF-8 bytes." },
                    "lossless": { "type": "boolean", "description": "Send on the lossless stream instead of as a plain message. Default false." },
                    "wait": { "type": "boolean", "description": "Plain messages only: wait until it has been sent (the default). A message that takes longer than a minute is sent in the background either way." }
                },
                "required": ["text"],
                "additionalProperties": false
            }
        },
        {
            "name": "receive_messages",
            "description": "Messages read off the air on this machine, oldest first. Each has an index; pass the last index you have seen as `after` to get only newer ones, and `wait_seconds` to wait for one to arrive (up to 60). A plain message can have a letter that could not be made out, shown as '?'; `read_by` says who read it: the scope, the receiving dongle, or both, and since the two read the same signal independently, both agreeing means the text is right. A message with `verified: true` came on the lossless stream and is exact. Messages only arrive while the dongle is receiving (role 'receive' or 'both').",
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
                "properties": { "role": { "type": "string", "enum": ["receive", "send", "both", "stop"] } },
                "required": ["role"],
                "additionalProperties": false
            }
        },
        {
            "name": "set_lossless",
            "description": "Turn the lossless stream on or off on this machine. On: the dongle is put in the 'both' role, messages sent with `lossless: true` are repeated until the other side confirms them, and lossless messages from the other side are received and confirmed back. While it is on, plain messages are not read on this machine. Both ends must turn it on.",
            "inputSchema": {
                "type": "object",
                "properties": { "on": { "type": "boolean" } },
                "required": ["on"],
                "additionalProperties": false
            }
        }
    ])
}

const INSTRUCTIONS: &str = "MalCom carries text between two machines over a radio link made of two USB dongles: the sender changes its transmit power in Morse and the receiver reads it from signal strength. Use `status` to see whether this machine's dongle is connected and hearing the other one, `send_message` to send, and `receive_messages` (with `after` and `wait_seconds`) to wait for a reply. Plain messages are quick to set up but slow (about 2.3 s per character), carry only A-Z, 0-9 and spaces, and are lost now and then with nothing to say so: keep them short and send again if no answer comes. For text that must arrive exactly, both ends call `set_lossless` on and send with `lossless: true`: any UTF-8 text, repeated until the other side confirms it, at minutes per message. `set_role both` lets a dongle send and receive at once, so the two sides need not take turns.";

fn write_line(port: Option<&str>, line: &str) -> usize {
    let write = *WRITE.lock().unwrap();
    write.map_or(0, |w| w(port, line))
}

/// The dongle to use, with its role.
fn dongle() -> Result<(String, Arc<Mutex<String>>), String> {
    let shared = SHARED.lock().unwrap();
    shared
        .dongles
        .first()
        .map(|d| (d.port.clone(), d.role.clone()))
        .ok_or_else(|| "No dongle is connected to MalCom Scope on this machine. Plug one in and connect it in the Radio scope tab.".to_string())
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

fn status() -> Value {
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
        "messages_received": shared.inbox.len(),
        "last_message_index": shared.inbox.last().map(|m| m.index),
        "lossless_stream": match crate::lossless_status() {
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
fn transmit(port: &str, role: &Arc<Mutex<String>>, text: &str, airtime: f64) -> Result<f64, String> {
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
    let done = MORSE_DONE.load(Ordering::SeqCst);
    write_line(Some(port), &format!("morse {text}"));
    let until = Instant::now() + Duration::from_secs_f64(airtime + 12.0);
    while MORSE_DONE.load(Ordering::SeqCst) == done && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    let sent = MORSE_DONE.load(Ordering::SeqCst) != done;
    if before != "duplex" {
        // Back to receiving either way, so that an answer can be heard.
        write_line(Some(port), "rx");
        wait_for_role(role, "rx", 8.0);
    }
    if sent {
        Ok(started.elapsed().as_secs_f64())
    } else {
        Err("The dongle did not report the message as sent. It is receiving again; check `status` and try once more.".into())
    }
}

fn send_lossless(text: &str) -> Result<Value, String> {
    if text.is_empty() {
        return Err("There is nothing to send.".into());
    }
    match crate::lossless_status()? {
        None => return Err("The lossless stream is off on this machine. Call set_lossless with on: true here, and have the other side do the same.".into()),
        Some((_, _, _, false)) => {}
        Some(_) => {}
    }
    let (place, seconds) = crate::lossless_send(text)?;
    let confirms = matches!(crate::lossless_status(), Ok(Some((_, _, _, true))));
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
    crate::lossless_set(on)?;
    if on {
        let (port, role) = dongle()?;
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
        Ok(json!({ "lossless_stream": "off" }))
    }
}

fn send_message(args: &Value) -> Result<Value, String> {
    if args["lossless"].as_bool().unwrap_or(false) {
        return send_lossless(args["text"].as_str().ok_or("`text` is missing.")?);
    }
    let text = morse_text(args["text"].as_str().ok_or("`text` is missing.")?)?;
    let wait = args["wait"].as_bool().unwrap_or(true);
    let (port, role) = dongle()?;
    let airtime = morse::airtime_seconds(&text);
    if SENDING.swap(true, Ordering::SeqCst) {
        return Err("A message is already being sent. Wait for it to finish (see `status`).".into());
    }
    if wait && airtime + 10.0 <= MAX_WAIT {
        let result = transmit(&port, &role, &text, airtime);
        SENDING.store(false, Ordering::SeqCst);
        let seconds = result?;
        Ok(json!({ "sent": text, "seconds": seconds.round(), "dongle_is_now": role_name(&role.lock().unwrap()) }))
    } else {
        let background = text.clone();
        std::thread::spawn(move || {
            let _ = transmit(&port, &role, &background, airtime);
            SENDING.store(false, Ordering::SeqCst);
        });
        Ok(json!({
            "sending": text,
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
            let fresh: Vec<&Received> = match after {
                Some(after) => shared.inbox.iter().filter(|m| m.index > after).collect(),
                None => shared.inbox.iter().rev().take(10).rev().collect(),
            };
            if !fresh.is_empty() || Instant::now() >= until {
                let now = SystemTime::now();
                let messages: Vec<Value> = fresh
                    .iter()
                    .map(|m| {
                        json!({
                            "index": m.index,
                            "text": m.text,
                            "seconds_ago": now.duration_since(m.at).unwrap_or_default().as_secs(),
                            "read_by": match (m.verified, m.scope, m.dongle) {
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

fn set_role(args: &Value) -> Result<Value, String> {
    let (word, want) = match args["role"].as_str() {
        Some("receive") => ("rx", "rx"),
        Some("send") => ("tx", "tx"),
        Some("both") => ("duplex", "duplex"),
        Some("stop") => ("idle", "idle"),
        _ => return Err("`role` must be 'receive', 'send', 'both' or 'stop'.".into()),
    };
    let (port, role) = dongle()?;
    if write_line(Some(&port), word) == 0 {
        return Err("The dongle is no longer connected.".into());
    }
    if !wait_for_role(&role, want, 8.0) {
        return Err("The dongle did not answer the change of role.".into());
    }
    Ok(json!({ "dongle_is_now": role_name(want) }))
}

fn call(name: &str, args: &Value) -> Value {
    let result = if !enabled() {
        Err("The MCP server is switched off in MalCom Scope. Someone at that machine can switch it on in the Agents tab.".to_string())
    } else {
        run_tool(name, args)
    };
    {
        let mut activity = ACTIVITY.lock().unwrap();
        activity.push((SystemTime::now(), name.to_string(), result.is_ok()));
        if activity.len() > 30 {
            activity.remove(0);
        }
    }
    match result {
        Ok(value) => json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&value).unwrap_or_default() }], "isError": false }),
        Err(why) => json!({ "content": [{ "type": "text", "text": why }], "isError": true }),
    }
}

fn run_tool(name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "status" => Ok(status()),
        "send_message" => send_message(args),
        "receive_messages" => receive_messages(args),
        "set_role" => set_role(args),
        "set_lossless" => set_lossless(args),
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
            reply(id, json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "malcom", "title": "MalCom radio link", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => reply(id, json!({})),
        "tools/list" => reply(id, json!({ "tools": tools() })),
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
    std::thread::Builder::new()
        .name("mcp".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let _ = connection(stream, port);
                });
            }
        })
        .map_err(|e| e.to_string())?;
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
mod tests {
    use super::*;

    /// The tests share the server's one inbox and one list of dongles.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn fresh() -> std::sync::MutexGuard<'static, ()> {
        let guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        *SHARED.lock().unwrap() = Shared::default();
        SENDING.store(false, Ordering::SeqCst);
        set_enabled(true);
        ACTIVITY.lock().unwrap().clear();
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
        assert_eq!(names, ["status", "send_message", "receive_messages", "set_role", "set_lossless"]);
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
        let seen: Vec<(String, bool)> = activity().into_iter().map(|(_, tool, worked)| (tool, worked)).collect();
        assert_eq!(seen, [("status".to_string(), true), ("status".to_string(), false)]);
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
        static ROLE: Mutex<Option<Arc<Mutex<String>>>> = Mutex::new(None);
        // A stand-in dongle: it takes a role when told to, and reports a message sent.
        fn dongle(_port: Option<&str>, line: &str) -> usize {
            SAID.lock().unwrap().push(line.to_string());
            let role = ROLE.lock().unwrap().clone().unwrap();
            match line {
                "tx" | "rx" | "idle" => *role.lock().unwrap() = line.to_string(),
                l if l.starts_with("morse ") => dongle_line("I,morse complete\n"),
                _ => {}
            }
            1
        }
        let role = Arc::new(Mutex::new("rx".to_string()));
        *ROLE.lock().unwrap() = Some(role.clone());
        SAID.lock().unwrap().clear();
        set_writer(dongle);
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
    fn two_readings_of_one_message_are_one_message() {
        let _guard = fresh();
        received("HELLO WORLD", false);
        received("HELLO WORLD", true); // the dongle read the same
        received("HELLO WORLD", false); // sent again: a new message
        received("HELLO WORLB", true); // the dongle read this one differently
        received("  ", false);
        let (_, text) = tool("receive_messages", json!({}));
        let got: Value = serde_json::from_str(&text).unwrap();
        let list: Vec<(u64, &str, &str)> = got["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (m["index"].as_u64().unwrap(), m["text"].as_str().unwrap(), m["read_by"].as_str().unwrap()))
            .collect();
        assert_eq!(list, [(1, "HELLO WORLD", "scope and dongle"), (2, "HELLO WORLD", "scope"), (3, "HELLO WORLB", "dongle")]);
        assert_eq!(got["last_index"], 3);
        // Only what is newer than the caller has seen; and waiting returns as soon as something arrives.
        let (_, text) = tool("receive_messages", json!({ "after": 2 }));
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["messages"].as_array().unwrap().len(), 1);
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            received("LATE", false);
        });
        let started = Instant::now();
        let (_, text) = tool("receive_messages", json!({ "after": 3, "wait_seconds": 20 }));
        assert!(text.contains("LATE") && started.elapsed() < Duration::from_secs(5), "{text}");
        let started = Instant::now();
        let (_, text) = tool("receive_messages", json!({ "after": 4, "wait_seconds": 0.5 }));
        assert!(text.contains("\"messages\": []") && started.elapsed() >= Duration::from_millis(450), "{text}");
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
