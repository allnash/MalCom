//! The tested ggwave dual-tone profile, carrying native Scope part frames.
use crate::{Role, parts, protocol};
use ggwave_rs::{GgWave, ProtocolId::*, ffi};
use std::sync::{Mutex, Once};

const RATE: usize = 48_000;
const FFT: usize = 1024;
const TONES: usize = 32;
const MARKER_FRAMES: usize = 16;

/// The two-tone modem uses 32 adjacent frequencies on a fixed 48 kHz FFT grid.
/// Store the bin so two devices tuned to the same value use identical tones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Band(u16);

impl Band {
    pub const AUDIBLE: Self = Self(24);
    pub const ULTRASONIC: Self = Self(448);
    pub const STEP_HZ: f64 = RATE as f64 / FFT as f64;

    pub fn from_start_hz(hz: f64) -> Self {
        let bin = (hz / Self::STEP_HZ).round() as u16;
        Self(bin.clamp(Self::AUDIBLE.0, Self::ULTRASONIC.0))
    }

    pub fn start_hz(self) -> f64 {
        f64::from(self.0) * Self::STEP_HZ
    }

    pub fn end_hz(self) -> f64 {
        self.start_hz() + (TONES - 1) as f64 * Self::STEP_HZ
    }

    /// Whether an audio stream at `rate` can carry this band.
    pub(crate) fn fits(self, rate: u32) -> bool {
        (self.min_rate()..=96_000).contains(&rate)
    }

    pub(crate) fn min_rate(self) -> u32 {
        if self.end_hz() + Self::STEP_HZ <= 44_100.0 / 2.0 {
            44_100
        } else {
            48_000
        }
    }
}

impl std::fmt::Display for Band {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:.0}–{:.0} Hz", self.start_hz(), self.end_hz())
    }
}

// Late listeners and reconnects depend on the original backup schedule.
pub(super) const BACKUP_GUARD_MS: usize = 250;

// ggwave's C API keeps a process-wide instance table and protocol settings.
// No native operations take place on the OS audio callback thread.
static NATIVE: Mutex<()> = Mutex::new(());
static CONFIGURE: Once = Once::new();

struct Modem {
    instance: Option<GgWave>,
}

impl Modem {
    fn open(rate: u32, role: Role, band: Band) -> Result<Self, String> {
        if !(band.min_rate()..=96_000).contains(&rate) {
            return Err(format!(
                "Two-tone audio needs a {}–96000 Hz stream.",
                band.min_rate()
            ));
        }
        let _lock = NATIVE.lock().unwrap();
        CONFIGURE.call_once(|| {
            for protocol in [
                GGWAVE_PROTOCOL_AUDIBLE_NORMAL,
                GGWAVE_PROTOCOL_AUDIBLE_FAST,
                GGWAVE_PROTOCOL_AUDIBLE_FASTEST,
                GGWAVE_PROTOCOL_ULTRASOUND_NORMAL,
                GGWAVE_PROTOCOL_ULTRASOUND_FAST,
                GGWAVE_PROTOCOL_ULTRASOUND_FASTEST,
                GGWAVE_PROTOCOL_DT_NORMAL,
                GGWAVE_PROTOCOL_DT_FAST,
                GGWAVE_PROTOCOL_MT_NORMAL,
                GGWAVE_PROTOCOL_MT_FAST,
                GGWAVE_PROTOCOL_MT_FASTEST,
            ] {
                ggwave_rs::set_rx_protocol_enabled(protocol, false);
                ggwave_rs::set_tx_protocol_enabled(protocol, false);
            }
            unsafe {
                ffi::ggwave_setLogFile(std::ptr::null_mut());
            }
        });
        // ggwave copies the protocol tables into each new instance. Select its
        // band under the same lock as construction, including on a mic reopen.
        let first_bin = i32::from(band.0);
        unsafe {
            ffi::ggwave_rxProtocolSetFreqStart(GGWAVE_PROTOCOL_DT_FASTEST, first_bin);
            ffi::ggwave_txProtocolSetFreqStart(GGWAVE_PROTOCOL_DT_FASTEST, first_bin);
        }
        let mut params = ggwave_rs::default_parameters();
        match role {
            Role::Sender => {
                params.sampleRateOut = rate as f32;
                params.operatingMode = ggwave_rs::GGWAVE_OPERATING_MODE_TX;
            }
            Role::Listener => {
                params.sampleRateInp = rate as f32;
                params.operatingMode = ggwave_rs::GGWAVE_OPERATING_MODE_RX;
            }
        }
        GgWave::new(params)
            .map(|instance| Self {
                instance: Some(instance),
            })
            .map_err(|e| e.to_string())
    }
}

