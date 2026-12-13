//! Reads Morse messages out of the received signal strength.
//!
//! The transmitter (firmware/morse.py) sends one message as: 10 units of low
//! power, then marks at high power (dot 1 unit, dash 3) separated by low
//! power (1 unit inside a letter, 3 between letters, 7 between words), then 10
//! units of low power. One unit is 200 ms, which is 10 packets; a sender can
//! be set to 5 or 3 packets a unit instead (2 and 3.3 times as fast), says so
//! in every packet, and the decoder follows. The lengths below are for 10
//! packets and shrink in proportion.
//!
//! Only the received signal is used.
//!
//! Each packet is called strong or weak against a level that follows the
//! signal packet by packet. On the real link the whole signal swings by about
//! 10 dB within a second as people move, while a mark is 13.5 to 18 dB above a
//! gap, so a level that lags reads a gap as a mark or the other way round. A
//! key change is a jump within one packet; movement is gradual, and the level
//! follows it.
//!
//! Each packet slot is then called high or low by a vote of the packets that
//! did arrive among the last seven slots, so packets lost in the middle of a
//! dash do not cut it in pieces. A stretch where nothing arrives counts as
//! low: at low power the signal is close to the receiver's limit and most
//! packets go missing. But the guard that ends a message must also contain
//! packets actually received at the low level, at something like the rate the
//! gaps of that message delivered them, so a dropout is not taken for the end
//! of the message.
//!
//! Once four characters have been read the decoder no longer abandons the
//! message for one bad letter: the letter becomes '?' and reading goes on.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Packets per unit: the ordinary speed (200 ms at 50 packets per second),
/// and the faster ones a sender can be set to.
pub const NORMAL: usize = 10;
pub const SPEEDS: [usize; 3] = [NORMAL, 5, 3];
const UNIT: f64 = NORMAL as f64;

/// The speed this machine's dongle sends at, for working out time on the air.
static SENDING: AtomicUsize = AtomicUsize::new(NORMAL);

pub fn set_speed(unit: usize) {
    SENDING.store(if SPEEDS.contains(&unit) { unit } else { NORMAL }, Ordering::SeqCst);
}

