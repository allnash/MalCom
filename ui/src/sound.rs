//! Acoustic text controls embedded in the MalCom Scope window.
use crate::{BLUE, GREEN};
use eframe::egui;
use egui_plot::{Line, Plot};
use malcom_sound::{
    self as audio, DeviceId, Event, MAX_BYTES, Report, Role, Session, SoundMode, Trace,
};
use std::time::{Duration, Instant};

fn airtime(seconds: f32) -> String {
    let s = seconds.round() as u32;
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min {:02} s", s / 60, s % 60)
    }
}

struct Endpoint {
    role: Role,
    devices: Vec<(DeviceId, String)>,
    selected: Option<DeviceId>,
    session: Option<Session>,
    status: String,
    trace: Trace,
    verified_parts: Option<(usize, usize)>,
    retries: u8,
    retry_at: Option<Instant>,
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
            verified_parts: None,
            retries: 0,
            retry_at: None,
        }
    }

    fn start(&mut self, stream: Result<Session, String>) -> bool {
        match stream {
            Ok(session) => {
                self.trace = session.trace.clone();
                self.session = Some(session);
                self.status = if self.role == Role::Listener {
                    "Opening microphone. Wait for Ready before sending."
                } else {
                    "Sending through the speakers…"
                }
                .into();
                true
            }
            Err(e) => {
                self.status = e;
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
                    self.status = match mode {
                        SoundMode::Classic => "Ready. Listening at 22 kHz.",
                        SoundMode::TwoTone => "Ready. Listening for fast two-tone.",
                    }
                    .into();
                }
                Event::Heard(Report::Receiving(n)) => {
                    self.status = format!("Receiving a {n}-byte frame…")
                }
                Event::Heard(Report::Message(text)) => {
                    self.verified_parts = None;
                    messages.push(text);
                    self.status = "Message verified. Listening for the next one.".into();
                }
                Event::Heard(Report::Backup(text)) => {
                    self.verified_parts = None;
                    messages.push(text);
                    self.status = "Message verified from the backup copy.".into();
                }
                Event::Heard(Report::DuplicateBackup) => {
                    self.status = "Backup verified. Message already received.".into()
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
        }
    }
}

pub struct Panel {
    speaker: Endpoint,
    microphone: Endpoint,
    draft: String,
    messages: Vec<String>,
    sent_at: Instant,
    backup: bool,
    mode: SoundMode,
    receiver: audio::Listener,
}

impl Panel {
    pub fn new() -> Self {
        Self {
            speaker: Endpoint::new(Role::Sender),
            microphone: Endpoint::new(Role::Listener),
            draft: String::new(),
            messages: Vec::new(),
            sent_at: Instant::now(),
            backup: true,
            mode: if std::env::args().any(|arg| arg == "--two-tone") {
                SoundMode::TwoTone
            } else {
                SoundMode::Classic
            },
            receiver: audio::Listener::default(),
        }
    }

