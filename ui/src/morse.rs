//! Reads Morse messages out of the received signal strength.
//!
//! The transmitter (firmware/morse.py) sends one message as: 10 units of low
//! power, then marks at high power (dot 1 unit, dash 3) separated by low
//! power (1 unit inside a letter, 3 between letters, 7 between words), then 10
//! units of low power. One unit is 200 ms, which is 10 packets.
//!
//! Only the received signal is used. Each packet slot is called high or low by
//! a vote of the packets that did arrive among the last seven slots, so a short
//! fade that loses packets in the middle of a dash does not cut it in pieces.
//! A stretch where nothing arrives counts as low: at low power the signal is
//! close to the receiver's limit and most packets go missing.

use std::collections::VecDeque;

const UNIT: f64 = 10.0; // packets per unit (200 ms at 50 packets per second)
const GUARD: usize = 85; // a low stretch this long (packets) is a guard, not a word gap
const MAX_TEXT: usize = 80;
const MIN_MARK: usize = 5; // a high stretch with fewer strong packets than this is a blip, not a dot

const CODES: [(&str, char); 36] = [
    (".-", 'A'), ("-...", 'B'), ("-.-.", 'C'), ("-..", 'D'), (".", 'E'), ("..-.", 'F'),
    ("--.", 'G'), ("....", 'H'), ("..", 'I'), (".---", 'J'), ("-.-", 'K'), (".-..", 'L'),
    ("--", 'M'), ("-.", 'N'), ("---", 'O'), (".--.", 'P'), ("--.-", 'Q'), (".-.", 'R'),
    ("...", 'S'), ("-", 'T'), ("..-", 'U'), ("...-", 'V'), (".--", 'W'), ("-..-", 'X'),
    ("-.--", 'Y'), ("--..", 'Z'), ("-----", '0'), (".----", '1'), ("..---", '2'),
    ("...--", '3'), ("....-", '4'), (".....", '5'), ("-....", '6'), ("--...", '7'),
    ("---..", '8'), ("----.", '9'),
];

#[derive(Default)]
pub struct Decoder {
    history: VecDeque<f64>,
    since_threshold: usize,
    /// Signal strength above this is a mark. None until enough packets have arrived.
    pub threshold: Option<f64>,
    window: VecDeque<Option<bool>>,
    high: bool,
    run: usize,
    low_before: usize,
    strong: usize,
    /// A leading guard has been seen; marks are being read.
    pub armed: bool,
    spent: bool,
    symbols: String,
    text: String,
    /// Completed messages, oldest first.
    pub messages: Vec<String>,
    /// Print why a message was given up on.
    pub verbose: bool,
    slot: u64,
    strict: bool,
    frame: Option<Result<String, ()>>,
}

impl Decoder {
    pub fn for_encrypted_frames() -> Self {
        Self { strict: true, ..Self::default() }
    }

    pub fn take_frame(&mut self) -> Option<Result<String, ()>> {
        self.frame.take()
    }

    pub fn reading(&self) -> bool {
        self.armed && (self.high || self.in_message())
    }

