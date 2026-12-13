use std::sync::mpsc::{self, Receiver, Sender};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use crate::{
    Role,
    meter::Meter,
    protocol::{Report, Transmission},
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, DeviceId, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};

// Five seconds of levels. The audio thread skips a display sample if the UI
// is reading the plot. Decoding always receives the complete input stream.
#[derive(Clone)]
pub struct Trace(Arc<Mutex<VecDeque<f32>>>);
impl Default for Trace {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(VecDeque::with_capacity(250))))
    }
}
impl Trace {
    fn push(&self, db: f32) {
        if let Ok(mut q) = self.0.try_lock() {
            if q.len() == 250 {
                q.pop_front();
            }
            q.push_back(db.max(-140.0));
        }
    }
    pub fn points(&self) -> Vec<[f64; 2]> {
        let q = self.0.lock().unwrap();
        q.iter()
            .enumerate()
            .map(|(i, v)| [((i + 1) as f64 - q.len() as f64) * 0.02, f64::from(*v)])
            .collect()
    }
}

pub enum Event {
    Heard(Report),
    Finished,
    InputGap,
    Error(String),
}

pub struct Session {
    _stream: Stream,
    pub events: Receiver<Event>,
    pub trace: Trace,
    pub rate: u32,
    pub device: String,
}

pub fn devices(role: Role) -> Vec<(DeviceId, String)> {
    let host = cpal::default_host();
    let devices: Vec<_> = match role {
        Role::Sender => host.output_devices().map(|v| v.collect()),
        Role::Listener => host.input_devices().map(|v| v.collect()),
    }
    .unwrap_or_default();
    devices
        .into_iter()
        .filter_map(|d| Some((d.id().ok()?, d.description().ok()?.name().to_owned())))
        .collect()
}

fn supported(format: SampleFormat) -> bool {
    matches!(
        format,
        SampleFormat::F32
            | SampleFormat::F64
            | SampleFormat::I16
            | SampleFormat::I24
            | SampleFormat::I32
            | SampleFormat::U16
    )
}

fn config(device: &Device, role: Role) -> Result<cpal::SupportedStreamConfig, String> {
    let default = match role {
        Role::Listener => device.default_input_config(),
        Role::Sender => device.default_output_config(),
    };
    if let Ok(c) = default
        && c.sample_rate() >= 48_000
        && supported(c.sample_format())
    {
        return Ok(c);
    }
    let ranges: Vec<_> = match role {
        Role::Sender => device.supported_output_configs().map(|v| v.collect()),
        Role::Listener => device.supported_input_configs().map(|v| v.collect()),
    }
    .map_err(|e| e.to_string())?;
    ranges
        .into_iter()
        .filter(|r| supported(r.sample_format()))
        .filter_map(|r| {
            let rate = r.min_sample_rate().max(48_000);
            r.try_with_sample_rate(rate)
        })
        .min_by_key(|c| (c.sample_rate(), c.channels()))
        .ok_or_else(|| "Select an audio device that supports 48 kHz or higher.".to_owned())
}

pub fn start(role: Role, selected: Option<&DeviceId>, text: &str) -> Result<Session, String> {
    let host = cpal::default_host();
    let device = match selected {
        Some(id) => host.device_by_id(id),
        None => match role {
            Role::Listener => host.default_input_device(),
            Role::Sender => host.default_output_device(),
        },
    }
    .ok_or_else(|| "Audio device unavailable. Select another device and try again.".to_owned())?;
    let cfg = config(&device, role)?;
    let (tx, events) = mpsc::channel();
    let trace = Trace::default();
    let stream = match cfg.sample_format() {
        SampleFormat::F32 => open::<f32>,
        SampleFormat::F64 => open::<f64>,
        SampleFormat::I16 => open::<i16>,
        SampleFormat::I24 => open::<cpal::I24>,
        SampleFormat::I32 => open::<i32>,
        SampleFormat::U16 => open::<u16>,
        other => return Err(format!("Unsupported sample format {other}")),
    }(&device, cfg.config(), tx, role, text, trace.clone())?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Session {
        _stream: stream,
        events,
        trace,
        rate: cfg.sample_rate(),
        device: device
            .description()
            .map(|d| d.name().to_owned())
            .unwrap_or_else(|_| "Audio device".into()),
    })
}

