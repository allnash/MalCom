//! One 22 kHz carrier. Each byte has its own timing marker so laptop clocks can drift.
use crate::parts;
pub const CARRIER: f64 = 22_000.0;
pub const MAX_BYTES: usize = 240;
const SYNC: [u8; 2] = [0xa7, 0x53];
const BACKUP_SYNC: u8 = !SYNC[1];
const PART_SYNC: u8 = 0x69;
const MAX_ERASED_BITS: usize = 8;
const CHIP_MS: usize = 60;
const CHIPS_PER_BYTE: usize = 24;
const GUARD: usize = 12; // 720 ms between transmissions resets an interrupted frame.
const WINDOWS_PER_CHIP: usize = CHIP_MS / 20;

pub fn seconds(len: usize) -> f32 {
    ((len + 7) * CHIPS_PER_BYTE + 2 * GUARD) as f32 * CHIP_MS as f32 / 1000.0
}

pub fn send_seconds(len: usize, backup: bool) -> f32 {
    if !backup {
        return seconds(len);
    }
    if len <= parts::SIZE {
        return 2.0 * seconds(len);
    }
    let full = len / parts::SIZE;
    let tail = len % parts::SIZE;
    let mut round = full as f32 * seconds(parts::SIZE + parts::HEADER);
    if tail > 0 {
        round += seconds(tail + parts::HEADER);
    }
    2.0 * round
}

fn wire_packet(sync: u8, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![SYNC[0], sync, payload.len() as u8];
    bytes.extend(payload);
    let checksum = crc32fast::hash(&bytes[2..]);
    bytes.extend(checksum.to_be_bytes());
    bytes
}

fn validate(text: &str) -> Result<(), String> {
    if text.is_empty() || text.len() > MAX_BYTES {
        return Err(format!("Enter 1–{MAX_BYTES} UTF-8 bytes."));
    }
    Ok(())
}

fn packet(text: &str) -> Result<Vec<u8>, String> {
    validate(text)?;
    Ok(wire_packet(SYNC[1], text.as_bytes()))
}

pub(crate) fn part_frames(text: &str, recovery: bool) -> Result<Vec<Vec<u8>>, String> {
    validate(text)?;
    Ok(parts::encode(text.as_bytes(), recovery)
        .iter()
        .map(|p| wire_packet(PART_SYNC, p))
        .collect())
}

/// A modem packet is one complete Scope frame. Check its boundaries before
/// handing any bytes to the same CRC and assembly logic used by the pulse reader.
pub(crate) fn read_part_frame(frame: &[u8], parts: &parts::Assemblies) -> Report {
    if !frame.starts_with(&[SYNC[0], PART_SYNC])
        || frame.len() < 7
        || !(parts::HEADER + 1..=parts::HEADER + parts::SIZE).contains(&usize::from(frame[2]))
        || frame.len() != usize::from(frame[2]) + 7
    {
        return Report::Damaged;
    }
    let mut reader = PacketReader {
        parts: parts.clone(),
        ..Default::default()
    };
    let (last, prefix) = frame.split_last().unwrap();
    for &b in prefix {
        reader.byte(b, 0);
    }
    reader.byte(*last, 0).unwrap_or(Report::Damaged)
}

pub struct Transmission {
    chips: Vec<bool>,
    chip_len: usize,
    fade: usize,
    position: usize,
    rate: u32,
}

impl Transmission {
    #[cfg(test)]
    pub fn new(text: &str, rate: u32) -> Result<Self, String> {
        Self::with_backup(text, rate, false)
    }