    /// One packet slot: the signal strength, or None for a lost packet.
    pub fn feed(&mut self, rssi: Option<f64>) {
        self.slot += 1;
        // The threshold follows the signal: 7.5 dB above the low level of the
        // last few seconds. Marks arrive at least 13 dB above the gaps, and the
        // whole signal drifts by several dB as people move, so a fixed or slowly
        // changing threshold loses marks during a fade.
        if let Some(v) = rssi {
            self.history.push_back(v);
            if self.history.len() > 150 {
                self.history.pop_front();
            }
        }
        self.since_threshold += 1;
        if self.since_threshold >= 10 && self.history.len() >= 50 {
            self.since_threshold = 0;
            let mut sorted: Vec<f64> = self.history.iter().copied().collect();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let threshold = sorted[sorted.len() / 10] + 7.5;
            // A cold receiver may calibrate during the opening low guard.
            // Count those slots only if every observed sample was low.
            if self.strict && self.threshold.is_none() && sorted.last().is_some_and(|v| *v <= threshold) {
                self.run = self.slot.saturating_sub(1).min(GUARD as u64) as usize;
            }
            self.threshold = Some(threshold);
        }
        let Some(threshold) = self.threshold else { return };

        // Vote of the packets that arrived among the last seven slots.
        self.window.push_back(rssi.map(|v| v > threshold));
        if self.window.len() > 7 {
            self.window.pop_front();
        }
        let highs = self.window.iter().filter(|b| **b == Some(true)).count();
        let lows = self.window.iter().filter(|b| **b == Some(false)).count();
        let high = match highs.cmp(&lows) {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => highs > 0 && self.high, // a tie keeps the level; silence is low
        };

        if high == self.high {
            self.run += 1;
            if high && rssi.is_some_and(|v| v > threshold) {
                self.strong += 1;
            }
            if !high && self.run >= GUARD && self.armed && self.in_message() {
                self.finish(); // trailing guard
            }
        } else if self.high && self.strong < MIN_MARK {
            // A blip, such as the spike of the heart waveform: part of the low
            // stretch around it.
            self.high = false;
            self.run += self.low_before + 1;
        } else {
            if !self.high {
                self.low_before = self.run;
                self.strong = highs; // the strong packets that started this stretch
            }
            self.run_ended();
            self.high = high;
            self.run = 1;
        }
    }

    /// The transmitter restarted or the signal was gone for a while: forget the
    /// message in progress. Finished messages are kept.
    pub fn restart(&mut self) {
        if self.strict && self.reading() {
            self.frame = Some(Err(()));
        }
        self.abort();
        self.window.clear();
        self.high = false;
        self.run = 0;
        self.low_before = 0;
        self.strong = 0;
        self.spent = false;
    }

    fn in_message(&self) -> bool {
        !self.symbols.is_empty() || !self.text.is_empty()
    }

    fn run_ended(&mut self) {
        let units = self.run as f64 / UNIT;
        if self.high {
            if !self.armed {
                return;
            }
            if units < 2.0 {
                self.symbols.push('.');
            } else if units <= 4.6 {
                self.symbols.push('-');
            } else {
                self.give_up("a mark too long for a dash"); // an ordinary waveform, not Morse
            }
            if self.symbols.len() > 6 || self.text.len() > MAX_TEXT {
                self.give_up("too many marks in one letter");
            }
        } else if self.run >= GUARD {
            // A guard. One that just closed a message does not open the next,
            // unless it lasted long enough to be two guards: the end of one
            // message and the start of another sent straight after it.
            if !self.spent || self.run >= 2 * GUARD {
                self.armed = true;
                self.symbols.clear();
                self.text.clear();
            }
            self.spent = false;
        } else if self.armed && self.in_message() {
            if units >= 2.0 {
                self.end_letter();
            }
            if units >= 5.0 {
                self.text.push(' ');
            }
        }
    }

    fn end_letter(&mut self) {
        if self.symbols.is_empty() {
            return;
        }
        let c = CODES.iter().find(|c| c.0 == self.symbols).map_or('?', |c| c.1);
        self.text.push(c);
        self.symbols.clear();
    }

    fn finish(&mut self) {
        self.end_letter();
        if self.strict {
            self.frame = Some(Ok(std::mem::take(&mut self.text)));
            self.abort();
            self.spent = true;
            return;
        }
        let text = self.text.trim().to_string();
        // A lone dot or dash is more likely a stray blip than a message.
        if self.verbose {
            println!("read {text:?} ending at slot {} (threshold {:?})", self.slot, self.threshold);
        }
        if text.chars().count() >= 2 {
            self.messages.push(text);
        }
        self.abort();
        self.spent = true;
    }

    fn give_up(&mut self, why: &str) {
        if self.strict && self.reading() {
            self.frame = Some(Err(()));
        }
        if self.verbose && self.in_message() {
            println!(
                "gave up at slot {} ({why}, run of {} packets, threshold {:?}): had {:?}",
                self.slot,
                self.run,
                self.threshold,
                self.partial()
            );
        }
        self.abort();
    }

    fn abort(&mut self) {
        self.armed = false;
        self.symbols.clear();
        self.text.clear();
    }

    /// The message being read right now, with the unfinished letter as dots and dashes.
    pub fn partial(&self) -> String {
        format!("{}{}", self.text, self.symbols)
    }
}

