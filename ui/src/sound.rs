//! Acoustic text controls embedded in the MalCom Scope window.
mod log;

use crate::{BLUE, GREEN};
use eframe::egui;
use egui_plot::{Line, Plot};
use malcom_sound::{
    self as audio, DeviceId, Event, MAX_BYTES, Report, Role, SendEstimate, Session, SoundMode,
    Trace, TwoToneBand,
};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use unicode_segmentation::UnicodeSegmentation;

fn mode_label(mode: SoundMode) -> String {
    match mode {
        SoundMode::Audible => "Audible two-tone (1.1–2.6 kHz)".into(),
        SoundMode::TwoTone => "Fast two-tone (21–22.45 kHz)".into(),
        SoundMode::Classic => "Classic (22 kHz)".into(),
        SoundMode::Tuned(band) => format!("Two-tone ({band})"),
    }
}

fn airtime(seconds: f32) -> String {
    let s = seconds.round() as u32;
    if seconds < 60.0 {
        format!("{seconds:.1} s")
    } else {
        format!("{} min {:02} s", s / 60, s % 60)
    }
}

fn show_send_speed(ui: &mut egui::Ui, estimate: SendEstimate, draft: &str) {
    let count = draft.graphemes(true).count();
    let rate = estimate.characters_per_second(count);
    // Keep small rates readable even when a single character uses many UTF-8 bytes.
    let decimals = ((1.0 - rate.log10().floor()) as usize).max(2);
    let unit = if count == 1 {
        "character"
    } else {
        "characters"
    };
    let mut detail = format!("{count} {unit} in {}", airtime(estimate.total_seconds));
    if let Some(start) = estimate.backup_start_seconds {
        detail.push_str(&format!(" · backup starts at {}", airtime(start)));
    }
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.label(
            egui::RichText::new(format!("≈ {rate:.decimals$} characters/s"))
                .size(20.0)
                .strong()
                .color(BLUE),
        );
        ui.label(egui::RichText::new(detail).color(egui::Color32::GRAY));
    });
}

struct Endpoint {
    role: Role,
    devices: Vec<(DeviceId, String)>,
    selected: Option<DeviceId>,
    session: Option<Session>,
    status: String,
    trace: Trace,
    last_device: Option<String>,
    verified_parts: Option<(usize, usize)>,
    retries: u8,
    retry_at: Option<Instant>,
    /// A backup copy has just been heard to its end: that transmission is over.
    copy_done: bool,
    /// A Classic frame with this many bytes of text has started arriving.
    frame_bytes: Option<usize>,
}

impl Endpoint {
    fn new(role: Role) -> Self {
        Self {
            role,
            devices: audio::devices(role),
            selected: None,
            session: None,
            status: if role == Role::Listener {
                "Microphone off."
            } else {
                "Ready to send."
            }
            .into(),
            trace: Trace::default(),
            last_device: None,
            verified_parts: None,
            retries: 0,
            retry_at: None,
            copy_done: false,
            frame_bytes: None,
        }
    }

    fn log_status(&self, mode: SoundMode) {
        let role = if self.role == Role::Listener { "mic" } else { "speaker" };
        let device = self.last_device.as_deref().unwrap_or("no active device");
        let mut line = format!("SOUND {role} · {} · {device} · {}", mode_label(mode), self.status);
        if let Some((have, total)) = self.verified_parts {
            line.push_str(&format!(" · {have}/{total} parts"));
        }
        eprintln!("{line}");
        log::write(&line);
    }

    fn start(&mut self, stream: Result<Session, String>, mode: SoundMode) -> bool {
        match stream {
            Ok(session) => {
                self.last_device = Some(format!("{} · {} Hz", session.device, session.rate));
                self.trace = session.trace.clone();
                self.session = Some(session);
                self.status = if self.role == Role::Listener {
                    "Opening microphone. Wait for Ready before sending."
                } else {
                    "Sending through the speakers…"
                }
                .into();
                self.log_status(mode);
                true
            }
            Err(e) => {
                self.last_device = None;
                self.trace = Trace::default();
                self.status = e;
                self.log_status(mode);
                false
            }
        }
    }

    fn reconnect(&mut self) {
        self.session = None;
        if self.retries < 3 {
            let delay = 1 << self.retries;
            self.retry_at = Some(Instant::now() + Duration::from_secs(delay));
            self.retries += 1;
            self.status.push_str(&format!(
                " Reconnecting in {delay}s (attempt {}/3).",
                self.retries
            ));
        } else {
            self.retry_at = None;
            self.status
                .push_str(" Select a microphone and start listening again.");
        }
    }

    fn stop(&mut self) {
        self.session = None;
        self.retry_at = None;
        self.retries = 0;
        self.status = if self.role == Role::Listener {
            "Microphone off."
        } else {
            "Transmission stopped."
        }
        .into();
    }

