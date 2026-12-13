use crate::{
    audio::{self, Event, Session},
    protocol::{MAX_BYTES, Report, seconds},
};
use eframe::egui::{self, Color32, RichText};
use egui_plot::{Line, Plot};
use std::time::{Duration, Instant};

#[derive(Copy, Clone, PartialEq)]
pub enum Role {
    Sender,
    Listener,
}

struct App {
    role: Role,
    devices: Vec<(cpal::DeviceId, String)>,
    selected: Option<cpal::DeviceId>,
    session: Option<Session>,
    text: String,
    messages: Vec<String>,
    trace: audio::Trace,
    status: String,
    started: Instant,
    duration: f32,
}

impl App {
    fn new(role: Role) -> Self {
        Self {
            role,
            devices: audio::devices(role),
            selected: None,
            session: None,
            text: String::new(),
            messages: Vec::new(),
            trace: audio::Trace::default(),
            status: match role {
                Role::Sender => "Start the listener on the other laptop first.",
                Role::Listener => "Microphone off.",
            }
            .into(),
            started: Instant::now(),
            duration: 0.0,
        }
    }

    fn start(&mut self) {
        match audio::start(self.role, self.selected.as_ref(), &self.text) {
            Ok(s) => {
                self.status = match self.role {
                    Role::Sender => "Sending through the speakers…",
                    Role::Listener => "Measuring background. Wait before sending…",
                }
                .into();
                self.duration = seconds(self.text.len());
                self.started = Instant::now();
                self.trace = s.trace.clone();
                self.session = Some(s);
            }
            Err(e) => self.status = e,
        }
    }

    fn poll(&mut self) {
        while let Some(event) = self.session.as_ref().and_then(|s| s.events.try_recv().ok()) {
            match event {
                Event::Heard(Report::Ready) => {
                    self.status = "Ready. Send from the other laptop.".into()
                }
                Event::Heard(Report::Receiving(n)) => {
                    self.status = format!("Receiving {n} message bytes…")
                }
                Event::Heard(Report::Damaged) => {
                    self.status = "Incomplete message. Listening for the next one.".into()
                }
                Event::Heard(Report::Message(text)) => {
                    self.messages.push(text);
                    self.status = "Message verified. Listening for the next one.".into();
                }
                Event::InputGap => {
                    self.status = "Microphone skipped samples. Listening for a new message.".into()
                }
                Event::Finished => {
                    self.session = None;
                    self.status = "Finished sending. Check the listener.".into();
                }
                Event::Error(e) => {
                    self.session = None;
                    self.status = format!("Audio stopped. {e}");
                }
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        let activate = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        let sending = self.role == Role::Sender;
        let running = self.session.is_some();
        if running {
            ui.ctx().request_repaint_after(Duration::from_millis(80));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).inner_margin(20))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                ui.horizontal(|ui| {
                    ui.heading(if sending {
                        "Sound sender"
                    } else {
                        "Sound listener"
                    });
                    ui.label(
                        RichText::new("22 kHz")
                            .monospace()
                            .color(Color32::from_rgb(37, 147, 130)),
                    );
                });
                ui.separator();
                let device_label = if sending { "Speaker" } else { "Microphone" };
                ui.horizontal_wrapped(|ui| {
                    ui.label(device_label);
                    let name = self
                        .devices
                        .iter()
                        .find(|(id, _)| Some(id) == self.selected.as_ref())
                        .map(|(_, name)| name.as_str())
                        .unwrap_or("System default")
                        .to_owned();
                    ui.add_enabled_ui(!running, |ui| {
                        egui::ComboBox::from_id_salt("device")
                            .selected_text(name)
                            .width(250.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.selected, None, "System default");
                                for (id, name) in &self.devices {
                                    ui.selectable_value(&mut self.selected, Some(id.clone()), name);
                                }
                            });
                        if ui.small_button("Refresh").clicked() {
                            self.devices = audio::devices(self.role);
                        }
                    });
                });
                if sending {
                    let label = ui.label("Message");
                    let entry = ui.add_enabled(
                        !running,
                        egui::TextEdit::multiline(&mut self.text)
                            .desired_rows(4)
                            .desired_width(f32::INFINITY)
                            .hint_text("Type a message"),
                    );
                    if !running && ui.memory(|m| m.focused().is_none()) {
                        entry.request_focus();
                    }
                    entry.labelled_by(label.id);
                    let size = self.text.len();
                    let mut detail = format!("{size} / {MAX_BYTES} UTF-8 bytes");
                    if size > 0 {
                        detail.push_str(&format!("   ·   {:.0} seconds", seconds(size)));
                    }
                    ui.small(detail);
                }
                let button = if running {
                    "Stop"
                } else if sending {
                    "Send"
                } else {
                    "Start listening"
                };
                let enabled = running || !sending || (1..=MAX_BYTES).contains(&self.text.len());
                let clicked = ui
                    .add_enabled(
                        enabled,
                        egui::Button::new(button).min_size(egui::vec2(112.0, 32.0)),
                    )
                    .clicked();
                if clicked || (enabled && activate) {
                    if running {
                        self.session = None;
                        self.status = "Stopped.".into();
                    } else {
                        self.start();
                    }
                }
                ui.label(&self.status);
                if let Some(s) = &self.session {
                    ui.small(format!("{} · {} Hz", s.device, s.rate));
                    if sending {
                        ui.add(egui::ProgressBar::new(
                            (self.started.elapsed().as_secs_f32() / self.duration).min(1.0),
                        ));
                    }
                }
                let (caption, color) = if sending {
                    (
                        "Speaker output · peak dBFS",
                        Color32::from_rgb(90, 160, 255),
                    )
                } else {
                    (
                        "Microphone · 22 kHz level in dBFS",
                        Color32::from_rgb(18, 199, 156),
                    )
                };
                ui.label(caption);
                Plot::new("sound-level")
                    .height(108.0)
                    .allow_scroll(false)
                    .allow_drag(false)
                    .allow_zoom(false)
                    .include_x(-5.0)
                    .include_x(0.0)
                    .include_y(-140.0)
                    .include_y(0.0)
                    .show(ui, |p| {
                        p.line(
                            Line::new(caption, self.trace.points())
                                .color(color)
                                .width(2.0),
                        );
                    });
                if !sending {
                    ui.separator();
                    ui.strong("Received messages");
                    egui::ScrollArea::vertical()
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for message in &self.messages {
                                ui.label(egui::RichText::new(message).size(19.0));
                                ui.separator();
                            }
                        });
                }
            });
    }
}

pub fn run(role: Role) -> eframe::Result {
    let title = if role == Role::Sender {
        "22 kHz Sound Sender"
    } else {
        "22 kHz Sound Listener"
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([560.0, 530.0])
            .with_min_inner_size([430.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        title,
        options,
        Box::new(move |cc| {
            cc.egui_ctx.enable_accesskit();
            Ok(Box::new(App::new(role)))
        }),
    )
}
