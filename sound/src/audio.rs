use std::sync::mpsc::{self, Receiver, Sender};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use crate::{
    Role, SoundMode,
    capture::{Capture, Listener},
    protocol::{Report, Transmission},
    two_tone,
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    Device, DeviceId, FromSample, OutputStreamTimestamp, SampleFormat, SizedSample, Stream,
    StreamConfig,
};

// Five seconds of levels. A busy plot skips one display point without
// blocking playback or microphone decoding.
#[derive(Clone)]
pub struct Trace(Arc<Mutex<VecDeque<f32>>>);
impl Default for Trace {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(VecDeque::with_capacity(250))))
    }
}
impl Trace {
    pub(crate) fn push(&self, db: f32) {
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
    OutputGap,
    RestartInput(String),
    BackupStarted,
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

fn config(
    device: &Device,
    role: Role,
    mode: SoundMode,
) -> Result<cpal::SupportedStreamConfig, String> {
    let min_rate = mode.band().map_or(48_000, two_tone::Band::min_rate);
    let max_rate = if mode == SoundMode::Classic {
        u32::MAX
    } else {
        96_000
    };
    let default = match role {
        Role::Listener => device.default_input_config(),
        Role::Sender => device.default_output_config(),
    }
    .ok()
    .filter(|c| (min_rate..=max_rate).contains(&c.sample_rate()) && supported(c.sample_format()));
    if let Some(c) = &default
        && (mode == SoundMode::Classic || c.sample_rate() == 48_000)
    {
        return Ok(c.clone());
    }
    let ranges = match role {
        Role::Sender => device
            .supported_output_configs()
            .map(|r| r.collect::<Vec<_>>()),
        Role::Listener => device.supported_input_configs().map(|r| r.collect()),
    };
    let ranges = match ranges {
        Ok(ranges) => ranges,
        Err(e) => return default.ok_or_else(|| e.to_string()),
    };
    // Prefer the same 48 kHz stream at every slider setting, including both
    // presets. Keep devices with a usable fixed rate when 48 kHz is unavailable.
    ranges
        .into_iter()
        .filter(|r| supported(r.sample_format()))
        .filter_map(|r| {
            let low = r.min_sample_rate().max(min_rate);
            let high = r.max_sample_rate().min(max_rate);
            (low <= high).then(|| r.with_sample_rate(48_000u32.clamp(low, high)))
        })
        .min_by_key(|c| (c.sample_rate().abs_diff(48_000), c.channels()))
        .or(default)
        .ok_or_else(|| match mode.band() {
            None => "Select an audio device that supports 48 kHz or higher.".to_owned(),
            Some(band) => format!("The {band} band needs a {min_rate}–96000 Hz audio stream. Select another device or lower the starting frequency."),
        })
}

pub fn start(role: Role, selected: Option<&DeviceId>, text: &str) -> Result<Session, String> {
    match role {
        Role::Sender => send(selected, text, false),
        Role::Listener => Listener::default().start(selected),
    }
}

pub fn send(selected: Option<&DeviceId>, text: &str, backup: bool) -> Result<Session, String> {
    send_in_mode(selected, text, backup, SoundMode::Classic)
}

pub fn send_in_mode(
    selected: Option<&DeviceId>,
    text: &str,
    backup: bool,
    mode: SoundMode,
) -> Result<Session, String> {
    start_stream(selected, Task::Send { text, backup }, mode)
}

impl Listener {
    pub fn start(&self, selected: Option<&DeviceId>) -> Result<Session, String> {
        self.start_in_mode(selected, SoundMode::Classic)
    }

    pub fn start_in_mode(
        &self,
        selected: Option<&DeviceId>,
        mode: SoundMode,
    ) -> Result<Session, String> {
        start_stream(selected, Task::Listen(self.clone()), mode)
    }
}

enum Task<'a> {
    Send { text: &'a str, backup: bool },
    Listen(Listener),
}

fn start_stream(
    selected: Option<&DeviceId>,
    task: Task<'_>,
    mode: SoundMode,
) -> Result<Session, String> {
    let role = match task {
        Task::Listen(_) => Role::Listener,
        Task::Send { .. } => Role::Sender,
    };
    let host = cpal::default_host();
    let device = match selected {
        Some(id) => host.device_by_id(id),
        None => match role {
            Role::Listener => host.default_input_device(),
            Role::Sender => host.default_output_device(),
        },
    }
    .ok_or_else(|| "Audio device unavailable. Select another device and try again.".to_owned())?;
    let cfg = config(&device, role, mode)?;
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
    }(&device, cfg.config(), tx, task, trace.clone(), mode)?;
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
    task: Task<'_>,
    trace: Trace,
    mode: SoundMode,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32> + 'static,
    f32: FromSample<T>,
{
    let channels = cfg.channels as usize;
    let listening = matches!(task, Task::Listen(_));
    let input_gap = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signal_gap = Arc::clone(&input_gap);
    let errors = tx.clone();
    let on_error = move |e: cpal::Error| {
        use cpal::ErrorKind::*;
        match e.kind() {
            Xrun => signal_gap.store(true, std::sync::atomic::Ordering::Relaxed),
            RealtimeDenied => {}
            DeviceChanged | DeviceNotAvailable | StreamInvalidated | DeviceBusy if listening => {
                let _ = errors.send(Event::RestartInput(e.to_string()));
            }
            _ => {
                let _ = errors.send(Event::Error(e.to_string()));
            }
        }
    };
    match task {
        Task::Listen(listener) => {
            let mut capture = Capture::new(cfg.sample_rate, listener, tx, trace, mode)?;
            device.build_input_stream(
                cfg,
                move |data: &[T], info| {
                    let overload = input_gap.swap(false, std::sync::atomic::Ordering::Relaxed);
                    capture.input(
                        info.timestamp().capture,
                        overload,
                        data.chunks_exact(channels)
                            .map(|frame| frame[0].to_sample::<f32>()),
                    );
                },
                on_error,
                None,
            )
        }
        Task::Send { text, backup } => {
            let (signal, backup_at): (Box<dyn Iterator<Item = f32> + Send>, _) = match mode.band() {
                None => {
                    let mut wave = Transmission::with_backup(text, cfg.sample_rate, backup)?;
                    let at = wave.backup_sample(backup);
                    (Box::new(std::iter::from_fn(move || wave.next_sample())), at)
                }
                Some(band) => {
                    let wave = two_tone::waveform(text, cfg.sample_rate, backup, band)?;
                    let at = backup.then_some(wave.len() / 2);
                    (Box::new(wave.into_iter()), at)
                }
            };
            let mut render = speaker_callback(
                signal,
                backup_at,
                cfg.sample_rate,
                channels,
                tx.clone(),
                trace,
            );
            device.build_output_stream(
                cfg,
                move |data: &mut [T], info| {
                    if input_gap.swap(false, std::sync::atomic::Ordering::Relaxed) {
                        let _ = tx.send(Event::OutputGap);
                    }
                    render(data, info.timestamp());
                },
                on_error,
                None,
            )
        }
    }
    .map_err(|e| e.to_string())
}

fn speaker_callback<T: SizedSample + FromSample<f32>>(
    signal: impl Iterator<Item = f32>,
    mut backup_at: Option<usize>,
    rate: u32,
    channels: usize,
    tx: Sender<Event>,
    trace: Trace,
) -> impl FnMut(&mut [T], OutputStreamTimestamp) {
    let mut signal = signal.peekable();
    let mut position = 0usize;
    let mut playback_end = None;
    let mut finished = false;
    let window = (rate as f32 * 0.02).round() as usize;
    let mut peak = 0.0_f32;
    let mut count = 0;
    move |data, timestamp| {
        let mut frames_written = 0;
        if playback_end.is_none() {
            for (frame, sample) in data.chunks_exact_mut(channels).zip(&mut signal) {
                if backup_at == Some(position) {
                    let _ = tx.send(Event::BackupStarted);
                    backup_at = None;
                }
                frame.fill(T::from_sample(sample));
                position += 1;
                frames_written += 1;
                peak = peak.max(sample.abs());
                count += 1;
                if count == window {
                    trace.push(20.0 * peak.max(1e-7).log10());
                    count = 0;
                    peak = 0.0;
                }
            }
            if signal.peek().is_none() {
                // Finished lets Scope drop the stream. Account for audio already
                // queued at the device, including the last (possibly partial) buffer.
                let tail =
                    std::time::Duration::from_secs_f64(frames_written as f64 / f64::from(rate));
                playback_end = Some(timestamp.playback + tail);
            }
        }
        data[frames_written * channels..].fill(T::from_sample(0.0));
        if !finished && playback_end.is_some_and(|end| timestamp.callback >= end) {
            let _ = tx.send(Event::Finished);
            finished = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn speaker_finishes_once_after_queued_audio_has_played() {
        use cpal::StreamInstant;

        // Stereo, 10 ms buffers and 80 ms of device latency. Exercise a
        // waveform that ends inside the first buffer and one that fills it.
        for frames in [240, 480] {
            let (tx, rx) = mpsc::channel();
            let signal = std::iter::repeat_n(0.25, frames);
            let mut render =
                speaker_callback(signal, Some(frames / 2), 48_000, 2, tx, Trace::default());
            let mut data = [1.0f32; 960];
            let mut finishes = Vec::new();
            let mut backups = 0;
            for millis in (0..=110).step_by(10) {
                render(
                    &mut data,
                    OutputStreamTimestamp {
                        callback: StreamInstant::from_millis(millis),
                        playback: StreamInstant::from_millis(millis + 80),
                    },
                );
                let active = if millis == 0 { frames * 2 } else { 0 };
                assert!(data[..active].iter().all(|&x| x == 0.25));
                assert!(data[active..].iter().all(|&x| x == 0.0));
                for event in rx.try_iter() {
                    match event {
                        Event::Finished => finishes.push(millis),
                        Event::BackupStarted => backups += 1,
                        _ => panic!("unexpected output event"),
                    }
                }
            }
            assert_eq!(finishes, [90], "signal had {frames} frames");
            assert_eq!(backups, 1);
        }
    }

    fn wait_for_ready(rx: &Session) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            match rx
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("microphone calibration timed out")
            {
                Event::Heard(Report::Ready) => return,
                Event::Error(e) | Event::RestartInput(e) => {
                    panic!("microphone failed to open: {e}")
                }
                _ => {}
            }
        }
    }

    #[test]
    #[ignore = "requires physical speakers and a microphone that pass 22 kHz"]
    fn long_text_through_speakers_and_microphone() {
        let text = "The microphone recovered this longer message in four pieces. Café is open. Meet by the window at midday.";
        assert_eq!(text.len(), 105);
        let rx = Listener::default().start(None).unwrap();
        wait_for_ready(&rx);
        let tx = send(None, text, true).unwrap();
        eprintln!(
            "{} -> {} · {} / {} Hz",
            tx.device, rx.device, tx.rate, rx.rate
        );
        let started = Instant::now();
        let deadline =
            started + Duration::from_secs_f32(crate::send_seconds(text.len(), true) + 5.0);
        let mut progress = false;
        loop {
            let event = rx
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("long message timed out");
            if let Event::Heard(report) = event {
                eprintln!(
                    "{:.1}s microphone: {report:?}",
                    started.elapsed().as_secs_f32()
                );
                match report {
                    Report::Parts(_, 4) => progress = true,
                    Report::Message(s) => {
                        assert!(progress);
                        assert_eq!(s, text);
                        break;
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    #[ignore = "requires physical speakers and a microphone that pass 22 kHz"]
    fn fast_late_listener_recovers_long_text_across_passes() {
        let text = "The microphone recovered this longer message in four pieces. Café is open. Meet by the window at midday.";
        let mode = SoundMode::TwoTone;
        let tx = send_in_mode(None, text, true, mode).unwrap();
        let started = Instant::now();
        // Open at the original first-part boundary, after the accelerated primary part.
        std::thread::sleep(Duration::from_secs_f32(
            mode.send_seconds(crate::parts::SIZE, true) / 2.0,
        ));
        let rx = Listener::default().start_in_mode(None, mode).unwrap();
        wait_for_ready(&rx);
        eprintln!(
            "{} -> {} · {} / {} Hz",
            tx.device, rx.device, tx.rate, rx.rate
        );
        let deadline = started + Duration::from_secs_f32(mode.send_seconds(text.len(), true) + 4.0);
        let mut messages = Vec::new();
        let mut duplicate = false;
        while let Ok(event) = rx
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            if let Event::Heard(report) = event {
                eprintln!("{:.1}s: {report:?}", started.elapsed().as_secs_f32());
                match report {
                    Report::Message(s) => {
                        assert!(
                            started.elapsed().as_secs_f32() >= mode.send_seconds(text.len(), false)
                        );
                        messages.push(s);
                    }
                    Report::DuplicateBackup => duplicate = true,
                    _ => {}
                }
            }
        }
        assert_eq!(messages, [text]);
        assert!(duplicate);
    }

    #[test]
    #[ignore = "requires physical speakers and a microphone that pass 22 kHz"]
    fn speaker_to_late_microphone_uses_backup() {
        let text = "HELLO";
        let one_pass = crate::seconds(text.len());
        let tx = send(None, text, true).unwrap();
        // Start in the quiet interval between copies. The microphone could
        // not have captured the first copy's sync, length or text.
        std::thread::sleep(Duration::from_secs_f32(one_pass - 0.7));
        let rx = Listener::default().start(None).unwrap();
        eprintln!(
            "{} -> {} · {} / {} Hz",
            tx.device, rx.device, tx.rate, rx.rate
        );
        let deadline = Instant::now() + Duration::from_secs_f32(one_pass + 4.0);
        loop {
            let event = rx
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("backup reception timed out");
            if let Event::Heard(report) = event {
                eprintln!("late microphone: {report:?}");
                match report {
                    Report::Backup(s) => {
                        assert_eq!(s, text);
                        break;
                    }
                    Report::Message(_) => panic!("late listener received a primary frame"),
                    _ => {}
                }
            }
        }
    }

    // Explicit opt-in. This check opens the selected system audio devices and plays a packet.
    #[test]
    #[ignore = "requires physical speakers and a microphone that pass 22 kHz"]
    fn speaker_to_microphone() {
        let rx = start(Role::Listener, None, "").unwrap();
        wait_for_ready(&rx);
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