    fn choose_device(&mut self, ui: &mut egui::Ui, label: &str) {
        ui.add_enabled_ui(self.session.is_none() && self.retry_at.is_none(), |ui| {
            ui.horizontal_wrapped(|ui| {
                let device = self
                    .selected
                    .as_ref()
                    .and_then(|id| self.devices.iter().find(|d| &d.0 == id))
                    .map(|d| d.1.as_str())
                    .unwrap_or("System default");
                egui::ComboBox::from_label(label)
                    .selected_text(device)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.selected, None, "System default");
                        for (id, name) in &self.devices {
                            ui.selectable_value(&mut self.selected, Some(id.clone()), name);
                        }
                    });
                if ui.small_button("Refresh").clicked() {
                    self.devices = audio::devices(self.role);
                    if self
                        .selected
                        .as_ref()
                        .is_some_and(|id| !self.devices.iter().any(|d| &d.0 == id))
                    {
                        self.selected = None;
                    }
                }
            });
        });
    }

    fn details(&self, ui: &mut egui::Ui) {
        ui.label(&self.status);
        if let Some((have, total)) = self.verified_parts {
            ui.small(format!("{have} of {total} message parts verified"));
        }
        if let Some(s) = &self.session {
            ui.small(format!("{} · {} Hz", s.device, s.rate));
        }
    }

    fn plot(&self, ui: &mut egui::Ui, label: &str, color: egui::Color32) {
        ui.label(label);
        Plot::new(label)
            .height(110.0)
            .allow_scroll(false)
            .allow_drag(false)
            .allow_zoom(false)
            .include_x(-5.0)
            .include_x(0.0)
            .include_y(-140.0)
            .include_y(0.0)
            .show(ui, |p| {
                p.line(
                    Line::new(label, self.trace.points())
                        .color(color)
                        .width(2.0),
                )
            });
    }

    fn poll(&mut self, messages: &mut Vec<String>, mode: SoundMode) {
        while let Some(e) = self.session.as_ref().and_then(|s| s.events.try_recv().ok()) {
            match e {
                Event::Heard(Report::Ready) => {
                    self.retries = 0;
                    self.status = format!("Ready. Listening for {}.", mode_label(mode));
                }
                Event::Heard(Report::Receiving(n)) => {
                    self.frame_bytes = Some(n);
                    self.status = format!("Receiving a {n}-byte frame…")
                }
                Event::Heard(Report::Message(text)) => {
                    self.verified_parts = None;
                    messages.push(text);
                    self.status = "Message verified. Listening for the next one.".into();
                }
                Event::Heard(Report::Backup(text)) => {
                    self.verified_parts = None;
                    self.copy_done = true;
                    messages.push(text);
                    self.status = "Message verified from the backup copy.".into();
                }
                Event::Heard(Report::DuplicateBackup) => {
                    // The second copy of the message just listed; a message sent
                    // again by hand has its own ID and is listed again.
                    self.copy_done = true;
                    self.status = "Backup verified: the second copy of the message above, nothing new.".into()
                }
                Event::Heard(Report::Parts(have, total)) => {
                    self.verified_parts = Some((have, total));
                    self.status = "Listening for the remaining parts.".into();
                }
                Event::Heard(Report::Damaged) => {
                    self.status = "Incomplete copy. Listening for a backup or resend.".into()
                }
                Event::InputGap => {
                    self.status = "Microphone gap detected. Listening continues.".into()
                }
                Event::OutputGap => {
                    self.status = "Speaker underrun detected. Playback continues.".into()
                }
                Event::BackupStarted => self.status = "Sending the backup copy…".into(),
                Event::RestartInput(e) => {
                    self.status = e;
                    self.reconnect();
                }
                Event::Finished => {
                    self.session = None;
                    self.status =
                        "Playback finished. Check the receiving laptop for confirmation.".into();
                }
                Event::Error(e) => {
                    self.session = None;
                    self.status = format!("Audio stopped. {e}");
                }
            }
            self.log_status(mode);
        }
    }
}

pub struct Panel {
    speaker: Endpoint,
    microphone: Endpoint,
    draft: String,
    messages: Vec<String>,
    sent_at: Instant,
    last_level_log: Instant,
    backup: bool,
    mode: SoundMode,
    receiver: audio::Listener,
    /// macOS is showing its microphone prompt; listening starts when it is answered.
    awaiting_microphone: bool,
    /// The microphone is switched off for this app in System Settings.
    microphone_refused: bool,
    /// Sending is allowed. Off in the receiving-only and stopped roles.
    may_send: bool,
    /// IDs of messages already listed, so that one sent again is not listed twice.
    seen: VecDeque<String>,
    /// Acknowledgements owed: the ID, and when to send it at the earliest and
    /// at the latest. In between it waits for the sender's backup copy to end.
    acks: VecDeque<(String, Instant, Instant)>,
    /// A slow frame is arriving until about then; nothing is played over it.
    hearing_until: Instant,
    /// Our own messages that the other side has not confirmed yet.
    unconfirmed: Vec<Unconfirmed>,
    /// How long what the speaker is playing takes, for the progress bar.
    playing_seconds: f32,
    /// Messages handed over while the speaker was busy, to play in turn:
    /// the text, and whether an agent sent it.
    outbox: VecDeque<(String, bool)>,
    /// Another machine here sends IDs or acknowledgements, so it will confirm
    /// ours. Until one is heard nothing is sent again: an older receiver
    /// would list every repeat as a new message.
    peer_confirms: bool,
}

/// A message of ours waiting for its acknowledgement.
struct Unconfirmed {
    tag: String,
    wire: String,
    tries: u64,
    /// When to send it again, or give up.
    deadline: Instant,
}

/// How often a message is sent before it is given up as not confirmed.
const TRIES: u64 = 3;

/// What the sound link is doing on this machine, as the dongle's roles go.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LinkRole {
    /// The speaker sends; the microphone is off.
    Sending,
    /// The microphone listens; nothing is sent from here.
    Receiving,
    /// The microphone listens all the time and the speaker sends when asked.
    Both,
    Stopped,
}

impl LinkRole {
    pub fn name(self) -> &'static str {
        match self {
            LinkRole::Sending => "sending",
            LinkRole::Receiving => "receiving",
            LinkRole::Both => "sending and receiving",
            LinkRole::Stopped => "stopped",
        }
    }
}