/// Packets per unit in what this machine sends.
pub fn speed() -> usize {
    SENDING.load(Ordering::SeqCst)
}
const GUARD: usize = 85; // a low stretch this long (packets) is a guard, not a word gap
const MAX_TEXT: usize = 80;
const MIN_MARK: usize = 5; // a high stretch with fewer strong packets than this is a blip, not a dot
const STEP: f64 = 15.5; // marks arrive about this far above gaps (13.5 to 18 dB by design)
const TRACK: f64 = 0.35; // how far the level estimate moves towards each packet
const MAX_MARK: usize = 46; // a high stretch longer than this (packets) cannot be a dash
const DROPOUT: usize = 200; // silence for this long (packets) ends a message whatever else
const GUARD_SHARE: f64 = 0.3; // a guard holds at least this share of the low packets a gap usually delivers
const ESTABLISHED: usize = 4; // characters read before a bad letter no longer ends the message
const MAX_UNKNOWN: usize = 8; // more unreadable letters than this and the message is abandoned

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
    /// Packets per unit in what is being received; 0 stands for the ordinary 10.
    unit: usize,
    history: VecDeque<f64>,
    /// Where marks are arriving, in dBm; gaps arrive `STEP` below. Follows every packet.
    level: Option<f64>,
    last_rssi: f64,
    /// Signal strength above this is a mark. None until enough packets have arrived.
    pub threshold: Option<f64>,
    /// Packets received at the low level since the last mark ended.
    evidence: usize,
    /// How well gaps come through lately: slots spent in gaps between marks,
    /// and the low-level packets received in them.
    gap_slots: f64,
    gap_packets: f64,
    /// The letter being read contains something that is not a dot or a dash.
    bad_letter: bool,
    /// A silent stretch as long as a guard has just passed inside a message
    /// and was taken for a dropout. Holds the text and the unfinished letter
    /// from before it, in case it turns out to have been the end after all.
    after_silence: Option<(usize, String)>,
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

    /// The sender's speed, in packets per unit, as its packets give it. A
    /// change means a different sender or a new setting: start afresh.
    pub fn set_unit(&mut self, unit: usize) {
        let unit = if SPEEDS.contains(&unit) { unit } else { NORMAL };
        if unit != self.unit() {
            self.unit = unit;
            self.restart();
        }
    }

    pub fn unit(&self) -> usize {
        if self.unit == 0 { NORMAL } else { self.unit }
    }

    /// A length given for 10 packets a unit, at the present speed.
    fn scaled(&self, packets: usize) -> usize {
        if self.unit() == NORMAL { packets } else { (packets as f64 * self.unit() as f64 / UNIT).round().max(2.0) as usize }
    }

    /// How many slots vote on high or low. Fewer than the shortest gap has,
    /// with a packet to spare for a sender whose timing is a packet out, or
    /// two marks either side of a gap would run together.
    fn vote(&self) -> usize {
        match self.unit() {
            NORMAL => 7,
            5 => 3,
            _ => 2,
        }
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
        if let Some(v) = rssi {
            self.history.push_back(v);
            if self.history.len() > 150 {
                self.history.pop_front();
            }
            self.last_rssi = v;
        }
        if self.level.is_none() {
            if self.history.len() < 50 {
                return;
            }
            let mut sorted: Vec<f64> = self.history.iter().copied().collect();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let floor = sorted[sorted.len() / 10];
            if sorted.last().is_some_and(|v| *v <= floor + STEP / 2.0) {
                // Only one level seen so far: take it for the low one.
                self.level = Some(floor + STEP);
                // A cold receiver may calibrate during the opening low guard.
                // Count those slots only if every observed sample was low.
                if self.strict {
                    self.run = self.slot.saturating_sub(1).min(self.scaled(GUARD) as u64) as usize;
                    self.evidence = self.history.len();
                }
            } else {
                self.level = Some(sorted[sorted.len() * 9 / 10]);
            }
        }
        // Strong or weak, against the level; then the level follows the packet.
        let level = self.level.unwrap_or_default();
        let threshold = level - STEP / 2.0;
        let strong = rssi.map(|v| v > threshold);
        if let (Some(v), Some(s)) = (rssi, strong) {
            self.level = Some(level + TRACK * (if s { v } else { v + STEP } - level));
            self.evidence += usize::from(!s);
        }
        self.threshold = self.level.map(|l| l - STEP / 2.0);

        // Vote of the packets that arrived among the last seven slots (fewer when faster).
        self.window.push_back(strong);
        while self.window.len() > self.vote() {
            self.window.pop_front();
        }
        let highs = self.window.iter().filter(|b| **b == Some(true)).count();
        let lows = self.window.iter().filter(|b| **b == Some(false)).count();
        let order = if self.unit() == NORMAL {
            highs.cmp(&lows)
        } else {
            // Faster, a unit has too few packets to wait for a majority of
            // those that arrived. A missing packet is itself a sign of a gap,
            // since the low-power packets are the ones that get lost: it
            // counts as half a low one.
            let missing = self.window.len() - highs - lows;
            (2 * highs).cmp(&(2 * lows + missing))
        };
        let high = match order {
            std::cmp::Ordering::Greater => true,
            std::cmp::Ordering::Less => false,
            std::cmp::Ordering::Equal => highs > 0 && self.high, // a tie keeps the level; silence is low
        };

        if high == self.high {
            self.run += 1;
            if high && strong == Some(true) {
                self.strong += 1;
            }
            if high && self.run > self.scaled(MAX_MARK) && (self.established() || self.after_silence.is_some()) {
                // Too long for a dash. Take the present level for the low one.
                self.level = Some(self.last_rssi + STEP);
                self.window.clear();
                self.high = false;
                self.run = 1;
                self.evidence = 0;
                if let Some((len, symbols)) = self.after_silence.take() {
                    // Straight after a silent stretch: that stretch was the
                    // guard, with its packets lost, and this is the ordinary
                    // waveform resuming. The message ended before it.
                    self.text.truncate(len);
                    self.symbols = symbols;
                    self.bad_letter = false;
                    self.finish();
                } else {
                    // Inside a message: the signal rose and the level lost
                    // it. The letter this happened in is unreadable.
                    self.bad_letter = true;
                }
            }
            if !high && self.run >= self.scaled(GUARD) && self.armed && self.in_message() && (self.guard_seen() || self.run >= self.scaled(DROPOUT)) {
                // The trailing guard, or silence for so long that nothing more
                // of this message can be coming: hand over what was read.
                self.finish();
            }
        } else if self.high && self.strong < self.scaled(MIN_MARK) {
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
            if self.high {
                self.evidence = lows; // a mark has ended: count the low packets afresh
            }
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
        self.evidence = 0;
        self.bad_letter = false;
        self.spent = false;
    }

    /// A low stretch only counts as a guard if packets at the low level kept
    /// arriving in it, at something like the rate they arrive in the gaps
    /// between marks. When gaps mostly come through, a silent stretch is a
    /// dropout. When they mostly do not (a weak link loses nearly every
    /// low-power packet), silence is all a guard can look like, and two
    /// packets are enough.
    fn guard_seen(&self) -> bool {
        let usual = if self.gap_slots >= 30.0 { self.gap_packets / self.gap_slots } else { 0.4 };
        self.evidence as f64 >= (GUARD_SHARE * usual * self.run as f64).max(2.0)
    }

    /// Enough of a message has been read that it is certainly Morse.
    fn established(&self) -> bool {
        self.armed && self.text.chars().count() >= ESTABLISHED
    }

    fn in_message(&self) -> bool {
        !self.symbols.is_empty() || !self.text.is_empty()
    }

    fn run_ended(&mut self) {
        let units = self.run as f64 / self.unit() as f64;
        let guard = self.scaled(GUARD);
        if self.high {
            if !self.armed {
                return;
            }
            if units <= 4.6 {
                self.after_silence = None; // Morse goes on: the silence was a dropout
            }
            if units < 2.0 {
                self.symbols.push('.');
            } else if units <= 4.6 {
                self.symbols.push('-');
            } else if self.established() {
                self.bad_letter = true;
            } else {
                self.give_up("a mark too long for a dash"); // an ordinary waveform, not Morse
            }
            if self.symbols.len() > 6 {
                if self.established() {
                    // Two letters have run together; neither can be told.
                    self.bad_letter = true;
                    self.symbols.clear();
                } else {
                    self.give_up("too many marks in one letter");
                }
            }
            if self.text.len() > MAX_TEXT {
                self.give_up("longer than any message");
            }
        } else if self.run >= guard && self.armed && self.in_message() && !self.guard_seen() {
            // Nothing strong for as long as a guard, but hardly anything weak
            // either: a dropout inside a message. Whatever was sent in it is lost.
            self.after_silence = Some((self.text.len(), self.symbols.clone()));
            self.bad_letter = true;
            self.end_letter();
        } else if self.run >= guard {
            // A guard. One that just closed a message does not open the next,
            // unless it lasted long enough to be two guards: the end of one
            // message and the start of another sent straight after it.
            if !self.spent || self.run >= 2 * guard {
                self.armed = true;
                self.symbols.clear();
                self.text.clear();
            }
            self.spent = false;
        } else if self.armed && self.in_message() {
            // A gap between marks: remember how well its packets came through.
            self.gap_slots += self.run as f64;
            self.gap_packets += self.evidence as f64;
            if self.gap_slots > 400.0 {
                let keep = 400.0 / self.gap_slots;
                self.gap_slots *= keep;
                self.gap_packets *= keep;
            }
            if units >= 2.0 {
                self.end_letter();
            }
            if units >= 5.0 {
                self.text.push(' ');
            }
        }
    }

    fn end_letter(&mut self) {
        if self.symbols.is_empty() && !self.bad_letter {
            return;
        }
        let known = CODES.iter().find(|c| c.0 == self.symbols).map(|c| c.1);
        self.text.push(if self.bad_letter { '?' } else { known.unwrap_or('?') });
        self.symbols.clear();
        self.bad_letter = false;
        if self.text.matches('?').count() > MAX_UNKNOWN {
            self.give_up("too many unreadable letters");
        }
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
        self.bad_letter = false;
        self.after_silence = None;
    }

    /// The message being read right now, with the unfinished letter as dots and dashes.
    pub fn partial(&self) -> String {
        format!("{}{}", self.text, self.symbols)
    }
}