    pub fn poll(&mut self) {
        self.speaker.poll(&mut self.messages, self.mode);
        self.microphone.poll(&mut self.messages, self.mode);
        if self
            .microphone
            .retry_at
            .is_some_and(|at| Instant::now() >= at)
        {
            self.microphone.retry_at = None;
            let stream = self
                .receiver
                .start_in_mode(self.microphone.selected.as_ref(), self.mode);
            if !self.microphone.start(stream) {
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
        ui.add_enabled_ui(!sending, |ui| {
            ui.checkbox(&mut self.backup, "Send a backup copy");
        });
        let duration = self.mode.send_seconds(bytes, self.backup);
        if bytes == 0 {
            ui.small(format!("Up to {MAX_BYTES} UTF-8 bytes"));
        } else {
            let estimate = if self.backup {
                format!(
                    "{} per pass · {} total",
                    airtime(duration / 2.0),
                    airtime(duration)
                )
            } else {
                airtime(duration)
            };
            ui.small(format!("{bytes} / {MAX_BYTES} bytes  ·  {estimate}"));
        }
        if sending {
            if ui.button("Stop sending").clicked() {
                self.speaker.stop();
            }
            ui.add(egui::ProgressBar::new(
                (self.sent_at.elapsed().as_secs_f32() / duration).min(1.0),
            ));
        } else {
            let valid = (1..=MAX_BYTES).contains(&bytes);
            if ui
                .add_enabled(valid, egui::Button::new("Send message"))
                .clicked()
                || (valid && shortcut)
            {
                let stream = audio::send_in_mode(
                    self.speaker.selected.as_ref(),
                    &self.draft,
                    self.backup,
                    self.mode,
                );
                self.speaker.start(stream);
                self.sent_at = Instant::now();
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
        if ui.button(button).clicked() || shortcut {
            if listening {
                self.microphone.stop();
            } else {
                self.microphone.retries = 0;
                let stream = self
                    .receiver
                    .start_in_mode(self.microphone.selected.as_ref(), self.mode);
                self.microphone.start(stream);
            }
        }
        self.microphone.details(ui);
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let send = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        let listen = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::L));
        egui::ScrollArea::vertical()
            .id_salt("sound-page")
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let can_change = self.speaker.session.is_none()
                    && self.microphone.session.is_none()
                    && self.microphone.retry_at.is_none();
                let previous = self.mode;
                ui.horizontal_wrapped(|ui| {
                    ui.label("Sound mode");
                    ui.add_enabled_ui(can_change, |ui| {
                        ui.selectable_value(&mut self.mode, SoundMode::Classic, "Classic");
                        ui.selectable_value(&mut self.mode, SoundMode::TwoTone, "Fast two-tone");
                    })
                    .response
                    .on_disabled_hover_text("Stop sending and listening to change mode.");
                });
                if self.mode != previous {
                    self.receiver = audio::Listener::default();
                    self.microphone.verified_parts = None;
                    self.microphone.stop();
                    self.speaker.status = "Ready to send.".into();
                }
                let mic_plot = match self.mode {
                    SoundMode::Classic => "Microphone · 22 kHz level in dBFS",
                    SoundMode::TwoTone => "Microphone input · peak dBFS",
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
                ui.heading("Received messages");
                for message in self.messages.iter().rev() {
                    ui.label(egui::RichText::new(message).size(19.0));
                    ui.separator();
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "plays a two-tone message through physical speakers and microphone"]
    fn fast_sound_panel_delivers_one_verified_receipt_with_backup() {
        let mut panel = Panel::new();
        panel.mode = SoundMode::TwoTone;
        panel.draft = "Café 22".into();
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
        let mut send = true;
        let _ = ctx.run_ui(Default::default(), |ui| {
            panel.sender(ui, std::mem::take(&mut send));
        });
        for endpoint in [&panel.speaker, &panel.microphone] {
            let session = endpoint.session.as_ref().expect(&endpoint.status);
            eprintln!("{} at {} Hz", session.device, session.rate);
        }
        let deadline = Instant::now()
            + Duration::from_secs_f32(panel.mode.send_seconds(panel.draft.len(), true) + 5.0);
        while panel.speaker.session.is_some()
            || !panel.microphone.status.starts_with("Backup verified")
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
        assert_eq!(panel.messages, [panel.draft]);
        eprintln!("{} · {:?}", panel.microphone.status, panel.messages);
    }

    #[test]
    fn device_recovery_has_bounded_delays_and_can_be_stopped() {
        let mut mic = Endpoint::new(Role::Listener);
        for delay in [1, 2, 4] {
            let start = Instant::now();
            assert!(!mic.start(Err("Device unavailable.".into())));
            mic.reconnect();
            assert!(mic.retry_at.unwrap() >= start + Duration::from_secs(delay));
            assert!(mic.retry_at.unwrap() <= Instant::now() + Duration::from_secs(delay));
        }
        assert!(!mic.start(Err("Device unavailable.".into())));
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