impl Panel {
    pub fn new() -> Self {
        Self {
            speaker: Endpoint::new(Role::Sender),
            microphone: Endpoint::new(Role::Listener),
            draft: String::new(),
            messages: Vec::new(),
            sent_at: Instant::now(),
            last_level_log: Instant::now(),
            backup: true,
            mode: if std::env::args().any(|arg| arg == "--two-tone") {
                SoundMode::TwoTone
            } else {
                SoundMode::Audible
            },
            receiver: audio::Listener::default(),
            awaiting_microphone: false,
            microphone_refused: false,
            may_send: true,
            seen: VecDeque::new(),
            acks: VecDeque::new(),
            hearing_until: Instant::now(),
            unconfirmed: Vec::new(),
            playing_seconds: 0.0,
            outbox: VecDeque::new(),
            peer_confirms: false,
        }
    }

    fn listening(&self) -> bool {
        self.microphone.session.is_some() || self.microphone.retry_at.is_some() || self.awaiting_microphone
    }

    pub fn role(&self) -> LinkRole {
        match (self.may_send, self.listening()) {
            (true, false) => LinkRole::Sending,
            (false, true) => LinkRole::Receiving,
            (true, true) => LinkRole::Both,
            (false, false) => LinkRole::Stopped,
        }
    }

    /// The preset and the role, to keep for the next start.
    pub fn settings(&self) -> String {
        let preset = match self.mode.band() {
            Some(band) => format!("band {:.0}", band.start_hz()),
            None => "classic".to_string(),
        };
        format!("{preset}\n{}", match self.role() {
            LinkRole::Sending => "send",
            LinkRole::Receiving => "receive",
            LinkRole::Both => "both",
            LinkRole::Stopped => "stop",
        })
    }

    /// Take up the preset and the role kept from the last run.
    pub fn restore(&mut self, settings: &str) {
        let mut lines = settings.lines();
        match lines.next().map(str::trim) {
            Some("classic") => self.mode = SoundMode::Classic,
            Some(band) => {
                if let Some(hz) = band.strip_prefix("band ").and_then(|hz| hz.parse::<f64>().ok()) {
                    self.mode = SoundMode::from_band(TwoToneBand::from_start_hz(hz));
                }
            }
            None => {}
        }
        match lines.next().map(str::trim) {
            Some("receive") => self.set_role(LinkRole::Receiving),
            Some("both") => self.set_role(LinkRole::Both),
            Some("stop") => self.set_role(LinkRole::Stopped),
            _ => {}
        }
    }

    /// The speaker is playing a message.
    pub fn playing(&self) -> bool {
        self.speaker.session.is_some()
    }

    /// Change what the sound link does here. Listening may first need the
    /// microphone to be allowed in a macOS prompt; `role` says so meanwhile.
    pub fn set_role(&mut self, role: LinkRole) {
        let (send, listen) = match role {
            LinkRole::Sending => (true, false),
            LinkRole::Receiving => (false, true),
            LinkRole::Both => (true, true),
            LinkRole::Stopped => (false, false),
        };
        self.may_send = send;
        if !send || !listen {
            // Without sending there is no resending, and without listening no confirmation.
            for waiting in self.unconfirmed.drain(..) {
                crate::mcp::sound_gave_up(&waiting.tag);
            }
        }
        if !send {
            self.acks.clear();
            self.outbox.clear();
        }
        if !send && self.speaker.session.is_some() {
            self.speaker.stop();
            self.speaker.log_status(self.mode);
        }
        if listen && !self.listening() {
            self.start_listening();
        } else if !listen && self.listening() {
            self.awaiting_microphone = false;
            self.microphone.stop();
            self.microphone.log_status(self.mode);
        }
        log::write(&format!("role · {}", role.name()));
    }

    /// Why listening did not start, if it did not.
    pub fn microphone_problem(&self) -> Option<String> {
        (self.microphone_refused || (!self.listening() && self.microphone.status.starts_with("Audio stopped"))).then(|| self.microphone.status.clone())
    }

    /// How long to wait for a confirmation after our transmission has ended:
    /// the other side lets a slow frame finish, then plays its acknowledgement.
    fn ack_wait(&self) -> f32 {
        self.mode.send_seconds("ACK ABCDEFGH#123".len(), false) + 7.0
    }

    /// Play `text` through the speaker with the tab's present preset and
    /// backup setting: for the Sound tab, the Messages box and agents. It goes
    /// out with this machine's ID and a number in front, and is sent again
    /// until the other side confirms it, if this machine is listening.
    /// Returns the seconds one sending takes.
    pub fn send_text(&mut self, text: &str, agent: bool) -> Result<f32, String> {
        let text = text.trim();
        if !self.may_send {
            return Err("The sound link is set to receive only here. Choose Start sending or Start both in the Sound tab.".into());
        }
        if text.is_empty() {
            return Err("There is nothing to send.".into());
        }
        if self.speaker.session.is_some() {
            // It waits its turn; nothing typed while the speaker plays is lost.
            if self.mode.send_estimate(text.len() + 14, self.backup).is_none() {
                return Err(format!("A message by sound is up to about {} UTF-8 bytes here; this is {}.", MAX_BYTES - 14, text.len()));
            }
            self.outbox.push_back((text.to_string(), agent));
            return Ok(0.0);
        }
        let (tag, wire) = crate::mcp::sound_wire(text, self.backup);
        let Some(estimate) = self.mode.send_estimate(wire.len(), self.backup) else {
            return Err(format!("A message by sound is up to {} UTF-8 bytes here ({MAX_BYTES} with the sender's ID); this is {}.", MAX_BYTES - (wire.len() - text.len()), text.len()));
        };
        log::write(&format!("send · {} · {tag} · bytes={} backup={}", mode_label(self.mode), wire.len(), self.backup));
        let stream = audio::send_in_mode(self.speaker.selected.as_ref(), &wire, self.backup, self.mode);
        if !self.speaker.start(stream, self.mode) {
            return Err(self.speaker.status.clone());
        }
        self.sent_at = Instant::now();
        self.playing_seconds = estimate.total_seconds;
        // A confirmation can only be heard by a machine that listens.
        let listening = self.listening();
        crate::mcp::sent_sound(text, agent, &tag, listening);
        if listening {
            let deadline = Instant::now() + Duration::from_secs_f32(estimate.total_seconds + self.ack_wait());
            self.unconfirmed.push(Unconfirmed { tag, wire, tries: 1, deadline });
        }
        Ok(estimate.total_seconds)
    }