fn open<T>(
    device: &Device,
    cfg: StreamConfig,
    tx: Sender<Event>,
    role: Role,
    text: &str,
    trace: Trace,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
    f32: FromSample<T>,
{
    let channels = cfg.channels as usize;
    let input_gap = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signal_gap = Arc::clone(&input_gap);
    let errors = tx.clone();
    let on_error = move |e: cpal::Error| {
        if role == Role::Listener && e.kind() == cpal::ErrorKind::Xrun {
            signal_gap.store(true, std::sync::atomic::Ordering::Relaxed);
        } else if e.kind() != cpal::ErrorKind::RealtimeDenied {
            let _ = errors.send(Event::Error(e.to_string()));
        }
    };
    match role {
        Role::Listener => {
            let mut meter = Meter::new(cfg.sample_rate);
            device.build_input_stream(
                cfg,
                move |data: &[T], _| {
                    if input_gap.swap(false, std::sync::atomic::Ordering::Relaxed) {
                        meter.discontinuity();
                        let _ = tx.send(Event::InputGap);
                    }
                    for frame in data.chunks_exact(channels) {
                        if let Some(r) = meter.sample(frame[0].to_sample::<f32>()) {
                            let _ = tx.send(Event::Heard(r));
                        }
                        if let Some(db) = meter.completed_level() {
                            trace.push(db);
                        }
                    }
                },
                on_error,
                None,
            )
        }
        Role::Sender => {
            let mut signal = Transmission::new(text, cfg.sample_rate)?;
            let mut finished = false;
            let window = (cfg.sample_rate as f32 * 0.02).round() as usize;
            let mut peak = 0.0_f32;
            let mut count = 0;
            device.build_output_stream(
                cfg,
                move |data: &mut [T], _| {
                    for frame in data.chunks_exact_mut(channels) {
                        let sample = signal.next_sample().unwrap_or_else(|| {
                            if !finished {
                                finished = true;
                                let _ = tx.send(Event::Finished);
                            }
                            0.0
                        });
                        frame.fill(T::from_sample(sample));
                        peak = peak.max(sample.abs());
                        count += 1;
                        if count == window {
                            trace.push(20.0 * peak.max(1e-7).log10());
                            count = 0;
                            peak = 0.0;
                        }
                    }
                },
                on_error,
                None,
            )
        }
    }
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    // Explicit opt-in. This check opens the selected system audio devices and plays a packet.
    #[test]
    #[ignore = "requires physical speakers and a microphone that pass 22 kHz"]
    fn speaker_to_microphone() {
        let rx = start(Role::Listener, None, "").unwrap();
        let mut calibrated = false;
        let deadline = Instant::now() + Duration::from_secs(8);
        while !calibrated {
            let event = rx
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            calibrated = matches!(event, Event::Heard(Report::Ready));
        }
        for message in ["Rust 22", "interrupted", "Café"] {
            let tx = start(Role::Sender, None, message).unwrap();
            eprintln!(
                "{} -> {} · {} / {} Hz",
                tx.device, rx.device, tx.rate, rx.rate
            );
            let deadline = Instant::now()
                + Duration::from_secs_f32(crate::protocol::seconds(message.len()) + 3.0);
            let mut tx = Some(tx);
            loop {
                let event = rx
                    .events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .expect("microphone timed out");
                if let Event::Heard(report) = event {
                    eprintln!("microphone: {report:?}");
                    match report {
                        Report::Receiving(_) if message == "interrupted" => {
                            tx.take();
                        }
                        Report::Damaged if message == "interrupted" => break,
                        Report::Message(s) => {
                            assert_ne!(message, "interrupted");
                            assert_eq!(s, message);
                            break;
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}
