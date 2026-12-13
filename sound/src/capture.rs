//! Keep microphone capture bounded even when decoding or the UI falls behind.
use crate::{
    Event, Report, SoundMode, Trace,
    meter::{BandMeter, Meter},
    seconds, two_tone,
};
use cpal::StreamInstant;
use rtrb::{Producer, RingBuffer};
use std::sync::{Arc, Mutex, mpsc::Sender};
use std::time::{Duration, Instant};

const BLOCK: usize = 256;

#[derive(Default)]
struct BandLevels {
    peak: Option<f32>,
    interval_peak: Option<f32>,
}

#[derive(Default, Clone)]
pub struct Listener {
    last_primary: Arc<Mutex<Option<(String, Instant)>>>,
    parts: crate::parts::Assemblies,
    gaps: Arc<Mutex<(u64, Duration)>>,
    levels: Arc<Mutex<BandLevels>>,
}

impl Listener {
    /// Number of measured gaps and total missing audio since the last reset.
    /// These totals follow this listener across device reopen attempts.
    pub fn input_gaps(&self) -> (u64, Duration) {
        *self.gaps.lock().unwrap()
    }

    /// Start a fresh count while retaining verified parts and backup history.
    pub fn reset_input_gaps(&mut self) {
        self.gaps = Default::default();
    }

    /// Maximum 20 ms RMS level in the selected two-tone band for this run.
    pub fn band_peak_dbfs(&self) -> Option<f32> {
        self.levels.lock().unwrap().peak
    }

    /// Strongest in-band window since the previous field-log reading.
    pub fn take_interval_band_peak(&self) -> Option<f32> {
        self.levels.lock().unwrap().interval_peak.take()
    }

    pub fn reset_measurements(&mut self) {
        self.reset_input_gaps();
        self.levels = Default::default();
    }

    // Copies are adjacent on the wire. A fresh normal frame is always a fresh
    // message, even when two successive Send actions contain identical text.
    fn delivery(&self, report: Report, now: Instant) -> Report {
        match report {
            Report::Message(text) => {
                *self.last_primary.lock().unwrap() = Some((text.clone(), now));
                Report::Message(text)
            }
            Report::Backup(text) => {
                let previous = self.last_primary.lock().unwrap().take();
                let copy_interval = Duration::from_secs_f32(seconds(text.len()));
                if previous.is_some_and(|(s, time)| {
                    s == text
                        && now.saturating_duration_since(time).abs_diff(copy_interval)
                            <= Duration::from_secs(3)
                }) {
                    Report::DuplicateBackup
                } else {
                    Report::Backup(text)
                }
            }
            other => other,
        }
    }
}

struct Block {
    offset: u64,
    samples: [f32; BLOCK],
    len: usize,
}

impl Block {
    fn at(offset: u64) -> Self {
        Self {
            offset,
            samples: [0.0; BLOCK],
            len: 0,
        }
    }
}

pub(crate) struct Capture {
    queue: Producer<Block>,
    current: Block,
    rate: u32,
    previous: Option<(StreamInstant, usize)>,
}