    /// Something was heard and verified. Returns what to list, if anything.
    /// An acknowledgement confirms one of our messages. A message with an ID
    /// is listed once, however often it is sent, and is owed an
    /// acknowledgement each time: a repeat means ours was not heard.
    fn heard(&mut self, wire: String, now: Instant) -> Option<String> {
        if let Some(tag) = crate::mcp::sound_ack(&wire) {
            if crate::mcp::sound_confirmed(tag) {
                self.peer_confirms = true;
                log::write(&format!("confirmed · {tag}"));
            }
            self.unconfirmed.retain(|u| u.tag != tag);
            return None;
        }
        let (tag, single, _) = crate::mcp::sound_parts(&wire);
        let Some(tag) = tag.map(str::to_string) else {
            return Some(wire); // from a sender without IDs
        };
        if crate::mcp::sound_is_ours(&tag) {
            // Our own speaker, heard by our own microphone. Listed once.
            return (!self.seen.contains(&tag)).then(|| {
                self.remember(tag);
                wire
            });
        }
        self.peer_confirms = true; // it sends IDs, so it acknowledges them too
        if self.may_send && !self.acks.iter().any(|a| a.0 == tag) {
            // After a single copy the air is free at once. Otherwise the
            // backup copy follows: wait for it to end, or for as long as it
            // would take on this preset if it is not heard.
            let wait = if single { 0.5 } else { self.mode.send_seconds(wire.len(), false) + 2.0 };
            self.acks.push_back((tag.clone(), now + Duration::from_millis(500), now + Duration::from_secs_f32(wait)));
        }
        if self.seen.contains(&tag) {
            log::write(&format!("heard again · {tag}"));
            return None;
        }
        self.remember(tag);
        Some(wire)
    }

    fn remember(&mut self, tag: String) {
        self.seen.push_back(tag);
        if self.seen.len() > 64 {
            self.seen.pop_front();
        }
    }

    /// Play what is owed when the air is free: an acknowledgement first, else
    /// a message of ours that has waited long enough for its confirmation.
    fn keep_promises(&mut self, now: Instant) {
        if self.speaker.session.is_some() || now < self.hearing_until {
            return;
        }
        if let Some((tag, earliest, latest)) = self.acks.front().cloned() {
            if now < earliest || now < latest {
                return;
            }
            self.acks.pop_front();
            if !self.may_send {
                return;
            }
            let ack = format!("ACK {tag}");
            log::write(&format!("acknowledge · {tag}"));
            let stream = audio::send_in_mode(self.speaker.selected.as_ref(), &ack, false, self.mode);
            if self.speaker.start(stream, self.mode) {
                self.sent_at = now;
                self.playing_seconds = self.mode.send_seconds(ack.len(), false);
            }
            return;
        }
        if let Some((text, agent)) = self.outbox.pop_front() {
            if let Err(why) = self.send_text(&text, agent) {
                self.speaker.status = why;
            }
            return;
        }
        let Some(at) = self.unconfirmed.iter().position(|u| now >= u.deadline) else {
            return;
        };
        if self.unconfirmed[at].tries >= TRIES || !self.peer_confirms || !self.may_send || !self.listening() {
            let gone = self.unconfirmed.remove(at);
            log::write(&format!("not confirmed · {}", gone.tag));
            crate::mcp::sound_gave_up(&gone.tag);
            return;
        }
        let wire = self.unconfirmed[at].wire.clone();
        let backup = !crate::mcp::sound_parts(&wire).1;
        let Some(estimate) = self.mode.send_estimate(wire.len(), backup) else {
            self.unconfirmed.remove(at);
            return;
        };
        let stream = audio::send_in_mode(self.speaker.selected.as_ref(), &wire, backup, self.mode);
        if self.speaker.start(stream, self.mode) {
            self.sent_at = now;
            self.playing_seconds = estimate.total_seconds;
        }
        let wait = self.ack_wait();
        let again = &mut self.unconfirmed[at];
        again.tries += 1;
        again.deadline = now + Duration::from_secs_f32(estimate.total_seconds + wait);
        log::write(&format!("send again · {} · try {}", again.tag, again.tries));
        crate::mcp::sound_try(&again.tag, again.tries);
    }

    fn open_microphone(&mut self) {
        self.microphone.retries = 0;
        self.receiver.reset_measurements();
        let stream = self
            .receiver
            .start_in_mode(self.microphone.selected.as_ref(), self.mode);
        self.microphone.start(stream, self.mode);
    }

    /// Start listening, asking macOS for the microphone first if need be.
    fn start_listening(&mut self) {
        use crate::microphone::{self, Access};
        self.microphone_refused = false;
        match microphone::access() {
            Access::Allowed => self.open_microphone(),
            Access::NotAsked => {
                microphone::ask();
                self.awaiting_microphone = true;
                self.microphone.status = "Waiting for you to allow the microphone in the macOS prompt.".into();
            }
            Access::Refused => self.refused(),
        }
    }

