//! The tested ggwave dual-tone profile, carrying native Scope part frames.
use crate::{Role, parts, protocol};
use ggwave_rs::{GgWave, ProtocolId::*, ffi};
use std::sync::{Mutex, Once};

const BIN: i32 = 448; // 21,000 Hz; the 32 tone centers end at 22,453 Hz.
const RATE: usize = 48_000;
const FFT: usize = 1024;

// ggwave's C API keeps a process-wide instance table and protocol settings.
// No native operations take place on the OS audio callback thread.
static NATIVE: Mutex<()> = Mutex::new(());
static CONFIGURE: Once = Once::new();

struct Modem {
    instance: Option<GgWave>,
}

impl Modem {
    fn open(rate: u32, role: Role) -> Result<Self, String> {
        if !(48_000..=96_000).contains(&rate) {
            return Err("Fast two-tone needs a 48–96 kHz audio stream.".into());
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
            // The binding exposes frequency overrides through the C API. Configure
            // them once before the first instance is constructed.
            unsafe {
                ffi::ggwave_setLogFile(std::ptr::null_mut());
                ffi::ggwave_rxProtocolSetFreqStart(GGWAVE_PROTOCOL_DT_FASTEST, BIN);
                ffi::ggwave_txProtocolSetFreqStart(GGWAVE_PROTOCOL_DT_FASTEST, BIN);
            }
        });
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
    buffer: Vec<f32>,
    block_size: usize,
}

impl Receiver {
    pub fn new(rate: u32) -> Result<Self, String> {
        let block_size = FFT * rate as usize / RATE;
        Ok(Self {
            modem: Modem::open(rate, Role::Listener)?,
            buffer: Vec::with_capacity(block_size),
            block_size,
        })
    }

    // Capture hands us at most 256 samples. Feed the native detector complete
    // FFT blocks, including across callback and padded-gap boundaries.
    pub fn decode(
        &mut self,
        samples: &[f32],
        parts: &parts::Assemblies,
    ) -> Option<protocol::Report> {
        let take = samples.len().min(self.block_size - self.buffer.len());
        self.buffer.extend_from_slice(&samples[..take]);
        if self.buffer.len() != self.block_size {
            return None;
        }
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

fn part_seconds(data_len: usize) -> f32 {
    let wire_len = data_len + parts::HEADER + 7;
    // ggwave variable length: two 16-frame markers, 3 coded length bytes,
    // Reed–Solomon parity and three FFT frames per byte in DT Fastest.
    let parity = 4.max(2 * (wire_len / 5));
    let frames = 32 + 3 * (3 + wire_len + parity);
    frames as f32 * FFT as f32 / RATE as f32 + 0.250
}

pub fn seconds(bytes: usize, backup: bool) -> f32 {
    let full = bytes / parts::SIZE;
    let tail = bytes % parts::SIZE;
    let mut pass = full as f32 * part_seconds(parts::SIZE);
    if tail != 0 {
        pass += part_seconds(tail);
    }
    pass * if backup { 2.0 } else { 1.0 }
}

pub fn waveform(text: &str, rate: u32, backup: bool) -> Result<Vec<f32>, String> {
    let frames = protocol::part_frames(text)?;
    let modem = Modem::open(rate, Role::Sender)?;
    let mut samples =
        Vec::with_capacity((seconds(text.len(), backup) * rate as f32).ceil() as usize);
    for frame in frames {
        let pcm = {
            let _lock = NATIVE.lock().unwrap();
            modem
                .instance
                .as_ref()
                .unwrap()
                .encode(&frame, GGWAVE_PROTOCOL_DT_FASTEST, 5)
        }
        .map_err(|e| format!("Two-tone encoding failed: {e}"))?;
        // Split the 250 ms inter-frame guard to give the first and last
        // markers room at the edges of the speaker stream.
        let guard = rate as usize / 8;
        samples.resize(samples.len() + guard, 0.0);
        let (floats, trailing) = pcm.as_chunks::<4>();
        debug_assert!(trailing.is_empty());
        samples.extend(floats.iter().copied().map(f32::from_ne_bytes));
        samples.resize(samples.len() + guard, 0.0);
    }
    if backup {
        samples.extend_from_within(..);
    }
    Ok(samples)
}
