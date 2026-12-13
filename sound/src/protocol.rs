//! One 22 kHz carrier. Each byte has its own timing marker so laptop clocks can drift.
pub const CARRIER: f64 = 22_000.0;
pub const MAX_BYTES: usize = 240;
const SYNC: [u8; 2] = [0xa7, 0x53];
const CHIP_MS: usize = 60;
const CHIPS_PER_BYTE: usize = 24;
const GUARD: usize = 12; // 720 ms between transmissions resets an interrupted frame.
const WINDOWS_PER_CHIP: usize = CHIP_MS / 20;

pub fn seconds(len: usize) -> f32 {
    ((len + 7) * CHIPS_PER_BYTE + 2 * GUARD) as f32 * CHIP_MS as f32 / 1000.0
}

fn packet(text: &str) -> Result<Vec<u8>, String> {
    if text.is_empty() || text.len() > MAX_BYTES {
        return Err(format!("Enter 1–{MAX_BYTES} UTF-8 bytes."));
    }
    let mut bytes = Vec::from(SYNC);
    bytes.push(text.len() as u8);
    bytes.extend(text.as_bytes());
    let checksum = crc32fast::hash(&bytes[2..]);
    bytes.extend(checksum.to_be_bytes());
    Ok(bytes)
}

pub struct Transmission {
    chips: Vec<bool>,
    chip_len: usize,
    fade: usize,
    position: usize,
    rate: u32,
}

impl Transmission {
    pub fn new(text: &str, rate: u32) -> Result<Self, String> {
        let mut chips = vec![false; GUARD];
        for byte in packet(text)? {
            chips.extend([true, true, true, true, false, false]);
            for shift in (0..8).rev() {
                let bit = (byte >> shift) & 1 != 0;
                chips.extend([bit, !bit]);
            }
            chips.extend([false, false]);
        }
        chips.resize(chips.len() + GUARD, false);
        Ok(Self {
            chips,
            chip_len: (rate as usize * CHIP_MS + 500) / 1000,
            fade: rate as usize * 8 / 1000,
            position: 0,
            rate,
        })
    }

    pub fn next_sample(&mut self) -> Option<f32> {
        let chip = self.position / self.chip_len;
        let &on = self.chips.get(chip)?;
        let pos = self.position;
        self.position += 1;
        if !on {
            return Some(0.0);
        }
        let within = pos % self.chip_len;
        let mut ramp = self.fade;
        if !self.chips[chip - 1] {
            ramp = ramp.min(within);
        }
        if !self.chips[chip + 1] {
            ramp = ramp.min(self.chip_len - 1 - within);
        }
        // Raised-cosine transitions and the same sine shape the radio scope draws.
        let gain = 0.5 - 0.5 * (std::f64::consts::PI * ramp as f64 / self.fade as f64).cos();
        let phase = (pos as f64 * CARRIER / self.rate as f64).fract();
        let wave = 2.0 * malcom_waveform::shape_value("sine", phase) - 1.0;
        Some((0.05 * gain * wave) as f32)
    }
}

#[derive(Debug, PartialEq)]
pub enum Report {
    Ready,
    Receiving(usize),
    Message(String),
    Damaged,
}

#[derive(Default)]
struct PacketReader {
    bytes: Vec<u8>,
}

impl PacketReader {
    fn reset(&mut self) -> Option<Report> {
        let partial = self.bytes.len() >= SYNC.len();
        self.bytes.clear();
        partial.then_some(Report::Damaged)
    }

    fn byte(&mut self, b: u8) -> Option<Report> {
        let n = self.bytes.len();
        if n < SYNC.len() && b != SYNC[n] {
            self.bytes.clear();
            if b == SYNC[0] {
                self.bytes.push(b);
            }
            return None;
        }
        self.bytes.push(b);
        if n == 2 {
            if b == 0 || usize::from(b) > MAX_BYTES {
                return self.reset();
            }
            return Some(Report::Receiving(b.into()));
        }
        if n < 3 {
            return None;
        }
        let end = 3 + usize::from(self.bytes[2]);
        if self.bytes.len() != end + 4 {
            return None;
        }
        let crc_ok = crc32fast::hash(&self.bytes[2..end]).to_be_bytes() == self.bytes[end..];
        let msg = std::str::from_utf8(&self.bytes[3..end])
            .ok()
            .filter(|_| crc_ok)
            .map(|s| Report::Message(s.to_owned()))
            .unwrap_or(Report::Damaged);
        self.bytes.clear();
        Some(msg)
    }
}

// Each candidate covers the previous byte's two quiet chips, the six-chip
// marker and the sixteen data chips. Compare adjacent marks and gaps in dB.
const FRAME_WINDOWS: usize = CHIPS_PER_BYTE * WINDOWS_PER_CHIP;
const ALIGNMENT_SEARCH: usize = 4;