    fn refused(&mut self) {
        self.microphone_refused = true;
        log::write("microphone permission refused");
        self.microphone.status = "The microphone is switched off for this app, so it would hear only silence. Turn it on in System Settings, Privacy & Security, Microphone (for MalCom Scope, or for the terminal or editor it was started from), then click Start listening again.".into();
    }

    pub fn poll(&mut self) {
        if self.awaiting_microphone {
            match crate::microphone::answer() {
                Some(true) => {
                    self.awaiting_microphone = false;
                    self.open_microphone();
                }
                Some(false) => {
                    self.awaiting_microphone = false;
                    self.refused();
                }
                None => {}
            }
        }
        let had = self.messages.len();
        self.speaker.poll(&mut self.messages, self.mode);
        self.microphone.poll(&mut self.messages, self.mode);
        let now = Instant::now();
        if let Some(bytes) = self.microphone.frame_bytes.take() {
            // A Classic frame: 1.44 s a byte, with four checksum bytes still to come.
            self.hearing_until = now + Duration::from_secs_f32(1.44 * (bytes + 4) as f32 + 1.0);
        }
        let heard: Vec<String> = self.messages.drain(had..).collect();
        for wire in heard {
            // The Messages panel keeps what arrives by sound with everything else.
            if let Some(wire) = self.heard(wire, now) {
                crate::mcp::received_sound(&wire);
                self.messages.push(wire);
            }
        }
        if std::mem::take(&mut self.microphone.copy_done) {
            // The sender's backup copy has ended: the air is free now.
            self.hearing_until = now;
            for ack in &mut self.acks {
                ack.2 = ack.2.min(now + Duration::from_millis(400));
            }
        }
        self.keep_promises(now);
        if self.microphone.session.is_some()
            && self.last_level_log.elapsed() >= Duration::from_secs(1)
        {
            let (gaps, missing) = self.receiver.input_gaps();
            let peak = self.receiver
                .take_interval_band_peak()
                .map_or_else(|| "n/a".into(), |db| format!("{db:.1}"));
            log::write(&format!(
                "mic level · {} · interval_band_peak_dbfs={peak} gaps={gaps} missing_ms={} receipts={}",
                mode_label(self.mode), missing.as_millis(), self.messages.len()
            ));
            self.last_level_log = Instant::now();
        }
        if self
            .microphone
            .retry_at
            .is_some_and(|at| Instant::now() >= at)
        {
            self.microphone.retry_at = None;
            let stream = self
                .receiver
                .start_in_mode(self.microphone.selected.as_ref(), self.mode);
            if !self.microphone.start(stream, self.mode) {
                self.microphone.reconnect();
            }
        }
    }

    pub fn show_activity(&self, ui: &mut egui::Ui) {
        if self.microphone.session.is_some() {
            ui.colored_label(GREEN, "Microphone on");
        }
        if self.speaker.session.is_some() {
            ui.colored_label(BLUE, "Sending audio");
        }
    }

    fn sender(&mut self, ui: &mut egui::Ui, shortcut: bool) {
        ui.heading("Sender");
        self.speaker.choose_device(ui, "Speaker");
        let sending = self.speaker.session.is_some();
        let label = ui.label("Message");
        let edit = ui.add_enabled(
            !sending,
            egui::TextEdit::multiline(&mut self.draft)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .hint_text("Type a message"),
        );
        if !sending && ui.memory(|m| m.focused().is_none()) {
            edit.request_focus();
        }
        edit.labelled_by(label.id);
        let bytes = self.draft.len();
        ui.small(format!("{bytes} / {MAX_BYTES} UTF-8 bytes"));
        ui.small(format!("Goes out as {}#n in front of the text, so the other side knows who sent it and can confirm it.", crate::mcp::sender_id()));
        ui.add_enabled_ui(!sending, |ui| {
            ui.checkbox(&mut self.backup, "Send a backup copy");
        });
        let estimate = self.mode.send_estimate(bytes, self.backup);
        if let Some(estimate) = estimate {
            show_send_speed(ui, estimate, &self.draft);
            if sending {
                if ui.button("Stop sending").clicked() {
                    self.speaker.stop();
                    self.speaker.log_status(self.mode);
                }
                let whole = if self.playing_seconds > 0.0 { self.playing_seconds } else { estimate.total_seconds };
                ui.add(egui::ProgressBar::new((self.sent_at.elapsed().as_secs_f32() / whole).min(1.0)));
            }
        }
        if !sending && !self.may_send {
            ui.small("Receiving only. Choose Start sending or Start both above to send from here.");
        }
        if !sending {
            let valid = estimate.is_some() && self.may_send;
            if ui
                .add_enabled(valid, egui::Button::new("Send message"))
                .clicked()
                || (valid && shortcut)
            {
                let draft = self.draft.clone();
                if let Err(why) = self.send_text(&draft, false) {
                    self.speaker.status = why;
                }
            }
        }
        self.speaker.details(ui);
    }

    fn listener(&mut self, ui: &mut egui::Ui, shortcut: bool) {
        ui.heading("Listener");
        self.microphone.choose_device(ui, "Microphone");
        let listening = self.microphone.session.is_some() || self.microphone.retry_at.is_some();
        let button = if listening {
            "Stop listening"
        } else {
            "Start listening"
        };
        if ui.add_enabled(!self.awaiting_microphone, egui::Button::new(button)).clicked() || shortcut {
            if listening {
                self.microphone.stop();
                self.microphone.log_status(self.mode);
            } else if !self.awaiting_microphone {
                self.start_listening();
            }
        }
        if self.microphone_refused && ui.button("Open Microphone settings").clicked() {
            crate::microphone::open_settings();
        }
        self.microphone.details(ui);
        ui.small(
            "Hears every preset at once, whichever is selected here. A custom starting \
             frequency is heard only by a listener set to the same one.",
        );
        if let Some(db) = self.receiver.band_peak_dbfs() {
            ui.small(format!("Strongest in-band level since Start listening · {db:.1} dBFS RMS"));
        }
        let (gaps, missing) = self.receiver.input_gaps();
        if gaps > 0 {
            let unit = if gaps == 1 { "gap" } else { "gaps" };
            ui.small(format!(
                "{gaps} microphone {unit} · {} ms of missing audio since Start listening",
                missing.as_millis()
            ));
        }
    }