/// Frame duration using the guards, spaces and mark timings in firmware/morse.py.
pub fn airtime_seconds(wire: &str) -> f64 {
    airtime_seconds_at(wire, speed())
}

/// The same at a given speed, in packets per unit.
pub fn airtime_seconds_at(wire: &str, unit: usize) -> f64 {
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
    units as f64 * unit as f64 / 50.0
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

    /// One end of a simulated two-way link: its own stream going out, the
    /// other end's stream coming in, and the frame decoder in between. The
    /// dongle is stood in for by a list of Morse units and the two lines the
    /// firmware prints around a frame.
    struct End {
        tx: crate::stream::Playback,
        rx: crate::stream::Receiver,
        decoder: Decoder,
        /// The command waiting to be given to the dongle.
        command: Option<String>,
        /// The frame on the air, as units, and how far through it is.
        on_air: Vec<bool>,
        at: usize,
        /// Every frame started, in order.
        started: Vec<String>,
    }

    impl End {
        fn new() -> Self {
            Self {
                tx: Default::default(),
                rx: Default::default(),
                decoder: Decoder::for_encrypted_frames(),
                command: None,
                on_air: Vec::new(),
                at: 0,
                started: Vec::new(),
            }
        }

        fn say(&mut self, text: &str) {
            use std::sync::Arc;
            let position = self.tx.next_position().unwrap_or_else(|| crate::stream::Position::first().unwrap());
            let item = Arc::new(crate::stream::Transfer::new(position, text, None).unwrap());
            if self.tx.enqueue(item).unwrap() {
                // What `morse-stop` gets from a dongle with nothing on the air.
                self.command = self.tx.serial("I,Morse stopped");
            }
        }

        /// The power for the next unit: high for a mark, low otherwise.
        fn unit(&mut self) -> bool {
            if self.on_air.is_empty() {
                if let Some(command) = self.command.take() {
                    let frame = command.trim_end().strip_prefix("morse ").unwrap().to_string();
                    self.on_air = encode(&frame);
                    self.at = 0;
                    self.started.push(frame);
                    self.tx.serial("I,morse sending");
                }
            }
            let Some(mark) = self.on_air.get(self.at).copied() else { return false };
            self.at += 1;
            if self.at == self.on_air.len() {
                self.on_air.clear();
                self.command = self.tx.serial("I,morse complete");
            }
            mark
        }

        /// One unit of the other end's signal, as ten packet slots.
        fn hear(&mut self, mark: bool, lost: bool) {
            for slot in 0..10 {
                self.decoder.feed((!lost && slot != 4).then_some(if mark { -60.0 } else { -80.0 }));
                let Some(Ok(frame)) = self.decoder.take_frame() else { continue };
                if let Some((session, next)) = crate::stream::read_ack(&frame) {
                    self.tx.acknowledged(session, next);
                    continue;
                }
                self.rx.accept(&frame, false, None);
                if let Some(ack) = self.rx.take_ack() {
                    if let Some(command) = self.tx.send_ack(ack) {
                        self.command = Some(command);
                    }
                }
            }
        }

        fn texts(&self) -> Vec<&str> {
            self.rx.receipts.iter().map(|r| r.text.as_str()).collect()
        }
    }

    /// Both ends send and receive at once. Each sends its own messages and
    /// acknowledges the other's; a whole data frame and a whole
    /// acknowledgement are lost on the way. Every message arrives exactly
    /// once, in order, each sender learns it, and then stops repeating.
    #[test]
    fn simulated_two_way_stream_confirms_delivery_and_falls_silent() {
        let (mut a, mut b) = (End::new(), End::new());
        a.say("Hello, wörld!");
        a.say("second from A");
        b.say("from B");
        let mut silent_since = None;
        let mut said_third = false;
        for unit in 0..60_000usize {
            let (from_a, from_b) = (a.unit(), b.unit());
            // A's second frame never reaches B, and B's first acknowledgement never reaches A.
            let a_lost = a.started.len() == 2;
            let b_lost = b.started.last().is_some_and(|f| f.starts_with("RA1 ")) && b.started.iter().filter(|f| f.starts_with("RA1 ")).count() == 1;
            b.hear(from_a, a_lost);
            a.hear(from_b, b_lost);
            let all_confirmed = a.tx.delivered() == (2, 2) && b.tx.delivered() == (1, 1);
            if all_confirmed && !said_third {
                // Both have fallen silent before the next message is added.
                if a.on_air.is_empty() && b.on_air.is_empty() && a.command.is_none() && b.command.is_none() {
                    let since = *silent_since.get_or_insert(unit);
                    if unit - since > 400 {
                        said_third = true;
                        a.say("third, after a pause");
                    }
                } else {
                    silent_since = None;
                }
            }
            if said_third && a.tx.delivered() == (3, 3) && a.on_air.is_empty() && a.command.is_none() && b.on_air.is_empty() && b.command.is_none() {
                break;
            }
        }
        assert_eq!(b.texts(), ["Hello, wörld!", "second from A", "third, after a pause"]);
        assert_eq!(a.texts(), ["from B"]);
        assert_eq!(a.tx.delivered(), (3, 3), "{:?}", a.tx.status());
        assert_eq!(b.tx.delivered(), (1, 1), "{:?}", b.tx.status());
        assert!(a.tx.status().unwrap().contains("confirmed"));
        // The lost frame was sent again, and nothing was repeated without end.
        let data = |end: &End| end.started.iter().filter(|f| f.starts_with("RS1 ")).count();
        let acks = |end: &End| end.started.iter().filter(|f| f.starts_with("RA1 ")).count();
        assert!(data(&a) < 40 && data(&b) < 20, "A sent {} data frames, B {}", data(&a), data(&b));
        assert!(acks(&a) >= 1 && acks(&b) >= 2, "A sent {} acknowledgements, B {}", acks(&a), acks(&b));
        println!("A: {} data frames, {} acknowledgements; B: {} data frames, {} acknowledgements", data(&a), acks(&a), data(&b), acks(&b));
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

    /// A link at any speed: `unit` packets per Morse unit, marks and gaps lost
    /// at the given rates, and a sender whose packets come at `rate` a second
    /// while its units are timed by the clock, as the firmware's are.
    struct Paced {
        link: Link,
        unit: usize,
        lost_marks: f64,
        lost_gaps: f64,
        rate: f64,
    }

    impl Paced {
        fn packet(&mut self, d: &mut Decoder, level: f64) {
            self.link.slot += 1;
            let rssi = (-88.0 + 20.0 * level + 2.0 * (self.link.rnd() - 0.5)).round();
            let lost = if rssi < -84.0 { self.lost_gaps } else { self.lost_marks };
            let got = (self.link.rnd() > lost).then_some(rssi);
            d.set_unit(self.unit);
            d.feed(got);
        }

        fn shape(&mut self, d: &mut Decoder, name: &str, secs: f64) {
            for _ in 0..(secs * self.rate) as usize {
                let ph = (self.link.slot as f64 / self.rate / dsp::period_s(name)).fract();
                self.packet(d, dsp::shape_value(name, ph));
            }
        }

        fn message(&mut self, d: &mut Decoder, text: &str, carrier: &str) {
            let frame = encode(text);
            let unit_s = self.unit as f64 / dsp::RATE_HZ;
            let packets = (frame.len() as f64 * unit_s * self.rate) as usize;
            for k in 0..packets {
                let mark = frame[((k as f64 / self.rate) / unit_s) as usize];
                let ph = (self.link.slot as f64 / self.rate / dsp::period_s(carrier)).fract();
                self.packet(d, if mark { 0.75 + 0.25 * dsp::shape_value(carrier, ph) } else { 0.0 });
            }
        }

        /// How many of `trials` messages are read exactly.
        fn score(unit: usize, lost_marks: f64, rate: f64, trials: usize) -> usize {
            let texts = ["WHO ARE YOU", "HELLO WORLD", "SOS 73", "ID NASH", "RS1 MFRGGZDFMZTWQ2LK"];
            let mut read = 0;
            for trial in 0..trials {
                let mut paced = Paced { link: Link { seed: 1000 + trial as u64 * 7919, slot: 0 }, unit, lost_marks, lost_gaps: 0.6, rate };
                let mut d = Decoder::default();
                let text = texts[trial % texts.len()];
                paced.shape(&mut d, "sine", 4.0);
                paced.message(&mut d, text, "sine");
                paced.shape(&mut d, "sine", 4.0);
                read += usize::from(d.messages == [text]);
            }
            read
        }
    }

    #[test]
    fn faster_speeds_are_read_and_the_time_on_the_air_shrinks() {
        assert!((airtime_seconds_at("WHO ARE YOU", 10) - 24.6).abs() < 1e-9);
        assert!((airtime_seconds_at("WHO ARE YOU", 5) - 12.3).abs() < 1e-9);
        assert!((airtime_seconds_at("WHO ARE YOU", 3) - 7.38).abs() < 1e-9);
        // On a good link (3% of the marks lost) the ordinary speed reads every
        // message, also from a sender that manages only 46 packets a second.
        // The faster ones read most: nine in ten at twice the speed, and at
        // 3.3 times three in four from a steady sender.
        for (unit, rate, least) in [(10, 50.0, 40), (10, 46.0, 40), (5, 50.0, 36), (5, 46.0, 36), (3, 50.0, 30)] {
            let read = Paced::score(unit, 0.03, rate, 40);
            assert!(read >= least, "{unit} packets a unit at {rate} packets a second: {read} of 40");
        }
        // A decoder follows the sender from one speed to another.
        let mut d = Decoder::default();
        let mut paced = Paced { link: Link { seed: 5, slot: 0 }, unit: 10, lost_marks: 0.03, lost_gaps: 0.6, rate: 50.0 };
        paced.shape(&mut d, "sine", 4.0);
        paced.message(&mut d, "SLOW ONE", "sine");
        paced.shape(&mut d, "sine", 3.0);
        paced.unit = 3;
        paced.shape(&mut d, "sine", 3.0);
        paced.message(&mut d, "FAST ONE", "sine");
        paced.shape(&mut d, "sine", 3.0);
        assert_eq!(d.messages, ["SLOW ONE", "FAST ONE"]);
    }

    #[test]
    #[ignore]
    fn debug_one_fast_message() {
        let texts = ["WHO ARE YOU", "HELLO WORLD", "SOS 73", "ID NASH", "RS1 MFRGGZDFMZTWQ2LK"];
        for unit in [5, 3] {
            for trial in 0..60 {
                let mut paced = Paced { link: Link { seed: 1000 + trial as u64 * 7919, slot: 0 }, unit, lost_marks: 0.03, lost_gaps: 0.6, rate: 50.0 };
                let mut d = Decoder::default();
                let text = texts[trial % texts.len()];
                paced.shape(&mut d, "sine", 4.0);
                paced.message(&mut d, text, "sine");
                paced.shape(&mut d, "sine", 4.0);
                if d.messages != [text] {
                    println!("unit {unit} trial {trial}: sent {text:?} read {:?}", d.messages);
                }
            }
        }
    }

    /// How much loss each speed stands: printed, to be quoted in the docs.
    #[test]
    fn faster_speeds_against_loss() {
        for unit in SPEEDS {
            let mut row = format!("{unit:>2} packets a unit:");
            for lost in [0.03, 0.10, 0.20, 0.30] {
                row += &format!("  {:.0}% lost: {}/60", lost * 100.0, Paced::score(unit, lost, 50.0, 60));
            }
            println!("{row}");
            let mut row = format!("{unit:>2} at 46 packets/s: ");
            for lost in [0.03, 0.10, 0.20, 0.30] {
                row += &format!("  {:.0}% lost: {}/60", lost * 100.0, Paced::score(unit, lost, 46.0, 60));
            }
            println!("{row}");
        }
    }

    #[test]
    fn ordinary_waveforms_are_not_messages_at_any_speed() {
        for unit in [5, 3] {
            for name in ["sine", "square", "triangle", "saw", "heart", "flat"] {
                let mut paced = Paced { link: Link { seed: 11, slot: 0 }, unit, lost_marks: 0.03, lost_gaps: 0.6, rate: 50.0 };
                let mut d = Decoder::default();
                paced.shape(&mut d, name, 90.0);
                assert!(d.messages.is_empty(), "{name} at {unit} packets a unit: {:?}", d.messages);
            }
        }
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