impl Capture {
    pub fn new(
        rate: u32,
        listener: Listener,
        events: Sender<Event>,
        trace: Trace,
        mode: SoundMode,
    ) -> Result<Self, String> {
        let (queue, mut input) = RingBuffer::new((2 * rate as usize).div_ceil(BLOCK));
        std::thread::Builder::new()
            .name("sound-decoder".into())
            .spawn(move || {
                let mut decoder =
                    match Decoder::hearing_every_preset(rate, listener, events.clone(), trace, mode) {
                        Ok(decoder) => decoder,
                        Err(e) => {
                            let _ = events.send(Event::Error(e));
                            return;
                        }
                    };
                while !input.is_abandoned() {
                    if let Ok(block) = input.pop() {
                        decoder.block(block);
                    } else {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            })
            .map_err(|e| format!("Could not start microphone decoder: {e}"))?;
        Ok(Self {
            queue,
            current: Block::at(0),
            rate,
            previous: None,
        })
    }

    fn flush(&mut self, gap: u64) {
        let next = self.current.offset + self.current.len as u64 + gap;
        let block = std::mem::replace(&mut self.current, Block::at(next));
        if block.len > 0 {
            // Never stall the OS audio thread. Offsets tell the decoder exactly
            // how many samples it missed if the bounded queue really fills.
            let _ = self.queue.push(block);
        }
    }

    pub fn input(
        &mut self,
        stamp: StreamInstant,
        overload: bool,
        samples: impl ExactSizeIterator<Item = f32>,
    ) {
        if let Some((last, frames)) = self.previous.replace((stamp, samples.len())) {
            let elapsed = stamp.duration_since(last).as_secs_f64() * f64::from(self.rate);
            let gap = (elapsed.round() as u64).saturating_sub(frames as u64);
            // Some backends have a little timestamp jitter. An overload alone
            // is a warning, not a measurement of lost audio.
            let tolerance = if overload {
                self.rate / 200
            } else {
                self.rate / 20
            };
            if gap > u64::from(tolerance) {
                self.flush(gap);
            }
        }
        for x in samples {
            self.current.samples[self.current.len] = x;
            self.current.len += 1;
            if self.current.len == BLOCK {
                self.flush(0);
            }
        }
    }
}

/// A report worth passing on from a decoder the person did not select: a
/// message, or verified parts of one. Its progress and its failures are not;
/// tones meant for one decoder can look like a damaged frame to another.
fn receipt(report: &Report) -> bool {
    matches!(
        report,
        Report::Message(_) | Report::Backup(_) | Report::DuplicateBackup | Report::Parts(..)
    )
}

/// Decodes the microphone. The selected mode decides what is reported as
/// Ready, what the level meter shows and whose progress is passed on. The
/// microphone worker also listens for every other preset, so a message is
/// received whichever preset its sender chose: the Classic 22 kHz decoder and
/// one two-tone receiver per band run side by side on the same samples.
struct Decoder {
    /// The Classic 22 kHz decoder.
    classic: Option<Box<Meter>>,
    /// One receiver per two-tone band. The selected band, if any, comes first.
    two_tone: Vec<two_tone::Receiver>,
    /// Bands to listen to as well that have no receiver yet: the native
    /// library has four slots per process and they were all taken.
    wanted: Vec<two_tone::Band>,
    since_wanted: usize,
    /// Level in the selected two-tone band.
    meter: Option<BandMeter>,
    mode: SoundMode,
    ready: bool,
    rate: u32,
    next: u64,
    listener: Listener,
    events: Sender<Event>,
    trace: Trace,
    started: Instant,
}

impl Decoder {
    #[cfg(test)]
    fn new(rate: u32, listener: Listener, events: Sender<Event>, trace: Trace) -> Self {
        Self::in_mode(rate, listener, events, trace, SoundMode::Classic).unwrap()
    }

    /// Listens for the selected mode only.
    #[cfg(test)]
    fn in_mode(
        rate: u32,
        listener: Listener,
        events: Sender<Event>,
        trace: Trace,
        mode: SoundMode,
    ) -> Result<Self, String> {
        Self::open(rate, listener, events, trace, mode, false)
    }

    /// Listens for the selected mode and for every other preset the stream
    /// can carry. A band tuned with the slider is only heard by a listener
    /// tuned to the same one: there are not enough receivers for every
    /// position the slider can take.
    fn hearing_every_preset(
        rate: u32,
        listener: Listener,
        events: Sender<Event>,
        trace: Trace,
        mode: SoundMode,
    ) -> Result<Self, String> {
        Self::open(rate, listener, events, trace, mode, true)
    }

    fn open(
        rate: u32,
        listener: Listener,
        events: Sender<Event>,
        trace: Trace,
        mode: SoundMode,
        every_preset: bool,
    ) -> Result<Self, String> {
        let selected = mode.band();
        let mut two_tone = Vec::new();
        if let Some(band) = selected {
            two_tone.push(two_tone::Receiver::new(rate, band)?);
        }
        // Classic needs a 48 kHz stream or faster to carry its 22 kHz tone.
        let classic = (selected.is_none() || (every_preset && rate >= 48_000))
            .then(|| Box::new(Meter::new(rate, listener.parts.clone())));
        let wanted = [two_tone::Band::AUDIBLE, two_tone::Band::ULTRASONIC]
            .into_iter()
            .filter(|band| every_preset && Some(*band) != selected && band.fits(rate))
            .collect();
        let mut decoder = Self {
            classic,
            two_tone,
            wanted,
            since_wanted: 0,
            meter: selected.map(|band| BandMeter::new(rate, band)),
            mode,
            ready: false,
            rate,
            next: 0,
            listener,
            events,
            trace,
            started: Instant::now(),
        };
        decoder.open_wanted();
        Ok(decoder)
    }

    /// Open a receiver for each band still wanted. One that cannot be opened
    /// now (no free slot) stays wanted and is tried again a second later.
    fn open_wanted(&mut self) {
        let rate = self.rate;
        let two_tone = &mut self.two_tone;
        self.wanted.retain(|band| match two_tone::Receiver::new(rate, *band) {
            Ok(receiver) => {
                two_tone.push(receiver);
                false
            }
            Err(_) => true,
        });
    }

    fn block(&mut self, block: Block) {
        let missing = block.offset.saturating_sub(self.next);
        if missing > 0 {
            {
                let (count, total) = &mut *self.listener.gaps.lock().unwrap();
                *count += 1;
                *total += Duration::from_secs_f64(missing as f64 / f64::from(self.rate));
            }
            let _ = self.events.send(Event::InputGap);
            if missing <= u64::from(self.rate / 4) {
                let silence = [0.0; BLOCK];
                let mut left = missing as usize;
                while left > 0 {
                    let n = BLOCK.min(left);
                    self.samples(&silence[..n]);
                    left -= n;
                }
            } else {
                if let Some(meter) = &mut self.classic {
                    meter.discontinuity();
                }
                let selected = self.mode.band();
                self.meter = selected.map(|band| BandMeter::new(self.rate, band));
                // Start every two-tone receiver afresh. Drop the old ones
                // first: the native library has only four slots.
                let bands: Vec<_> = self.two_tone.drain(..).map(|r| r.band).collect();
                for band in bands {
                    match two_tone::Receiver::new(self.rate, band) {
                        Ok(fresh) => self.two_tone.push(fresh),
                        Err(e) if Some(band) == selected => {
                            let _ = self.events.send(Event::Error(e));
                            return;
                        }
                        Err(_) => self.wanted.push(band),
                    }
                }
            }
        }
        if !self.wanted.is_empty() {
            self.since_wanted += block.len;
            if self.since_wanted >= self.rate as usize {
                self.since_wanted = 0;
                self.open_wanted();
            }
        }
        self.next = block.offset + block.len as u64;
        self.samples(&block.samples[..block.len]);
    }

    fn samples(&mut self, block: &[f32]) {
        let selected = self.mode.band();
        if let Some(meter) = &mut self.classic {
            for &x in block {
                if let Some(report) = meter.sample(x) {
                    if selected.is_none() || receipt(&report) {
                        let captured = self.started
                            + Duration::from_secs_f64(self.next as f64 / f64::from(self.rate));
                        let report = self.listener.delivery(report, captured);
                        let _ = self.events.send(Event::Heard(report));
                    }
                }
                if selected.is_none() {
                    if let Some(db) = meter.completed_level() {
                        self.trace.push(db);
                    }
                }
            }
        }
        if selected.is_some() && !self.ready {
            let _ = self.events.send(Event::Heard(Report::Ready));
            self.ready = true;
        }
        for modem in &mut self.two_tone {
            if let Some(report) = modem.decode(block, &self.listener.parts) {
                if Some(modem.band) == selected || receipt(&report) {
                    let _ = self.events.send(Event::Heard(report));
                }
            }
        }
        if let Some(meter) = &mut self.meter {
            for &x in block {
                if let Some((broadband, in_band)) = meter.sample(x) {
                    self.trace.push(broadband);
                    let mut levels = self.listener.levels.lock().unwrap();
                    levels.peak = Some(in_band.max(levels.peak.unwrap_or(in_band)));
                    levels.interval_peak =
                        Some(in_band.max(levels.interval_peak.unwrap_or(in_band)));
                }
            }
        }
    }
}

// The native library has four modem slots per process. Each capture replay can
// hold a listener while it opens a sender or replaces the listener after a gap.
#[cfg(test)]
static TWO_TONE_REPLAY: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    mod audible_range;

    use super::*;
    use crate::protocol::Transmission;
    use std::ops::Range;
    use std::sync::mpsc;
    use two_tone::Band;

    /// Feed production two-tone frames to the microphone worker with real
    /// offsets. Skipping a range exercises capture-gap handling and reassembly.
    fn fast_replay(wave: &[f32], decoder: &mut Decoder, offset: &mut u64, gaps: &[Range<usize>]) {
        for (i, chunk) in wave.chunks(BLOCK).enumerate() {
            if !gaps.iter().any(|gap| gap.contains(&(i * BLOCK))) {
                let mut block = Block::at(*offset);
                block.samples[..chunk.len()].copy_from_slice(chunk);
                block.len = chunk.len();
                decoder.block(block);
            }
            *offset += chunk.len() as u64;
        }
    }

    fn resample_for_mic(wave: &[f32], speaker: u32, mic: u32) -> Vec<f32> {
        let ratio = f64::from(speaker) / f64::from(mic);
        (0..((wave.len() - 1) as f64 / ratio) as usize)
            .map(|i| {
                let pos = i as f64 * ratio;
                let j = pos as usize;
                wave[j] + pos.fract() as f32 * (wave[j + 1] - wave[j])
            })
            .collect()
    }

    #[test]
    fn fast_receivers_at_fractional_frame_rates_read_an_independent_sender() {
        let _replay = TWO_TONE_REPLAY.lock().unwrap();
        let text = "Café 22";
        let sender_rate = 96_000;
        let wave = two_tone::waveform(text, sender_rate, true, Band::ULTRASONIC)
            .unwrap()
            .samples;
        for rate in [50_000, 64_000, 88_200] {
            // Sample the same sender waveform on each microphone's clock.
            let input = resample_for_mic(&wave, sender_rate, rate);
            let (events, observed) = mpsc::channel();
            let mut decoder = Decoder::in_mode(
                rate,
                Listener::default(),
                events,
                Trace::default(),
                SoundMode::TwoTone,
            )
            .unwrap();
            let mut offset = 0;
            fast_replay(&input, &mut decoder, &mut offset, &[]);
            let heard: Vec<_> = observed.try_iter().collect();
            assert_eq!(
                receipts(&heard),
                [&Report::Message(text.into()), &Report::DuplicateBackup],
                "{rate} Hz"
            );
        }
    }

    /// What the microphone worker runs. Whichever preset the listener has
    /// selected, a message sent with any preset arrives, once. A band tuned
    /// with the slider is heard by a listener tuned to the same band, which
    /// still hears every preset as well.
    #[test]
    fn a_listener_hears_every_preset_whichever_is_selected() {
        let _replay = TWO_TONE_REPLAY.lock().unwrap();
        let rate = 48_000;
        let tuned = Band::from_start_hz(9_000.0);
        let mut random = 7u32;
        let mut noise = |seconds: f32| -> Vec<f32> {
            (0..(seconds * rate as f32) as usize)
                .map(|_| {
                    random = random.wrapping_mul(1664525).wrapping_add(1013904223);
                    ((random >> 8) as f32 / 16777216.0 - 0.5) * 0.0003
                })
                .collect()
        };
        let classic = |text: &str| -> Vec<f32> {
            let mut wave = Transmission::with_backup(text, rate, false).unwrap();
            std::iter::from_fn(|| wave.next_sample()).map(|x| x * 0.01).collect()
        };
        let two_tone = |text: &str, band| two_tone::waveform(text, rate, false, band).unwrap().samples;
        // Every waveform is made before a listener exists: making one takes one
        // of the native library's four slots, and a listener can hold three.
        let sent = [
            ("on audible", two_tone("on audible", Band::AUDIBLE)),
            ("on classic", classic("on classic")),
            ("on ultrasonic", two_tone("on ultrasonic", Band::ULTRASONIC)),
            ("on a tuned band", two_tone("on a tuned band", tuned)),
        ];
        for selected in [
            SoundMode::Audible,
            SoundMode::TwoTone,
            SoundMode::Classic,
            SoundMode::Tuned(tuned),
        ] {
            let (tx, heard) = mpsc::channel();
            let mut decoder =
                Decoder::hearing_every_preset(rate, Listener::default(), tx, Trace::default(), selected)
                    .unwrap();
            assert!(decoder.wanted.is_empty(), "{selected:?}: a preset has no receiver");
            let mut at = 0;
            fast_replay(&noise(2.0), &mut decoder, &mut at, &[]);
            for (_, wave) in &sent {
                fast_replay(wave, &mut decoder, &mut at, &[]);
                fast_replay(&noise(1.5), &mut decoder, &mut at, &[]);
            }
            let events: Vec<_> = heard.try_iter().collect();
            let expected: Vec<Report> = sent
                .iter()
                .filter(|(text, _)| *text != "on a tuned band" || selected == SoundMode::Tuned(tuned))
                .map(|(text, _)| Report::Message((*text).into()))
                .collect();
            assert_eq!(
                receipts(&events),
                expected.iter().collect::<Vec<_>>(),
                "listener set to {selected:?}"
            );
            let ready = events.iter().filter(|e| matches!(e, Event::Heard(Report::Ready))).count();
            assert_eq!(ready, 1, "listener set to {selected:?}");
        }
    }

    #[test]
    fn audible_and_ultrasonic_listeners_stay_on_their_own_band() {
        let _replay = TWO_TONE_REPLAY.lock().unwrap();
        let rate = 48_000;
        let listener = |mode| {
            let (tx, rx) = mpsc::channel();
            let decoder =
                Decoder::in_mode(rate, Listener::default(), tx, Trace::default(), mode).unwrap();
            (decoder, rx)
        };
        let (mut audible, heard_audible) = listener(SoundMode::Audible);
        let (mut ultrasonic, heard_ultrasonic) = listener(SoundMode::TwoTone);
        let mut at = 0;
        for (band, text) in [
            (Band::AUDIBLE, "Audible café"),
            (Band::ULTRASONIC, "High tones"),
        ] {
            let wave = two_tone::waveform(text, rate, true, band).unwrap().samples;
            // Both decoders see the same samples, even after a gap forces
            // fresh modem instances to be created with the other band active.
            at += u64::from(rate);
            let mut other_at = at;
            fast_replay(&wave, &mut audible, &mut at, &[]);
            fast_replay(&wave, &mut ultrasonic, &mut other_at, &[]);
        }
        for (events, text) in [
            (heard_audible, "Audible café"),
            (heard_ultrasonic, "High tones"),
        ] {
            let heard: Vec<_> = events.try_iter().collect();
            assert_eq!(
                receipts(&heard),
                [&Report::Message(text.into()), &Report::DuplicateBackup]
            );
        }
    }

    #[test]
    fn intermediate_bands_decode_after_gaps_and_reject_the_other_frequency() {
        let _replay = TWO_TONE_REPLAY.lock().unwrap();
        let mid = Band::from_start_hz(12_000.0);
        let high = Band::from_start_hz(18_000.0);
        assert_eq!(mid.start_hz(), 12_000.0);
        assert_eq!(mid.end_hz(), 13_453.125);
        assert_eq!(mid.min_rate(), 44_100);
        assert_eq!(Band::ULTRASONIC.min_rate(), 48_000);
        // Both ends can enter the rounded whole-Hz value from the other screen.
        for bin in 24..=448 {
            let band = Band::from_start_hz(f64::from(bin) * Band::STEP_HZ);
            assert_eq!(Band::from_start_hz(band.start_hz().round()), band);
        }
        for (selected, other) in [(mid, high), (high, mid)] {
            let (tx, rx) = mpsc::channel();
            let listener = Listener::default();
            let mut decoder = Decoder::in_mode(
                48_000,
                listener.clone(),
                tx,
                Trace::default(),
                SoundMode::from_band(selected),
            )
            .unwrap();
            let mut at = 0;
            let wrong = two_tone::waveform("wrong band", 48_000, false, other)
                .unwrap()
                .samples;
            fast_replay(&wrong, &mut decoder, &mut at, &[]);
            let heard: Vec<_> = rx.try_iter().collect();
            assert!(receipts(&heard).is_empty());
            let off_band = listener.band_peak_dbfs().unwrap();
            at += 48_000;
            let wave = two_tone::waveform("HELLO", 48_000, true, selected)
                .unwrap()
                .samples;
            fast_replay(&wave, &mut decoder, &mut at, &[]);
            let heard: Vec<_> = rx.try_iter().collect();
            assert_eq!(
                receipts(&heard),
                [&Report::Message("HELLO".into()), &Report::DuplicateBackup]
            );
            assert!(listener.band_peak_dbfs().unwrap() > off_band + 25.0);
        }
    }

    #[test]
    fn audible_message_crosses_44100_and_48000_hz_devices() {
        let _replay = TWO_TONE_REPLAY.lock().unwrap();
        for (speaker, mic) in [(44_100, 48_000), (48_000, 44_100)] {
            let wave = two_tone::waveform("Hear me", speaker, false, Band::AUDIBLE)
                .unwrap()
                .samples;
            let mut captured = resample_for_mic(&wave, speaker, mic);
            captured.resize(captured.len() + mic as usize / 4, 0.0);
            let (tx, rx) = mpsc::channel();
            let mut decoder = Decoder::in_mode(
                mic,
                Listener::default(),
                tx,
                Trace::default(),
                SoundMode::Audible,
            )
            .unwrap();
            fast_replay(&captured, &mut decoder, &mut 0, &[]);
            let heard: Vec<_> = rx.try_iter().collect();
            assert_eq!(
                receipts(&heard),
                [&Report::Message("Hear me".into())],
                "{speaker} -> {mic}"
            );
        }
    }

    #[test]
    fn audible_frame_markers_survive_a_competing_tone() {
        let _replay = TWO_TONE_REPLAY.lock().unwrap();
        for (speaker, mic) in [(48_000, 48_000), (44_100, 48_000), (96_000, 44_100)] {
            let text = "Café 22";
            let wave = two_tone::waveform(text, speaker, true, Band::AUDIBLE)
                .unwrap()
                .samples;
            let mut input = resample_for_mic(&wave, speaker, mic);
            input.resize(input.len() + mic as usize / 4, 0.0);
            // A short reflection and a steady tone on one of the marker bins.
            // The tone is quieter than a data tone but masks the old sync markers.
            let delay = (0.00585 * f64::from(mic)).round() as usize;
            for i in (delay..input.len()).rev() {
                input[i] += 0.4 * input[i - delay];
            }
            for (i, x) in input.iter_mut().enumerate() {
                let phase = std::f64::consts::TAU * 1218.75 * i as f64 / f64::from(mic);
                *x += 0.006 * (phase + 0.7).sin() as f32;
            }
            let (tx, rx) = mpsc::channel();
            let mut decoder = Decoder::in_mode(
                mic,
                Listener::default(),
                tx,
                Trace::default(),
                SoundMode::Audible,
            )
            .unwrap();
            fast_replay(&input, &mut decoder, &mut 0, &[]);
            let heard: Vec<_> = rx.try_iter().collect();
            assert_eq!(
                receipts(&heard),
                [&Report::Message(text.into()), &Report::DuplicateBackup],
                "{speaker} -> {mic} Hz"
            );
        }
    }

    #[test]
    fn weak_ultrasonic_and_tuned_messages_survive_fading_and_interference() {
        let _replay = TWO_TONE_REPLAY.lock().unwrap();
        let rate = 48_000;
        let text = "Café 22";
        let frames = super::speed_trials::fixed_frames(text);
        let guard = two_tone::primary_guard(text.len());
        for start_hz in [12_000.0, 18_000.0, 21_000.0] {
            let band = Band::from_start_hz(start_hz);
            let wave = two_tone::render(band, &frames, rate, false, guard, guard).unwrap();
            for seed in [21u32, 71, 137] {
                let lead = rate as usize / 2 + seed as usize;
                let delay = 277 + 2 * (seed as usize % 8);
                let competing_hz = start_hz + f64::from(2 * (seed % 16) + 1) * Band::STEP_HZ;
                for (gain, competing_amplitude) in [(0.025, 0.0), (0.1, 0.00022), (0.0, 0.00022)] {
                    let mut random = seed;
                    let mut microphone = vec![0.0; lead + wave.len() + rate as usize / 2];
                    for (i, sample) in microphone.iter_mut().enumerate() {
                        let source = |lag| {
                            i.checked_sub(lead + lag)
                                .and_then(|j| wave.get(j))
                                .copied()
                                .unwrap_or(0.0)
                        };
                        let phase = std::f64::consts::TAU * i as f64 / f64::from(rate);
                        let fade = 0.8 + 0.2 * (0.43 * phase).cos() as f32;
                        random = random.wrapping_mul(1664525).wrapping_add(1013904223);
                        let noise = 0.003 * ((random >> 8) as f32 / 16777216.0 - 0.5);
                        *sample = gain * fade * (source(0) + 0.35 * source(delay))
                            + competing_amplitude * (phase * competing_hz + 0.73).sin() as f32
                            + noise;
                    }
                    // An ultrasonic sender can reach a listener set to Audible. Custom
                    // bands require matching the starting frequency at both endpoints.
                    let selected = if band == Band::ULTRASONIC {
                        SoundMode::Audible
                    } else {
                        SoundMode::from_band(band)
                    };
                    let (events, observed) = mpsc::channel();
                    let mut decoder = Decoder::hearing_every_preset(
                        rate,
                        Listener::default(),
                        events,
                        Trace::default(),
                        selected,
                    )
                    .unwrap();
                    fast_replay(&microphone, &mut decoder, &mut 0, &[]);
                    let heard: Vec<_> = observed.try_iter().collect();
                    let expected = (gain > 0.0).then(|| Report::Message(text.into()));
                    assert_eq!(
                        receipts(&heard),
                        expected.iter().collect::<Vec<_>>(),
                        "{band}, seed {seed}, gain {gain}"
                    );
                }
            }
        }
    }

    #[test]
    fn audible_recovery_rebuilds_one_part_missing_from_both_passes() {
        let _replay = TWO_TONE_REPLAY.lock().unwrap();
        let rate = 48_000;
        let text = format!("{}☕{}", "a".repeat(31), "b".repeat(35));
        let wave = two_tone::waveform(&text, rate, true, Band::AUDIBLE).unwrap();
        let backup_at = wave.backup_at.unwrap();
        let frame = crate::protocol::part_frames(&text, false).unwrap();
        let frame_samples = |guard| {
            two_tone::render(Band::AUDIBLE, &frame[..1], rate, false, guard, guard)
                .unwrap()
                .len()
        };
        let first = frame_samples(two_tone::primary_guard(text.len()));
        let backup = frame_samples(two_tone::BACKUP_GUARD_MS);
        for missing in [1, 2] {
            let mut mic = wave.samples.clone();
            mic[..missing * first].fill(0.0);
            mic[backup_at..backup_at + missing * backup].fill(0.0);
            let (tx, rx) = mpsc::channel();
            let mut decoder = Decoder::in_mode(
                rate,
                Listener::default(),
                tx,
                Trace::default(),
                SoundMode::Audible,
            )
            .unwrap();
            let mut at = 0;
            // Both ordinary copies finish before the extra recovery frame.
            fast_replay(&mic[..2 * backup_at], &mut decoder, &mut at, &[]);
            assert!(receipts(&rx.try_iter().collect::<Vec<_>>()).is_empty());
            fast_replay(&mic[2 * backup_at..], &mut decoder, &mut at, &[]);
            let events: Vec<_> = rx.try_iter().collect();
            if missing == 1 {
                assert_eq!(receipts(&events), [&Report::Message(text.clone())]);
            } else {
                assert!(receipts(&events).is_empty());
            }
        }
    }

    #[test]
    fn fast_two_tone_round_trips_verified_parts_and_user_repeats_with_backup() {
        check_fast_receiver(true);
    }

    #[test]
    fn fast_two_tone_round_trips_verified_parts_and_user_repeats_without_backup() {
        check_fast_receiver(false);
    }

    fn check_fast_receiver(backup: bool) {
        let _replay = TWO_TONE_REPLAY.lock().unwrap();
        let multipart = format!("{}☕{}", "a".repeat(31), "b".repeat(71));
        for rate in [48_000, 88_200, 96_000] {
            let (events, observed) = mpsc::channel();
            let mut decoder = Decoder::in_mode(
                rate,
                Listener::default(),
                events,
                Trace::default(),
                SoundMode::TwoTone,
            )
            .unwrap();
            let mut offset = 0;
            for text in [
                "A",
                "Café ☕",
                "Café ☕",
                &"é".repeat(16),
                &"é".repeat(120),
                &multipart,
            ] {
                let wave = two_tone::waveform(text, rate, backup, Band::ULTRASONIC)
                    .unwrap()
                    .samples;
                let estimated = two_tone::seconds(text.len(), backup);
                assert!((wave.len() as f32 / rate as f32 - estimated).abs() < 0.04);
                fast_replay(&wave, &mut decoder, &mut offset, &[]);
                let heard: Vec<_> = observed.try_iter().collect();
                let mut expected = vec![Report::Message(text.into())];
                if backup {
                    expected.resize_with(1 + text.len().div_ceil(crate::parts::SIZE), || {
                        Report::DuplicateBackup
                    });
                }
                assert_eq!(
                    receipts(&heard),
                    expected.iter().collect::<Vec<_>>(),
                    "{rate} Hz, {} bytes, backup={backup}",
                    text.len()
                );
            }

            let wave = two_tone::waveform(&multipart, rate, backup, Band::ULTRASONIC)
                .unwrap()
                .samples;
            let frames = crate::protocol::part_frames(&multipart, false).unwrap();
            let backup_guard = two_tone::BACKUP_GUARD_MS;
            // Skip part 2 on the primary and part 3 on the backup, using each pass's spacing.
            let primary_frame = two_tone::render(
                Band::ULTRASONIC,
                &frames[..1],
                rate,
                false,
                two_tone::primary_guard(multipart.len()),
                backup_guard,
            )
            .unwrap()
            .len();
            let primary_end = if backup { wave.len() / 2 } else { wave.len() };
            let (primary, repeat) = wave.split_at(primary_end);
            let missing_second = primary_frame..2 * primary_frame;
            fast_replay(
                primary,
                &mut decoder,
                &mut offset,
                std::slice::from_ref(&missing_second),
            );
            let heard: Vec<_> = observed.try_iter().collect();
            assert!(
                receipts(&heard).is_empty(),
                "Incomplete primary delivered at {rate} Hz"
            );
            assert!(
                heard
                    .iter()
                    .any(|e| matches!(e, Event::Heard(Report::Parts(3, 4)))),
                "Expected three verified primary parts at {rate} Hz, backup={backup}"
            );
            if backup {
                let backup_frame = two_tone::render(
                    Band::ULTRASONIC,
                    &frames[..1],
                    rate,
                    false,
                    backup_guard,
                    backup_guard,
                )
                .unwrap()
                .len();
                let missing_third = 2 * backup_frame..3 * backup_frame;
                fast_replay(
                    repeat,
                    &mut decoder,
                    &mut offset,
                    std::slice::from_ref(&missing_third),
                );
                let heard: Vec<_> = observed.try_iter().collect();
                assert_eq!(
                    receipts(&heard),
                    [
                        &Report::Message(multipart.clone()),
                        &Report::DuplicateBackup
                    ],
                    "{rate} Hz"
                );
            }
        }
    }

    // Exercise the real capture queue, timestamp-gap handling, spectral detector,
    // packet decoder and duplicate filter. Each callback holds 10 ms of mono PCM.
    fn replay(text: &str, rate: u32, backup: bool, gaps: &[Range<usize>]) -> Vec<Event> {
        let (queue, mut ready) = RingBuffer::new(64);
        let mut capture = Capture {
            queue,
            current: Block::at(0),
            rate,
            previous: None,
        };
        let (events, observed) = mpsc::channel();
        let mut decoder = Decoder::new(rate, Listener::default(), events, Trace::default());
        let mut wave = Transmission::with_backup(text, rate, backup).unwrap();
        let size = rate as usize / 100;
        let mut data = vec![0.0; size];
        let mut echo = vec![0.0; rate as usize / 400]; // 2.5 ms reflection
        let mut random = 12u32;
        let ticks = (crate::send_seconds(text.len(), backup) * 100.0).ceil() as usize + 300;
        for t in 0..ticks {
            for (i, x) in data.iter_mut().enumerate() {
                let clean = if t < 200 {
                    0.0
                } else {
                    wave.next_sample().unwrap_or(0.0)
                };
                let delay = (t * size + i) % echo.len();
                random = random.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = ((random >> 8) as f32 / 16777216.0 - 0.5) * 0.0003;
                *x = clean * 0.01 + echo[delay] * 0.002 + noise;
                echo[delay] = clean;
            }
            if !gaps.iter().any(|g| g.contains(&t)) {
                // Some overload warnings arrive even when timestamps are continuous.
                capture.input(
                    StreamInstant::from_millis(t as u64 * 10),
                    t % 23 == 0 || gaps.iter().any(|g| g.end == t),
                    data.iter().copied(),
                );
            }
            while let Ok(block) = ready.pop() {
                decoder.block(block);
            }
        }
        observed.try_iter().collect()
    }

    fn receipts(events: &[Event]) -> Vec<&Report> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Heard(
                    r @ (Report::Message(_) | Report::Backup(_) | Report::DuplicateBackup),
                ) => Some(r),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn microphone_gap_totals_follow_reopens_and_reset_on_a_fresh_listen() {
        let mut listener = Listener::default();
        let (tx, _rx) = mpsc::channel();
        for rate in [48_000, 96_000] {
            let mut decoder = Decoder::new(rate, listener.clone(), tx.clone(), Trace::default());
            // A measured gap followed by contiguous input in the reopened stream.
            let mut block = Block::at(u64::from(rate / 4));
            block.len = BLOCK;
            decoder.block(block);
            let mut contiguous = Block::at(decoder.next);
            contiguous.len = BLOCK;
            decoder.block(contiguous);
        }
        assert_eq!(listener.input_gaps(), (2, Duration::from_millis(500)));
        let old_stream = listener.clone();
        listener.reset_input_gaps();
        assert_eq!(listener.input_gaps(), (0, Duration::ZERO));
        assert_eq!(old_stream.input_gaps(), (2, Duration::from_millis(500)));
    }

    #[test]
    fn microphone_overload_and_240ms_of_missing_samples() {
        for rate in [48_000, 96_000] {
            let e = replay("HELLO", rate, false, std::slice::from_ref(&(908..932)));
            assert!(e.iter().any(|e| matches!(e, Event::InputGap)));
            assert_eq!(receipts(&e), [&Report::Message("HELLO".into())]);
        }
    }

    #[test]
    fn backup_recovers_a_lost_first_copy_and_a_clean_pair_is_delivered_once() {
        let e = replay("HELLO", 48_000, true, std::slice::from_ref(&(360..760)));
        assert_eq!(receipts(&e), [&Report::Backup("HELLO".into())]);
        let e = replay("HELLO", 48_000, true, &[]);
        assert_eq!(
            receipts(&e),
            [&Report::Message("HELLO".into()), &Report::DuplicateBackup]
        );
        // Drop four seconds of both copies, leaving no intact frame.
        let second = (seconds(5) * 100.0).round() as usize;
        let e = replay(
            "HELLO",
            48_000,
            true,
            &[360..760, second + 360..second + 760],
        );
        assert!(receipts(&e).is_empty());
    }

    #[test]
    fn different_missing_parts_across_passes_recover_one_exact_long_message() {
        use crate::parts::{HEADER, SIZE};
        // Split the three UTF-8 bytes for the cup across two frames.
        let text = format!("{}☕{}", "a".repeat(SIZE - 1), "b".repeat(71));
        assert_eq!(text.len(), 105);
        let round = (crate::send_seconds(text.len(), true) * 50.0).round() as usize;
        let frame = (seconds(SIZE + HEADER) * 100.0).round() as usize;
        let second_gap = round + frame + 400;
        let events = replay(
            &text,
            48_000,
            true,
            &[400..800, second_gap..second_gap + 400],
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, Event::InputGap))
                .count(),
            2
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Heard(Report::Parts(3, 4))))
        );
        let messages: Vec<_> = events
            .into_iter()
            .filter_map(|e| match e {
                Event::Heard(Report::Message(s) | Report::Backup(s)) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(messages, [text]);
    }

    #[test]
    fn intentional_repeat_is_a_new_message() {
        let listener = Listener::default();
        let now = Instant::now();
        let interval = Duration::from_secs_f32(seconds(5));
        for sent in [now, now + 2 * interval] {
            let primary = listener.delivery(Report::Message("HELLO".into()), sent);
            assert_eq!(primary, Report::Message("HELLO".into()));
            assert_eq!(
                listener.delivery(Report::Backup("HELLO".into()), sent + interval),
                Report::DuplicateBackup
            );
        }
        assert_eq!(
            listener.delivery(Report::Backup("HELLO".into()), now + 5 * interval),
            Report::Backup("HELLO".into())
        );
    }

    #[test]
    fn full_capture_queue_reports_the_exact_missing_samples() {
        let (queue, mut ready) = RingBuffer::new(1);
        let mut capture = Capture {
            queue,
            current: Block::at(0),
            rate: 48_000,
            previous: None,
        };
        capture.input(
            StreamInstant::from_millis(0),
            false,
            std::iter::repeat_n(0.0, BLOCK * 3),
        );
        let first = ready.pop().unwrap();
        capture.input(
            StreamInstant::from_millis(16),
            false,
            std::iter::repeat_n(0.0, BLOCK),
        );
        assert_eq!(
            ready.pop().unwrap().offset - (first.offset + first.len as u64),
            (2 * BLOCK) as u64
        );
    }
}

#[cfg(test)]
mod speed_trials;