/// Frame duration using the guards, spaces and mark timings in firmware/morse.py.
pub fn airtime_seconds(wire: &str) -> f64 {
    let mut units = 20;
    for (w, word) in wire.split_ascii_whitespace().enumerate() {
        if w > 0 { units += 7; }
        for (i, ch) in word.chars().enumerate() {
            if i > 0 { units += 3; }
            let code = CODES.iter().find(|(_, c)| *c == ch).expect("Morse wire character").0;
            units += code.len() - 1;
            units += code.bytes().map(|s| if s == b'.' { 1 } else { 3 }).sum::<usize>();
        }
    }
    units as f64 * 0.2
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp;

    /// firmware/morse.py `encode`: one entry per unit, true for a mark.
    fn encode(message: &str) -> Vec<bool> {
        let mut units = vec![false; 10];
        for (wi, word) in message.to_uppercase().split_whitespace().enumerate() {
            if wi > 0 {
                units.extend([false; 7]);
            }
            for (li, letter) in word.chars().enumerate() {
                if li > 0 {
                    units.extend([false; 3]);
                }
                let code = CODES.iter().find(|c| c.1 == letter).unwrap().0;
                for (si, symbol) in code.chars().enumerate() {
                    if si > 0 {
                        units.push(false);
                    }
                    units.extend(if symbol == '.' { vec![true] } else { vec![true; 3] });
                }
            }
        }
        units.extend([false; 10]);
        units
    }

    /// What the receiver saw on 2026-12-13: 20 dBm arrives at about -68 dBm,
    /// 2 dBm at about -88 dBm, and most packets sent at low power are lost.
    struct Link {
        seed: u64,
        slot: usize,
    }

    impl Link {
        fn rnd(&mut self) -> f64 {
            self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.seed >> 33) as f64 / (1u64 << 31) as f64
        }

        /// One packet sent at `level` (0..1 of the 2..20 dBm range).
        fn packet(&mut self, level: f64) -> Option<f64> {
            self.slot += 1;
            let rssi = (-88.0 + 20.0 * level + 2.0 * (self.rnd() - 0.5)).round();
            let lost = if rssi < -84.0 { 0.6 } else { 0.03 };
            (self.rnd() > lost).then_some(rssi)
        }

        fn shape(&mut self, d: &mut Decoder, name: &str, secs: f64) {
            for _ in 0..(secs * dsp::RATE_HZ) as usize {
                let ph = (self.slot as f64 / dsp::RATE_HZ / dsp::period_s(name)).fract();
                let p = self.packet(dsp::shape_value(name, ph));
                d.feed(p);
            }
        }

        fn message(&mut self, d: &mut Decoder, text: &str, carrier: &str) {
            for mark in encode(text) {
                for _ in 0..10 {
                    let ph = (self.slot as f64 / dsp::RATE_HZ / dsp::period_s(carrier)).fract();
                    let level = if mark { 0.75 + 0.25 * dsp::shape_value(carrier, ph) } else { 0.0 };
                    let p = self.packet(level);
                    d.feed(p);
                }
            }
        }
    }

    #[test]
    fn simulated_encrypted_rssi_fade_then_clean_repeats() {
        use crate::encrypted::{Key, Session, seal};
        let mut key = Key::default();
        getrandom::fill(&mut key[..]).unwrap();
        let text = " Café 22! ";
        let wire = seal(&key, text).unwrap();
        let mut session = Session::default();
        session.key = Some(key);
        let mut decoder = Decoder::for_encrypted_frames();
        // Start the receiver at the opening guard, with no prior calibration.
        let units = encode(&wire);
        assert_eq!((airtime_seconds(&wire) * 5.0).round() as usize, units.len());
        assert!((airtime_seconds("HELLO WORLD") - 26.2).abs() < 1e-9);
        for attempt in 0..3 {
            for (i, mark) in units.iter().enumerate() {
                for _ in 0..10 {
                    let fade = attempt == 0 && i > units.len() / 2;
                    decoder.feed(if fade { None } else { Some(if *mark { -60.0 } else { -80.0 }) });
                    if let Some(frame) = decoder.take_frame() { session.receive(frame); }
                }
            }
            if attempt == 0 {
                assert!(session.failed && session.verified.is_empty());
            } else {
                assert!(!session.failed);
                assert_eq!(session.verified, [text]);
            }
        }
        assert!(decoder.messages.is_empty());
    }

    #[test]
    fn simulated_stream_combines_two_incomplete_radio_passes() {
        use crate::stream::{Position, Receiver, Transfer};
        let text = "  Café at the far end! ";
        let trial = Transfer::new(Position::first().unwrap(), text, None).unwrap();
        let mut decoder = Decoder::for_encrypted_frames();
        let mut rx = Receiver::default();
        for pass in 0..3 {
            for (index, part) in trial.parts.iter().enumerate() {
                let missing = index == pass % 2 || index == trial.parts.len() - 1;
                for mark in encode(part) {
                    for slot in 0..10 {
                        let rssi = if missing || slot == 4 { None } else { Some(if mark { -64.0 } else { -83.0 }) };
                        decoder.feed(rssi);
                        if let Some(Ok(frame)) = decoder.take_frame() { rx.accept(&frame, false, None); }
                    }
                }
            }
            if pass == 0 { assert!(rx.receipts.is_empty()); }
            else {
                assert_eq!(rx.receipts.len(), 1);
                assert_eq!(rx.receipts[0].text.as_bytes(), text.as_bytes());
            }
        }
    }

    #[test]
    fn simulated_persistent_radio_fades_recover_without_a_clean_copy() {
        use crate::stream::{Position, Receiver, Transfer};
        let key = crate::encrypted::Key::default();
        let text = "  Café 22! ";
        let trial = Transfer::new(Position::first().unwrap(), text, Some(&key)).unwrap();
        let mut decoder = Decoder::for_encrypted_frames();
        let mut rx = Receiver::default();
        for _ in 0..2 {
            for (index, wire) in trial.parts.iter().enumerate() {
                // Black out one whole part and the final letter of every other
                // frame (including parity), in exactly the same place each pass.
                let truncated = &wire[..wire.len()-1];
                let last_letter = encode(truncated).len() - 10 + 3;
                let mut heard = false;
                for (i, mark) in encode(wire).into_iter().enumerate() {
                    for slot in 0..10 {
                        let lost = index == 0 || i >= last_letter || slot == 4;
                        decoder.feed((!lost).then_some(if mark { -64.0 } else { -83.0 }));
                        if let Some(frame) = decoder.take_frame() {
                            assert_eq!(frame.as_deref(), Ok(truncated));
                            rx.accept(&frame.unwrap(), true, Some(&key));
                            heard = true;
                        }
                    }
                }
                assert_eq!(heard, index != 0);
            }
            assert_eq!(rx.receipts.len(), 1);
            let receipt = &rx.receipts[0];
            assert_eq!(receipt.text.as_bytes(), text.as_bytes());
            assert!(receipt.reconstructed);
            assert_eq!(receipt.repaired, trial.parts.len()-1);
        }
    }

    #[test]
    fn simulated_running_stream_buffers_a_gap_and_releases_identical_submissions_in_order() {
        use crate::stream::{Playback, Position, Receiver, Transfer};
        use std::sync::Arc;
        let key = crate::encrypted::Key::default();
        let messages = ["  Café  ", "World!", "World!"];
        let first = Arc::new(Transfer::new(Position::first().unwrap(), messages[0], Some(&key)).unwrap());
        let mut tx = Playback::default();
        assert_eq!(tx.enqueue(first.clone()), Ok(true));
        let mut command = tx.serial("I,Morse stopped").unwrap();
        let mut decoder = Decoder::for_encrypted_frames();
        let mut rx = Receiver::default();
        let mut buffered = false;
        for frame_index in 0..90 {
            if frame_index == 1 {
                for text in &messages[1..] {
                    let item = Transfer::new(tx.next_position().unwrap(), text, Some(&key)).unwrap();
                    assert_eq!(tx.enqueue(Arc::new(item)), Ok(false));
                }
            }
            let wire = command.trim_end().strip_prefix("morse ").unwrap();
            // Lose the first message entirely until both later messages are verified.
            let lost = first.parts.iter().any(|p| p == wire) && !buffered;
            tx.serial("I,morse sending");
            for mark in encode(wire) {
                for slot in 0..10 {
                    decoder.feed((!lost && slot != 4).then_some(if mark { -64.0 } else { -83.0 }));
                    if let Some(Ok(frame)) = decoder.take_frame() { rx.accept(&frame, true, Some(&key)); }
                }
            }
            if rx.gaps() == 2 {
                assert!(rx.receipts.is_empty());
                buffered = true;
            }
            command = tx.serial("I,morse complete").unwrap();
        }
        assert!(buffered && tx.active());
        assert_eq!(rx.receipts.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), messages);
    }

    #[test]
    fn reads_messages_between_ordinary_waveforms() {
        let (mut d, mut link) = (Decoder::default(), Link { seed: 7, slot: 0 });
        link.shape(&mut d, "sine", 8.0);
        link.message(&mut d, "hello world", "sine");
        link.shape(&mut d, "sine", 6.0);
        link.message(&mut d, "SOS 73", "sine");
        link.shape(&mut d, "square", 6.0);
        assert_eq!(d.messages, vec!["HELLO WORLD", "SOS 73"]);
    }

    #[test]
    fn reads_messages_sent_back_to_back() {
        let (mut d, mut link) = (Decoder::default(), Link { seed: 3, slot: 0 });
        link.shape(&mut d, "sine", 5.0);
        for _ in 0..3 {
            link.message(&mut d, "hello world", "sine");
        }
        link.shape(&mut d, "sine", 5.0);
        assert_eq!(d.messages, vec!["HELLO WORLD"; 3]);
    }

    /// 70 s recorded on 2026-12-13: our dongle receiving another one that was
    /// sending HELLO WORLD on repeat over a weak link (about 14% of packets lost).
    #[test]
    fn reads_the_recorded_real_link() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/real_morse_weak_link.txt")).unwrap();
        let mut d = Decoder::default();
        let mut last: Option<u32> = None;
        for line in text.lines() {
            let p: Vec<&str> = line.split(',').collect();
            let (seq, rssi): (u32, f64) = (p[1].parse().unwrap(), p[4].parse().unwrap());
            if let Some(l) = last {
                for _ in l + 1..seq {
                    d.feed(None); // lost packet
                }
            }
            d.feed(Some(rssi));
            last = Some(seq);
        }
        assert!(!d.messages.is_empty(), "no message read; partial {:?}", d.partial());
        for m in &d.messages {
            assert_eq!(m, "HELLO WORLD");
        }
    }

    /// 90 s recorded live on 2026-12-13 with the scope running: about 20% of
    /// packets lost, fades of a few dB lasting a second or two, and the
    /// transmitter restarted part-way through HELLO WORLD. What was sent, read
    /// from the packets' own record of their power: the cut-off HELLO WORL,
    /// then TEST, HELLO WORLD, HELLO WORLD, then a message still in progress.
    #[test]
    fn reads_the_recorded_link_with_fades_and_a_restart() {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/real_morse_fades_restart.txt")).unwrap();
        let mut d = Decoder::default();
        let mut last: Option<u32> = None;
        for line in text.lines().filter(|l| l.starts_with("D,")) {
            let p: Vec<&str> = line.split(',').collect();
            let (seq, rssi): (u32, f64) = (p[1].parse().unwrap(), p[4].parse().unwrap());
            match last {
                Some(l) if seq > l && seq - l < 200 => (l + 1..seq).for_each(|_| d.feed(None)),
                Some(_) => d.restart(),
                None => {}
            }
            d.feed(Some(rssi));
            last = Some(seq);
        }
        assert_eq!(d.messages, vec!["TEST", "HELLO WORLD", "HELLO WORLD"]);
    }

    #[test]
    fn ordinary_waveforms_are_not_messages() {
        for name in ["sine", "square", "triangle", "saw", "heart", "flat"] {
            let (mut d, mut link) = (Decoder::default(), Link { seed: 11, slot: 0 });
            link.shape(&mut d, name, 90.0);
            assert!(d.messages.is_empty(), "{name}: {:?}", d.messages);
        }
    }
}