impl Drop for Modem {
    fn drop(&mut self) {
        let _lock = NATIVE.lock().unwrap();
        drop(self.instance.take());
    }
}

pub(crate) struct Receiver {
    modem: Modem,
    pub(super) band: Band,
    buffer: Vec<f32>,
    frame_numerator: usize,
    remainder: usize,
}

impl Receiver {
    pub fn new(rate: u32, band: Band) -> Result<Self, String> {
        let modem = Modem::open(rate, Role::Listener, band)?;
        let frame_numerator = FFT * rate as usize;
        Ok(Self {
            modem,
            band,
            buffer: Vec::with_capacity(frame_numerator.div_ceil(RATE)),
            frame_numerator,
            remainder: 0,
        })
    }

    // Capture hands us at most 256 samples. Feed the native detector complete
    // FFT blocks, including across callback and padded-gap boundaries.
    pub fn decode(
        &mut self,
        samples: &[f32],
        parts: &parts::Assemblies,
    ) -> Option<protocol::Report> {
        // At 88.2 kHz one modem frame spans 1881.6 microphone samples.
        // Carry the fraction forward so successive FFT boundaries stay on time.
        let numerator = self.frame_numerator + self.remainder;
        let block_size = numerator / RATE;
        let take = samples.len().min(block_size - self.buffer.len());
        self.buffer.extend_from_slice(&samples[..take]);
        if self.buffer.len() != block_size {
            return None;
        }
        self.remainder = numerator % RATE;
        let packet = {
            let _lock = NATIVE.lock().unwrap();
            self.modem
                .instance
                .as_ref()
                .unwrap()
                .decode(bytemuck::cast_slice(&self.buffer))
        };
        self.buffer.clear();
        self.buffer.extend_from_slice(&samples[take..]);
        match packet {
            Ok(Some(bytes)) => Some(protocol::read_part_frame(&bytes, parts)),
            Ok(None) => None,
            Err(_) => Some(protocol::Report::Damaged),
        }
    }
}

// Advancing several consecutive frames too far lets a fixed dropout erase the
// following marker as well. Limit the total time removed from a multipart pass.
pub(super) fn primary_guard(bytes: usize) -> usize {
    if bytes <= parts::SIZE {
        return 40;
    }
    BACKUP_GUARD_MS - 100.min(400 / bytes.div_ceil(parts::SIZE))
}

fn part_seconds(data_len: usize, guard_ms: usize) -> f32 {
    let wire_len = data_len + parts::HEADER + 7;
    // ggwave variable length: two 16-frame markers, 3 coded length bytes,
    // Reed–Solomon parity and three FFT frames per byte in DT Fastest.
    let parity = 4.max(2 * (wire_len / 5));
    let frames = 2 * MARKER_FRAMES + 3 * (3 + wire_len + parity);
    frames as f32 * FFT as f32 / RATE as f32 + guard_ms as f32 / 1000.0
}

pub fn seconds(bytes: usize, backup: bool) -> f32 {
    let guard = if backup {
        BACKUP_GUARD_MS
    } else {
        primary_guard(bytes)
    };
    let full = bytes / parts::SIZE;
    let tail = bytes % parts::SIZE;
    let mut pass = full as f32 * part_seconds(parts::SIZE, guard);
    if tail != 0 {
        pass += part_seconds(tail, guard);
    }
    pass * if backup { 2.0 } else { 1.0 }
}