    pub fn with_backup(text: &str, rate: u32, backup: bool) -> Result<Self, String> {
        let mut bytes = packet(text)?;
        let mut chips = Vec::new();
        if backup && text.len() > parts::SIZE {
            for frame in part_frames(text, false)? {
                Self::append_frame(&mut chips, &frame);
            }
            chips.extend_from_within(..);
        } else {
            Self::append_frame(&mut chips, &bytes);
            if backup {
                bytes[1] = BACKUP_SYNC;
                Self::append_frame(&mut chips, &bytes);
            }
        }
        Ok(Self {
            chips,
            chip_len: (rate as usize * CHIP_MS + 500) / 1000,
            fade: rate as usize * 8 / 1000,
            position: 0,
            rate,
        })
    }

    fn append_frame(chips: &mut Vec<bool>, bytes: &[u8]) {
        chips.resize(chips.len() + GUARD, false);
        for &byte in bytes {
            chips.extend([true, true, true, true, false, false]);
            for shift in (0..8).rev() {
                let bit = (byte >> shift) & 1 != 0;
                chips.extend([bit, !bit]);
            }
            chips.extend([false, false]);
        }
        chips.resize(chips.len() + GUARD, false);
    }

    pub fn backup_sample(&self, backup: bool) -> Option<usize> {
        backup.then(|| self.chips.len() / 2 * self.chip_len)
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
    Backup(String),
    DuplicateBackup,
    Parts(usize, usize),
    Damaged,
}

#[derive(Default)]
struct PacketReader {
    bytes: Vec<u8>,
    erased: Vec<(usize, u8)>,
    parts: parts::Assemblies,
}

impl PacketReader {
    fn reset(&mut self) -> Option<Report> {
        let partial = self.bytes.len() >= SYNC.len();
        self.bytes.clear();
        self.erased.clear();
        partial.then_some(Report::Damaged)
    }

    fn in_payload(&self) -> bool {
        self.bytes.len() >= 3 && self.bytes.len() < 3 + usize::from(self.bytes[2])
    }