#[derive(Default)]
pub struct Reader {
    history: std::collections::VecDeque<f64>,
    clock: usize,
    next_search: usize,
    pick_at: usize,
    best: Option<(u8, f64, usize)>,
    quiet: usize,
    packet: PacketReader,
}

fn median3(chip: &[f64]) -> f64 {
    chip[0].max(chip[1]).min(chip[0].min(chip[1]).max(chip[2]))
}

fn candidate(window: &[f64]) -> Option<(u8, f64)> {
    let mut chips = [0.0; CHIPS_PER_BYTE];
    for (level, samples) in chips.iter_mut().zip(window.chunks_exact(WINDOWS_PER_CHIP)) {
        *level = median3(samples);
    }
    let marks = &chips[2..6];
    let gaps = [chips[0], chips[1], chips[6], chips[7]];
    let contrast = (marks.iter().sum::<f64>() - gaps.iter().sum::<f64>()) / 4.0;
    let weakest = marks.iter().copied().fold(f64::INFINITY, f64::min);
    let loudest_gap = gaps.into_iter().fold(f64::NEG_INFINITY, f64::max);
    if weakest < 8.0 || contrast < 8.0 || weakest - loudest_gap < 3.0 {
        return None;
    }
    let mut byte = 0;
    let mut quality = contrast;
    for bit in chips[8..].chunks_exact(2) {
        let difference = bit[0] - bit[1];
        if difference.abs() < 4.0 || bit[0].max(bit[1]) < 7.0 {
            return None;
        }
        byte = (byte << 1) | u8::from(difference > 0.0);
        quality += difference.abs() / 8.0;
    }
    Some((byte, quality))
}

impl Reader {
    /// Compare timing offsets around a candidate, including all eight data bits.
    /// An echo can move the apparent end of a single pulse by several windows.
    pub fn window(&mut self, score: f64) -> Option<Report> {
        self.clock += 1;
        let db = (20.0 * score.log10()).clamp(-30.0, 80.0);
        if self.history.len() == FRAME_WINDOWS {
            self.history.pop_front();
        }
        self.history.push_back(db);
        self.quiet = if db < 8.0 { self.quiet + 1 } else { 0 };
        if self.quiet == 22 {
            self.best = None;
            return self.packet.reset();
        }
        if self.clock < self.next_search || self.history.len() < FRAME_WINDOWS {
            return None;
        }
        if let Some((byte, quality)) = candidate(self.history.make_contiguous()) {
            if self.best.is_none() {
                self.pick_at = self.clock + ALIGNMENT_SEARCH;
            }
            if self.best.is_none_or(|(_, q, _)| quality > q) {
                self.best = Some((byte, quality, self.clock));
            }
        }
        if self.clock >= self.pick_at
            && let Some((b, _, time)) = self.best.take()
        {
            self.next_search = time + FRAME_WINDOWS - 7;
            return self.packet.byte(b);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meter::Meter;

    #[test]
    fn utf8_pcm_round_trip_after_silence() {
        let text = "Café ☕";
        let rate = 48_000;
        let mut meter = Meter::new(rate);
        let mut reports = Vec::new();
        // Offset the receiving clock relative to the sender's sample blocks.
        for _ in 0..(rate * 2 + 377) {
            reports.extend(meter.sample(0.0));
        }
        assert_eq!(reports, [Report::Ready]);
        let mut wave = Transmission::new(text, rate).unwrap();
        while let Some(v) = wave.next_sample() {
            reports.extend(meter.sample(v * 0.0001));
        }
        assert_eq!(
            reports,
            [
                Report::Ready,
                Report::Receiving(text.len()),
                Report::Message(text.to_owned())
            ]
        );
    }

    #[test]
    fn damaged_and_truncated_packets_allow_the_next_message() {
        let mut reader = PacketReader::default();
        let mut bad = packet("Hello").unwrap();
        bad[3] ^= 1;
        assert_eq!(
            bad.into_iter().filter_map(|b| reader.byte(b)).last(),
            Some(Report::Damaged)
        );
        for b in &packet("cut short").unwrap()[..4] {
            reader.byte(*b);
        }
        assert_eq!(reader.reset(), Some(Report::Damaged));
        for text in ["second message", &"x".repeat(MAX_BYTES)] {
            assert_eq!(
                packet(text)
                    .unwrap()
                    .into_iter()
                    .filter_map(|b| reader.byte(b))
                    .last(),
                Some(Report::Message(text.into()))
            );
        }
        assert!(packet("").is_err());
        assert!(packet(&"é".repeat(MAX_BYTES)).is_err());
    }
}