fn has_recovery(band: Band, bytes: usize, backup: bool) -> bool {
    band == Band::AUDIBLE && backup && bytes > parts::SIZE
}

pub(crate) fn scheduled_seconds(band: Band, bytes: usize, backup: bool) -> f32 {
    let copies = seconds(bytes, backup);
    if has_recovery(band, bytes, backup) {
        copies + part_seconds(parts::SIZE, BACKUP_GUARD_MS)
    } else {
        copies
    }
}

pub(crate) struct Waveform {
    pub samples: Vec<f32>,
    pub backup_at: Option<usize>,
}

pub fn waveform(text: &str, rate: u32, backup: bool, band: Band) -> Result<Waveform, String> {
    let recovery = has_recovery(band, text.len(), backup);
    let mut frames = protocol::part_frames(text, recovery)?;
    let parity = if recovery { frames.pop() } else { None };
    let mut samples = render(
        band,
        &frames,
        rate,
        backup,
        primary_guard(text.len()),
        BACKUP_GUARD_MS,
    )?;
    let backup_at = backup.then_some(samples.len() / 2);
    if let Some(frame) = parity {
        samples.extend(render(
            band,
            &[frame],
            rate,
            false,
            BACKUP_GUARD_MS,
            BACKUP_GUARD_MS,
        )?);
    }
    Ok(Waveform { samples, backup_at })
}

// Use the same protected frames for matched guard-time trials.
pub(super) fn render(
    band: Band,
    frames: &[Vec<u8>],
    rate: u32,
    backup: bool,
    guard_ms: usize,
    backup_guard_ms: usize,
) -> Result<Vec<f32>, String> {
    let modem = Modem::open(rate, Role::Sender, band)?;
    let bytes: usize = frames.iter().map(|f| f.len() - parts::HEADER - 7).sum();
    let mut samples = Vec::with_capacity((seconds(bytes, backup) * rate as f32).ceil() as usize);
    let edge = rate as usize * guard_ms / 2000;
    let mut ranges = Vec::with_capacity(frames.len());
    for frame in frames {
        let pcm = {
            let _lock = NATIVE.lock().unwrap();
            modem
                .instance
                .as_ref()
                .unwrap()
                .encode(frame, GGWAVE_PROTOCOL_DT_FASTEST, 5)
        }
        .map_err(|e| format!("Two-tone encoding failed: {e}"))?;
        // Split the inter-frame guard to give the first and last
        // markers room at the edges of the speaker stream.
        samples.resize(samples.len() + edge, 0.0);
        let start = samples.len();
        let (floats, trailing) = pcm.as_chunks::<4>();
        debug_assert!(trailing.is_empty());
        samples.extend(floats.iter().copied().map(f32::from_ne_bytes));
        if band == Band::AUDIBLE {
            // ggwave divides marker amplitude among 16 tones but data among two.
            // Bring the markers up 12 dB while retaining the original data level.
            let marker_len = (MARKER_FRAMES * FFT * rate as usize) / RATE;
            let packet = &mut samples[start..];
            let (start_marker, rest) = packet.split_at_mut(marker_len);
            let end_at = rest.len() - marker_len;
            for sample in start_marker.iter_mut().chain(&mut rest[end_at..]) {
                *sample *= 4.0;
            }
        }
        ranges.push(start..samples.len());
        samples.resize(samples.len() + edge, 0.0);
    }
    if backup {
        let backup_edge = rate as usize * backup_guard_ms / 2000;
        // Return the time saved on the primary before starting the backup.
        // Each backup marker then lands at exactly its original sample offset.
        samples.resize(samples.len() + 2 * (backup_edge - edge) * frames.len(), 0.0);
        for frame in ranges {
            samples.resize(samples.len() + backup_edge, 0.0);
            samples.extend_from_within(frame);
            samples.resize(samples.len() + backup_edge, 0.0);
        }
    }
    Ok(samples)
}