    fn byte(&mut self, b: u8, unknown: u8) -> Option<Report> {
        let n = self.bytes.len();
        if unknown != 0 {
            if !self.in_payload()
                || self.erased.len() + unknown.count_ones() as usize > MAX_ERASED_BITS
            {
                return self.reset();
            }
            for bit in 0..8 {
                if unknown & (1 << bit) != 0 {
                    self.erased.push((n, 1 << bit));
                }
            }
        }
        if n < SYNC.len() && b != SYNC[n] && !(n == 1 && matches!(b, BACKUP_SYNC | PART_SYNC)) {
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
        let msg = match self.verified_payload(end) {
            Some(payload) if self.bytes[1] == PART_SYNC => self.parts.accept(&payload),
            Some(payload) => match String::from_utf8(payload) {
                Ok(text) if self.bytes[1] == BACKUP_SYNC => Report::Backup(text),
                Ok(text) => Report::Message(text),
                Err(_) => Report::Damaged,
            },
            None => Report::Damaged,
        };
        self.reset();
        Some(msg)
    }

    // Only vary bits the demodulator actually marked as missing. The entire
    // received CRC must match and there must be exactly one reconstruction.
    fn verified_payload(&mut self, end: usize) -> Option<Vec<u8>> {
        let expected = u32::from_be_bytes(self.bytes[end..].try_into().ok()?);
        let mut result = None;
        for assignment in 0..(1usize << self.erased.len()) {
            for (i, &(index, mask)) in self.erased.iter().enumerate() {
                let byte = &mut self.bytes[index];
                if assignment & (1 << i) != 0 {
                    *byte |= mask;
                } else {
                    *byte &= !mask;
                }
            }
            if crc32fast::hash(&self.bytes[2..end]) == expected {
                if result.is_some() {
                    return None;
                }
                result = Some(self.bytes[3..end].to_vec());
            }
        }
        result
    }
}

// Each candidate covers the previous byte's two quiet chips, the six-chip
// marker and the sixteen data chips. Compare adjacent marks and gaps in dB.
const FRAME_WINDOWS: usize = CHIPS_PER_BYTE * WINDOWS_PER_CHIP;
const ALIGNMENT_SEARCH: usize = 4;
// Fixed-background and rolling-background window scores precede the full-chip score.
const FULL_CHIP: usize = 2;

#[derive(Default)]
pub struct Reader {
    history: [std::collections::VecDeque<f64>; 3],
    clock: usize,
    next_search: usize,
    pick_at: usize,
    best: Option<(u8, u8, f64, usize)>,
    quiet: usize,
    packet: PacketReader,
}

fn median3(chip: &[f64; WINDOWS_PER_CHIP]) -> f64 {
    chip[0].max(chip[1]).min(chip[0].min(chip[1]).max(chip[2]))
}

fn candidate(window: &[f64], allow_erasures: bool, integrated: bool) -> Option<(u8, u8, f64)> {
    let mut chips = [0.0; CHIPS_PER_BYTE];
    for (level, samples) in chips
        .iter_mut()
        .zip(window.as_chunks::<WINDOWS_PER_CHIP>().0)
    {
        // A sliding full-chip measurement ends at the last window of the chip.
        *level = if integrated {
            samples[2]
        } else {
            median3(samples)
        };
    }
    let marks = &chips[2..6];
    let gaps = [chips[0], chips[1], chips[6], chips[7]];
    let mark_mean = marks.iter().sum::<f64>() / 4.0;
    let gap_mean = gaps.iter().sum::<f64>() / 4.0;
    let contrast = mark_mean - gap_mean;
    if integrated {
        // Use all four known marks and gaps as a local reference. A single
        // faded mark or echo in a gap can otherwise reject an entire byte.
        let midpoint = (mark_mean + gap_mean) / 2.0;
        if mark_mean < 6.0
            || contrast < 6.0
            || marks.iter().filter(|&&v| v > midpoint).count() < 3
            || gaps.iter().filter(|&&v| v < midpoint).count() < 3
        {
            return None;
        }
    } else {
        let weakest = marks.iter().copied().fold(f64::INFINITY, f64::min);
        let loudest_gap = gaps.into_iter().fold(f64::NEG_INFINITY, f64::max);
        if weakest < 8.0 || contrast < 8.0 || weakest - loudest_gap < 3.0 {
            return None;
        }
    }
    let mut byte = 0;
    let mut unknown = 0;
    let mut data_contrast = 0.0;
    let (min_difference, min_peak) = if integrated { (2.5, 4.0) } else { (4.0, 7.0) };
    for bit in chips[8..].as_chunks::<2>().0 {
        let difference = bit[0] - bit[1];
        let weak = difference.abs() < min_difference || bit[0].max(bit[1]) < min_peak;
        if weak && !allow_erasures && (!integrated || difference.abs() < 1.0) {
            return None;
        }
        unknown = (unknown << 1) | u8::from(weak);
        byte = (byte << 1) | u8::from(difference > 0.0);
        data_contrast += difference.abs() / 8.0;
    }
    if !allow_erasures && unknown != 0 {
        // When the byte has clear timing and at least six strong pairs, keep
        // the measured polarity of the remaining pairs. No bits in the
        // header or checksum are searched by the erasure repair.
        if unknown.count_ones() > 2 || data_contrast < 6.0 {
            return None;
        }
        unknown = 0;
    }
    Some((byte, unknown, contrast + data_contrast))
}

impl Reader {
    pub fn with_parts(parts: parts::Assemblies) -> Self {
        Self {
            packet: PacketReader {
                parts,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    pub fn discontinuity(&mut self) {
        *self = Self::with_parts(self.packet.parts.clone());
    }

    /// Compare timing offsets around a candidate, including all eight data bits.
    /// An echo can move the apparent end of a single pulse by several windows.
    pub fn window(&mut self, scores: [f64; 3]) -> Option<Report> {
        self.clock += 1;
        let db = scores.map(|s| (20.0 * s.log10()).clamp(-30.0, 80.0));
        for (history, level) in self.history.iter_mut().zip(db) {
            if history.len() == FRAME_WINDOWS {
                history.pop_front();
            }
            history.push_back(level);
        }
        self.quiet = if db.iter().all(|&v| v < 8.0) {
            self.quiet + 1
        } else {
            0
        };
        if self.quiet == 22 {
            self.best = None;
            return self.packet.reset();
        }
        if self.clock < self.next_search || self.history[0].len() < FRAME_WINDOWS {
            return None;
        }
        let allow_erasures = self.packet.in_payload() && self.clock <= self.next_search + 14;
        for (index, history) in self.history.iter_mut().enumerate() {
            let Some((byte, unknown, quality)) = candidate(
                history.make_contiguous(),
                allow_erasures,
                index == FULL_CHIP,
            ) else {
                continue;
            };
            if self.best.is_none() {
                self.pick_at = self.clock + ALIGNMENT_SEARCH;
            }
            if self.best.is_none_or(|(_, mask, q, _)| {
                let erased = unknown.count_ones();
                erased < mask.count_ones() || (erased == mask.count_ones() && quality > q)
            }) {
                self.best = Some((byte, unknown, quality, self.clock));
            }
        }
        if self.clock >= self.pick_at
            && let Some((b, unknown, _, time)) = self.best.take()
        {
            self.next_search = time + FRAME_WINDOWS - 7;
            return self.packet.byte(b, unknown);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meter::Meter;

    #[test]
    fn fast_receipts_require_an_exact_frame_and_both_checksums() {
        let store = parts::Assemblies::default();
        let frame = part_frames("HELLO", false).unwrap().remove(0);
        let mut wrong_sync = frame.clone();
        wrong_sync[1] = BACKUP_SYNC;
        let mut bad_crc = frame.clone();
        *bad_crc.last_mut().unwrap() ^= 1;
        // Recompute the outer CRC after damaging the whole-message checksum.
        let mut payload = frame[3..frame.len() - 4].to_vec();
        payload[4] ^= 1;
        for damaged in [
            wrong_sync,
            bad_crc,
            wire_packet(PART_SYNC, &payload),
            frame[..frame.len() - 1].to_vec(),
            frame.repeat(2),
        ] {
            assert_eq!(read_part_frame(&damaged, &store), Report::Damaged);
        }
        assert_eq!(
            read_part_frame(&frame, &store),
            Report::Message("HELLO".into())
        );
        assert_eq!(read_part_frame(&frame, &store), Report::DuplicateBackup);
    }

    #[test]
    fn fast_multipart_microphone_capture_delivers_one_exact_message() {
        let capture = match std::env::var_os("MALCOM_FAST_CAPTURE") {
            Some(path) => std::fs::read_to_string(path).expect("read microphone frame capture"),
            None => include_str!("../tests/data/fast-multipart.hex").to_owned(),
        };
        let expected = "The microphone recovered this longer message in four pieces. Café is open. Meet by the window at midday.";
        let mut reader = PacketReader::default();
        let mut messages = Vec::new();
        for line in capture
            .lines()
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            assert!(line.is_ascii() && line.len().is_multiple_of(2));
            reader.reset();
            for i in (0..line.len()).step_by(2) {
                let b = u8::from_str_radix(&line[i..i + 2], 16).expect("hex frame byte");
                if let Some(Report::Message(s) | Report::Backup(s)) = reader.byte(b, 0) {
                    messages.push(s);
                }
            }
        }
        assert_eq!(messages, [expected]);
        println!("Verified one message: {:?}", messages[0]);
    }

    #[test]
    fn late_microphone_calibration_preserves_a_part_on_the_recorded_mac_link() {
        let mut initial = Reader::default();
        let mut adaptive = Reader::default();
        let mut original = Vec::new();
        let mut repaired = Vec::new();
        for pair in include_str!("../tests/data/late-microphone.tsv")
            .lines()
            .filter(|s| !s.starts_with('#'))
            .flat_map(str::split_whitespace)
        {
            let (a, b) = pair.split_once(',').unwrap();
            let power = |s: &str| 10.0f64.powf(s.parse::<f64>().unwrap() / 20.0);
            original.extend(initial.window([power(a), power(a), 0.0]));
            repaired.extend(adaptive.window([power(a), power(b), 0.0]));
        }
        assert!(!original.iter().any(|r| matches!(r, Report::Parts(..))));
        assert_eq!(repaired, [Report::Receiving(42), Report::Parts(1, 4)]);
    }

    #[test]
    fn full_chip_measurements_read_a_weak_frame_recorded_on_the_mac() {
        let mut reader = Reader::default();
        let mut reports = Vec::new();
        for sample in include_str!("../tests/data/weak-classic-microphone.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .flat_map(str::split_whitespace)
        {
            let mut levels = sample.split(',').map(|v| v.parse::<f64>().unwrap());
            let scores = std::array::from_fn(|_| 10.0_f64.powf(levels.next().unwrap() / 20.0));
            reports.extend(reader.window(scores));
        }
        assert_eq!(
            reports,
            [Report::Receiving(4), Report::Message("Río".into())]
        );
    }

    #[test]
    fn listener_calibrating_on_the_carrier_still_recovers_the_next_frame() {
        let rate = 48_000;
        let mut meter = Meter::new(rate, Default::default());
        for i in 0..2 * rate {
            let phase = (f64::from(i) * CARRIER / f64::from(rate)).fract();
            let carrier = 0.05 * (2.0 * malcom_waveform::shape_value("sine", phase) - 1.0);
            meter.sample(carrier as f32);
        }
        let mut wave = Transmission::new("HELLO", rate).unwrap();
        let mut reports = Vec::new();
        while let Some(x) = wave.next_sample() {
            reports.extend(meter.sample(x));
        }
        assert_eq!(reports.last(), Some(&Report::Message("HELLO".into())));
    }

    #[test]
    fn short_fade_in_payload_preserves_exact_text() {
        let rate = 48_000;
        let mut meter = Meter::new(rate, Default::default());
        for _ in 0..2 * rate {
            meter.sample(0.0);
        }
        let mut wave = Transmission::new("HELLO", rate).unwrap();
        // Erase both halves of two data bits inside the second payload byte.
        let chip = GUARD + 4 * CHIPS_PER_BYTE + 6 + 4;
        let fade = chip * wave.chip_len..(chip + 4) * wave.chip_len;
        let mut messages = Vec::new();
        for (i, x) in std::iter::from_fn(|| wave.next_sample()).enumerate() {
            if let Some(Report::Message(text)) =
                meter.sample(if fade.contains(&i) { 0.0 } else { x })
            {
                messages.push(text);
            }
        }
        assert_eq!(messages, ["HELLO"]);
    }

    #[test]
    fn utf8_pcm_round_trip_after_silence() {
        let text = "Café ☕";
        let rate = 48_000;
        let mut meter = Meter::new(rate, Default::default());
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
    fn classic_reads_weak_pulses_with_noise_clock_drift_and_an_echo() {
        let text = "Café";
        for (rate, seed) in [(48_000, 17u32), (48_000, 83), (48_019, 199), (96_000, 307)] {
            // Independent clocks and an arbitrary start within a microphone window.
            let mut wave = Transmission::new(text, rate + rate / 16_000).unwrap();
            let lead = 2 * rate as usize + 7 * seed as usize;
            let clean: Vec<_> = std::iter::repeat_n(0.0, lead)
                .chain(std::iter::from_fn(|| wave.next_sample()))
                .collect();
            let delay = (0.00694 * f64::from(rate)).round() as usize;
            for gain in [0.032, 0.0] {
                let mut meter = Meter::new(rate, Default::default());
                let mut random = seed;
                let mut received = Vec::new();
                for (i, &direct) in clean.iter().enumerate() {
                    random = random.wrapping_mul(1664525).wrapping_add(1013904223);
                    let noise = ((random >> 8) as f32 / 16777216.0 - 0.5) * 0.014;
                    let echo = i.checked_sub(delay).map_or(0.0, |j| clean[j]);
                    let fade = 0.8 + 0.2 * (4.0 * i as f32 / rate as f32).sin();
                    if let Some(Report::Message(s) | Report::Backup(s)) =
                        meter.sample(gain * fade * (direct + 0.35 * echo) + noise)
                    {
                        received.push(s);
                    }
                }
                if gain == 0.0 {
                    assert!(received.is_empty(), "Noise-only input, {rate} Hz");
                } else {
                    assert_eq!(received, [text], "{rate} Hz, seed {seed}");
                }
            }
        }
    }

    #[test]
    fn classic_discards_a_well_timed_frame_with_a_wrong_checksum_bit() {
        let rate = 48_000;
        let mut wave = Transmission::new("HI", rate).unwrap();
        // Reverse the final mark/gap pair. Every timing marker remains intact.
        let final_bit = wave.chips.len() - GUARD - 2 - 2;
        wave.chips.swap(final_bit, final_bit + 1);
        let mut meter = Meter::new(rate, Default::default());
        let reports: Vec<_> = std::iter::repeat_n(0.0, 2 * rate as usize)
            .chain(std::iter::from_fn(|| wave.next_sample()))
            .filter_map(|x| meter.sample(x))
            .collect();
        assert_eq!(
            reports,
            [Report::Ready, Report::Receiving(2), Report::Damaged]
        );
    }

    #[test]
    fn damaged_and_truncated_packets_allow_the_next_message() {
        let mut reader = PacketReader::default();
        let mut bad = packet("Hello").unwrap();
        bad[3] ^= 1;
        assert_eq!(
            bad.into_iter().filter_map(|b| reader.byte(b, 0)).last(),
            Some(Report::Damaged)
        );
        for b in &packet("cut short").unwrap()[..4] {
            reader.byte(*b, 0);
        }
        assert_eq!(reader.reset(), Some(Report::Damaged));
        for text in ["second message", &"x".repeat(MAX_BYTES)] {
            assert_eq!(
                packet(text)
                    .unwrap()
                    .into_iter()
                    .filter_map(|b| reader.byte(b, 0))
                    .last(),
                Some(Report::Message(text.into()))
            );
        }
        assert!(packet("").is_err());
        assert!(packet(&"é".repeat(MAX_BYTES)).is_err());
    }

    #[test]
    fn only_reconstruct_bounded_payload_erasures_with_a_matching_checksum() {
        let decode = |bytes: Vec<u8>, masks: &[(usize, u8)]| {
            let mut reader = PacketReader::default();
            bytes
                .into_iter()
                .enumerate()
                .filter_map(|(i, b)| {
                    let unknown = masks
                        .iter()
                        .find(|(index, _)| *index == i)
                        .map_or(0, |(_, m)| *m);
                    reader.byte(b ^ unknown, unknown)
                })
                .last()
        };
        let frame = packet("HELLO").unwrap();
        assert_eq!(
            decode(frame.clone(), &[(3, 0xff)]),
            Some(Report::Message("HELLO".into()))
        );
        assert_eq!(
            decode(frame.clone(), &[(3, 0xff), (4, 1)]),
            Some(Report::Damaged)
        );
        assert_eq!(decode(frame.clone(), &[(2, 1)]), Some(Report::Damaged));
        assert_eq!(
            decode(frame.clone(), &[(frame.len() - 1, 1)]),
            Some(Report::Damaged)
        );
        let mut corrupt = frame;
        *corrupt.last_mut().unwrap() ^= 1;
        assert_eq!(decode(corrupt, &[(3, 0xff)]), Some(Report::Damaged));
        assert_eq!(
            decode(wire_packet(SYNC[1], &[0xff]), &[]),
            Some(Report::Damaged)
        );
    }
}