    fn diagnostics(&self) -> String {
        let (gaps, missing) = self.receiver.input_gaps();
        let describe = |endpoint: &Endpoint| {
            let device = endpoint.last_device.as_deref().unwrap_or("No stream opened");
            format!("{device} · {}", endpoint.status)
        };
        let peak = self.microphone.trace.points().into_iter()
            .map(|p| p[1])
            .reduce(f64::max)
            .map_or_else(|| "no samples".into(), |db| format!("{db:.1} dBFS"));
        let band = self.mode.band().map_or_else(|| "Classic".into(), |band| band.to_string());
        let band_peak = self.receiver.band_peak_dbfs()
            .map_or_else(|| "no measurement".into(), |db| format!("{db:.1} dBFS RMS"));
        let pending = self.microphone.verified_parts
            .map_or_else(|| "none".into(), |(have, total)| format!("{have}/{total}"));
        format!(
            "Mode: {}\nSpeaker: {}\nMicrophone: {}\nRecent mic peak: {}\nTuned band: {band}\nStrongest in-band level since Start listening: {band_peak}\nMic gaps: {} ({} ms)\nPending parts: {}\nReceived messages this session: {}\nSound log: {}",
            mode_label(self.mode), describe(&self.speaker), describe(&self.microphone),
            peak, gaps, missing.as_millis(), pending, self.messages.len(), log::path().display()
        )
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let send = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        let listen = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::L));
        egui::ScrollArea::vertical()
            .id_salt("sound-page")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                // What the sound link is doing here, and the buttons that change it.
                ui.horizontal_wrapped(|ui| {
                    let role = self.role();
                    let (text, color) = match role {
                        LinkRole::Sending => ("SENDING", BLUE),
                        LinkRole::Receiving => ("RECEIVING", GREEN),
                        LinkRole::Both => ("SENDING + RECEIVING", egui::Color32::from_rgb(255, 180, 40)),
                        LinkRole::Stopped => ("STOPPED", egui::Color32::GRAY),
                    };
                    ui.label("Sound link");
                    ui.label(egui::RichText::new(text).strong().color(color));
                    for (label, to) in [
                        ("Start sending", LinkRole::Sending),
                        ("Start receiving", LinkRole::Receiving),
                        ("Start both", LinkRole::Both),
                        ("Stop", LinkRole::Stopped),
                    ] {
                        if ui.add_enabled(role != to, egui::Button::new(label)).clicked() {
                            self.set_role(to);
                        }
                    }
                });
                ui.small("Start both: the microphone listens all the time and the speaker sends when you send. Two laptops can then both talk, but not at the same moment on the same preset: two messages at once drown each other.");
                let can_change = self.speaker.session.is_none()
                    && self.microphone.session.is_none()
                    && self.microphone.retry_at.is_none()
                    && !self.awaiting_microphone;
                let mut selected = self.mode;
                ui.add_enabled_ui(can_change, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Presets");
                        for mode in [SoundMode::Audible, SoundMode::TwoTone, SoundMode::Classic] {
                            ui.selectable_value(&mut selected, mode, mode_label(mode));
                        }
                    });
                    if let Some(mut band) = selected.band() {
                        ui.horizontal_wrapped(|ui| {
                            let label = ui.label("Starting frequency");
                            ui.spacing_mut().slider_width =
                                (ui.available_width() - 235.0).clamp(110.0, 430.0);
                            let mut hz = band.start_hz();
                            let range = TwoToneBand::AUDIBLE.start_hz()
                                ..=TwoToneBand::ULTRASONIC.start_hz();
                            let slider = egui::Slider::new(&mut hz, range)
                                .step_by(TwoToneBand::STEP_HZ)
                                .fixed_decimals(0)
                                .suffix(" Hz")
                                .update_while_editing(false);
                            if ui.add(slider).labelled_by(label.id).changed() {
                                band = TwoToneBand::from_start_hz(hz);
                                selected = SoundMode::from_band(band);
                            }
                            ui.label(format!("Tone band · {band}"));
                        });
                    }
                });
                if !can_change && self.mode.band().is_some() {
                    ui.small("Stop sending and listening to retune.");
                }
                if can_change && selected != self.mode {
                    self.mode = selected;
                    self.receiver = audio::Listener::default();
                    self.microphone.verified_parts = None;
                    self.microphone.stop();
                    self.microphone.last_device = None;
                    self.speaker.last_device = None;
                    self.microphone.trace = Trace::default();
                    self.speaker.trace = Trace::default();
                    self.speaker.status = "Ready to send.".into();
                }
                let mic_plot = if self.mode == SoundMode::Classic {
                    "Microphone · 22 kHz level in dBFS"
                } else {
                    "Microphone input · peak dBFS"
                };
                if ui.available_width() >= 680.0 {
                    ui.columns(2, |cols| {
                        cols[0].push_id("sender", |ui| self.sender(ui, send));
                        cols[1].push_id("listener", |ui| self.listener(ui, listen));
                    });
                    ui.separator();
                    ui.columns(2, |cols| {
                        self.speaker
                            .plot(&mut cols[0], "Speaker output · peak dBFS", BLUE);
                        self.microphone.plot(&mut cols[1], mic_plot, GREEN);
                    });
                } else {
                    ui.push_id("sender", |ui| self.sender(ui, send));
                    self.speaker.plot(ui, "Speaker output · peak dBFS", BLUE);
                    ui.separator();
                    ui.push_id("listener", |ui| self.listener(ui, listen));
                    self.microphone.plot(ui, mic_plot, GREEN);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.heading("Received messages");
                    if ui.small_button("Copy sound diagnostics").clicked() {
                        ui.ctx().copy_text(self.diagnostics());
                    }
                });
                for message in self.messages.iter().rev() {
                    let (tag, _, text) = crate::mcp::sound_parts(message);
                    ui.label(egui::RichText::new(text).size(19.0));
                    if let Some(tag) = tag {
                        ui.small(if crate::mcp::sound_is_ours(tag) { format!("{tag} · our own, heard back") } else { format!("from {tag}") });
                    }
                    ui.separator();
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_with_an_id_is_listed_once_and_acknowledged_each_time() {
        let _mailbox = crate::mcp::tests::fresh(); // it writes to the shared mailbox
        let mut panel = Panel::new();
        let now = Instant::now();
        assert!(!panel.peer_confirms); // nothing is sent twice until another machine shows it confirms
        // From the other laptop: listed, and an acknowledgement owed after its backup copy.
        assert_eq!(panel.heard("ZED9#4 Hi".into(), now).as_deref(), Some("ZED9#4 Hi"));
        assert_eq!(panel.acks.len(), 1);
        assert!(panel.acks[0].0 == "ZED9#4" && panel.acks[0].2 > now + Duration::from_secs(2));
        // The same words again are another message, by its ID.
        assert_eq!(panel.heard("ZED9#5 Hi".into(), now).as_deref(), Some("ZED9#5 Hi"));
        assert_eq!(panel.acks.len(), 2);
        // Sent again, because our acknowledgement was not heard: not listed twice, acknowledged again.
        panel.acks.clear();
        assert_eq!(panel.heard("ZED9#4 Hi".into(), now), None);
        assert_eq!(panel.acks.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(), ["ZED9#4"]);
        // A single copy is acknowledged at once.
        panel.acks.clear();
        assert!(panel.heard("ZED9#6- quick".into(), now).is_some());
        assert!(panel.acks[0].2 <= now + Duration::from_secs(1));
        // A machine that only receives cannot acknowledge.
        panel.acks.clear();
        panel.may_send = false;
        assert!(panel.heard("ZED9#7 Hi".into(), now).is_some());
        assert!(panel.acks.is_empty());
        panel.may_send = true;
        // Without an ID: listed every time, nothing to acknowledge.
        assert!(panel.heard("old sender".into(), now).is_some() && panel.heard("old sender".into(), now).is_some());
        assert!(panel.acks.is_empty());
        // An acknowledgement of our own message confirms it and ends the waiting; it is not a message.
        let (tag, wire) = crate::mcp::sound_wire("from us", true);
        crate::mcp::sent_sound("from us", false, &tag, true);
        panel.unconfirmed.push(Unconfirmed { tag: tag.clone(), wire: wire.clone(), tries: 1, deadline: now + Duration::from_secs(30) });
        // Our own speaker heard by our own microphone: listed once, never acknowledged.
        assert_eq!(panel.heard(wire.clone(), now), Some(wire.clone()));
        assert_eq!(panel.heard(wire.clone(), now), None);
        assert!(panel.acks.is_empty() && panel.unconfirmed.len() == 1);
        assert_eq!(panel.heard(format!("ACK {tag}"), now), None);
        assert!(panel.unconfirmed.is_empty());
        // Somebody else's acknowledgement, such as our own heard back, is nothing to us.
        assert_eq!(panel.heard("ACK ZED9#4".into(), now), None);
        assert!(panel.peer_confirms);
        // A role that cannot hear a confirmation stops waiting for one.
        panel.unconfirmed.push(Unconfirmed { tag: "X#1".into(), wire: "X#1 x".into(), tries: 1, deadline: now });
        panel.set_role(LinkRole::Sending);
        assert!(panel.unconfirmed.is_empty());
    }

    #[test]
    fn frequency_slider_retunes_between_runs_and_reports_the_selected_band() {
        let ctx = egui::Context::default();
        let mut panel = Panel::new();
        let render = |panel: &mut Panel, events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| panel.show(ui))
        };
        let _ = render(&mut panel, vec![]);
        let frame = render(&mut panel, vec![]);
        let label = frame
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Starting frequency" => {
                    Some(t.visual_bounding_rect())
                }
                _ => None,
            })
            .expect("visible frequency control");
        let click = |panel: &mut Panel, distance| {
            let pos = label.right_center() + egui::vec2(distance, 0.0);
            for pressed in [true, false] {
                let _ = render(
                    panel,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        click(&mut panel, 80.0);
        let SoundMode::Tuned(selected) = panel.mode else {
            panic!("slider did not retune");
        };
        assert!(
            panel
                .diagnostics()
                .contains(&format!("Tuned band: {selected}"))
        );
        panel.microphone.retry_at = Some(Instant::now() + Duration::from_secs(60));
        click(&mut panel, 40.0);
        assert_eq!(panel.mode.band(), Some(selected));
    }

    #[test]
    fn sender_displays_the_speed_for_the_current_draft_and_backup_setting() {
        let ctx = egui::Context::default();
        let mut panel = Panel::new();
        let long = "é".repeat(MAX_BYTES / 2);
        let too_long = format!("{long}!");
        let single_grapheme = format!("a{}", "\u{301}".repeat(119));
        for (mode, text, backup, characters) in [
            (SoundMode::Audible, "HELLO", true, Some(5)),
            (SoundMode::TwoTone, "HELLO", true, Some(5)),
            (SoundMode::TwoTone, "HELLO", false, Some(5)),
            (SoundMode::Classic, "HELLO", true, Some(5)),
            (SoundMode::Classic, "HELLO", false, Some(5)),
            (SoundMode::TwoTone, "Cafe\u{301} 👩‍🚀", false, Some(6)),
            (SoundMode::Classic, long.as_str(), true, Some(120)),
            (SoundMode::Classic, &single_grapheme, true, Some(1)),
            (SoundMode::Classic, &too_long, true, None),
            (SoundMode::TwoTone, "", false, None),
        ] {
            panel.mode = mode;
            panel.draft = text.into();
            panel.backup = backup;
            let frame = ctx.run_ui(Default::default(), |ui| panel.sender(ui, false));
            let labels: Vec<_> = frame
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(label) => Some(label.galley.text()),
                    _ => None,
                })
                .collect();
            let speed = labels
                .iter()
                .find_map(|label| label.strip_suffix(" characters/s"));
            let Some(count) = characters else {
                assert!(speed.is_none());
                continue;
            };
            let shown: f32 = speed.unwrap().strip_prefix("≈ ").unwrap().parse().unwrap();
            let expected = count as f32 / mode.send_seconds(text.len(), backup);
            assert!(
                (shown - expected).abs() <= 0.005_f32.min(expected * 0.05),
                "{text:?}, backup={backup}, {shown}"
            );
            let noun = if count == 1 {
                "character"
            } else {
                "characters"
            };
            let detail = labels
                .iter()
                .find(|label| label.starts_with(&format!("{count} {noun} in ")))
                .unwrap();
            if backup {
                // The parity tail comes after the ordinary backup.
                let copies_mode = if mode == SoundMode::Audible { SoundMode::TwoTone } else { mode };
                let at = airtime(copies_mode.send_seconds(text.len(), true) / 2.0);
                assert!(detail.ends_with(&format!("backup starts at {at}")));
            } else {
                assert!(!detail.contains("backup"));
            }
        }
    }

    #[test]
    #[ignore = "plays a two-tone message through physical speakers and microphone"]
    fn fast_sound_panel_delivers_one_verified_receipt_with_backup_and_without() {
        check_panel_delivery(SoundMode::TwoTone);
    }

    #[test]
    #[ignore = "plays audible packets through physical speakers and microphone"]
    fn audible_sound_panel_receives_and_logs_the_link() {
        check_panel_delivery(SoundMode::Audible);
        let saved = std::fs::read_to_string(log::path()).unwrap();
        for detail in [
            "Audible two-tone", " Hz", "interval_band_peak_dbfs=",
            "backup=true", "Message verified", "Backup verified",
        ] {
            assert!(saved.contains(detail), "field log missing {detail}");
        }
        assert!(!saved.contains("Café 22"));
    }

    fn check_panel_delivery(mode: SoundMode) {
        let mut panel = Panel::new();
        panel.mode = mode;
        assert!(panel.backup);
        let ctx = egui::Context::default();
        let mut listen = true;
        let _ = ctx.run_ui(Default::default(), |ui| {
            panel.listener(ui, std::mem::take(&mut listen));
        });
        let deadline = Instant::now() + Duration::from_secs(8);
        while !panel.microphone.status.starts_with("Ready.") {
            panel.poll();
            assert!(Instant::now() < deadline, "{}", panel.microphone.status);
            std::thread::sleep(Duration::from_millis(20));
        }
        for (backup, text, expected_status) in [
            (true, "Café 22", "Backup verified"),
            (false, "Solo 22", "Message verified"),
        ] {
            panel.draft = text.into();
            panel.backup = backup;
            let mut send = true;
            let _ = ctx.run_ui(Default::default(), |ui| {
                panel.sender(ui, std::mem::take(&mut send));
            });
            for endpoint in [&panel.speaker, &panel.microphone] {
                let session = endpoint.session.as_ref().expect(&endpoint.status);
                eprintln!("{} at {} Hz", session.device, session.rate);
            }
            let deadline = Instant::now()
                + Duration::from_secs_f32(panel.mode.send_seconds(text.len(), backup) + 5.0);
            while panel.speaker.session.is_some()
                || !panel.microphone.status.starts_with(expected_status)
            {
                panel.poll();
                assert!(
                    Instant::now() < deadline,
                    "{} · {} · {:?}",
                    panel.speaker.status,
                    panel.microphone.status,
                    panel.messages
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(panel.speaker.status.starts_with("Playback finished"));
            eprintln!("{} · {:?}", panel.microphone.status, panel.messages);
        }
        let texts: Vec<&str> = panel.messages.iter().map(|m| crate::mcp::sound_parts(m).2).collect();
        assert_eq!(texts, ["Café 22", "Solo 22"]);
    }

    #[test]
    fn device_recovery_has_bounded_delays_and_can_be_stopped() {
        let mut mic = Endpoint::new(Role::Listener);
        for delay in [1, 2, 4] {
            let start = Instant::now();
            assert!(!mic.start(Err("Device unavailable.".into()), SoundMode::Audible));
            mic.reconnect();
            assert!(mic.retry_at.unwrap() >= start + Duration::from_secs(delay));
            assert!(mic.retry_at.unwrap() <= Instant::now() + Duration::from_secs(delay));
        }
        assert!(!mic.start(Err("Device unavailable.".into()), SoundMode::Audible));
        mic.reconnect();
        assert!(mic.retry_at.is_none());
        mic.stop();
        mic.reconnect();
        assert_eq!(mic.retries, 1);
        mic.stop();
        assert!(mic.retry_at.is_none());
        assert_eq!(mic.retries, 0);
    }
}
