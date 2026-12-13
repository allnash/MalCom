//! Individually checked Morse parts. A receiver keeps valid parts across radio fades.
use crate::{encrypted, morse};
use data_encoding::BASE32_NOPAD;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MAX_TEXT: usize = 80;
const PREFIX: &str = "RS1 ";
const PART: usize = 12;
const POSITION_BYTES: usize = 16;
type SessionId = [u8; 8];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    session: SessionId,
    seq: u64,
}

impl Position {
    pub fn first() -> Result<Self, &'static str> {
        let mut session = [0; 8];
        getrandom::fill(&mut session).map_err(|_| "OS randomness unavailable.")?;
        Ok(Self { session, seq: 0 })
    }

    fn header(self) -> Vec<u8> {
        [self.session.as_slice(), &self.seq.to_be_bytes()].concat()
    }

    fn context(self) -> Vec<u8> {
        [b"MalCom RS1".as_slice(), &self.header()].concat()
    }
}
// Reserved index for the parity frame.
const PARITY: u8 = 0x7f;
const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
type Id = [u8; 12];

fn xor_part(parity: &mut [u8; PART], data: &[u8]) {
    for (p, b) in parity.iter_mut().zip(data) { *p ^= b; }
}

fn fingerprint(domain: &[u8], private: bool, bytes: &[u8]) -> Id {
    let hash = Sha256::new().chain_update(domain).chain_update([private as u8])
        .chain_update(bytes).finalize();
    hash[..12].try_into().unwrap()
}

pub struct Transfer {
    pub position: Position,
    pub parts: Vec<String>,
    pub seconds: f64,
}

impl Transfer {
    pub fn matches_next(&self, next: Option<Position>) -> bool {
        next.map_or(self.position.seq == 0, |position| position == self.position)
    }

    pub fn new(position: Position, text: &str, key: Option<&encrypted::Key>) -> Result<Self, &'static str> {
        if text.len() > MAX_TEXT { return Err("Maximum stream message is 80 UTF-8 bytes."); }
        let mut bytes = position.header();
        if let Some(key) = key {
            let sealed = encrypted::seal_with_context(key, text, &position.context())?;
            // Carry the binary MC1 envelope to avoid Base32-encoding it twice.
            bytes.extend(BASE32_NOPAD.decode(sealed[4..].as_bytes()).expect("local MC1 frame"));
        } else {
            bytes.extend_from_slice(text.as_bytes());
        }
        let id = fingerprint(b"MalCom RS1", key.is_some(), &bytes);
        let encode = |index: u8, chunk: &[u8]| {
            let mut packet = id.to_vec();
            packet.push(bytes.len() as u8);
            packet.push(index | if key.is_some() { 0x80 } else { 0 });
            packet.extend_from_slice(chunk);
            packet.extend_from_slice(&crc32fast::hash(&packet).to_be_bytes());
            format!("{PREFIX}{}", BASE32_NOPAD.encode(&packet))
        };
        let mut parity = [0; PART];
        let mut parts = Vec::new();
        for (i, chunk) in bytes.chunks(PART).enumerate() {
            xor_part(&mut parity, chunk);
            parts.push(encode(i as u8, chunk));
        }
        parts.push(encode(PARITY, &parity));
        let seconds = parts.iter().map(|p| morse::airtime_seconds(p)).sum();
        Ok(Self { position, parts, seconds })
    }
}

#[derive(Default, PartialEq)]
enum Phase { #[default] Idle, Stopping, Starting, Sending }

/// Driven by the local TX dongle's serial responses, independently of window redraws.
#[derive(Default)]
pub struct Playback {
    history: Vec<Arc<Transfer>>,
    phase: Phase,
    message: usize,
    part: usize,
    sent: usize,
    replay: usize,
    sweep_end: usize,
    prefer_new: bool,
    deadline: Option<Instant>,
}

impl Playback {
    pub fn active(&self) -> bool { self.phase != Phase::Idle }

    pub fn next_position(&self) -> Option<Position> {
        let last = self.history.last()?.position;
        Some(Position { seq: last.seq + 1, ..last })
    }

    /// A new entry joins the running stream at a message boundary. Previously
    /// sent frames stay available for receivers that missed them.
    pub fn enqueue(&mut self, item: Arc<Transfer>) -> Result<bool, &'static str> {
        let start = !self.active();
        if item.position.seq == u64::MAX || (start && item.position.seq != 0)
            || (!start && Some(item.position) != self.next_position()) {
            return Err("Stream changed. Try adding the message again.");
        }
        if start {
            *self = Self { phase: Phase::Stopping, prefer_new: true, ..Self::default() };
            self.deadline = Some(Instant::now() + Duration::from_secs(5));
        }
        self.history.push(item);
        Ok(start)
    }

    pub fn status(&self) -> Option<String> {
        if !self.active() { return None; }
        Some(format!("Sending message {} · part {}/{} · {} messages sent · {} queued",
            self.message + 1, self.part + 1, self.history[self.message].parts.len(),
            self.sent, self.history.len() - self.sent))
    }

    fn advance(&mut self) {
        self.part += 1;
        if self.part < self.history[self.message].parts.len() { return; }
        self.part = 0;
        if self.message == self.sent { self.sent += 1; }
        if self.prefer_new && self.sent < self.history.len() {
            self.message = self.sent;
            self.prefer_new = false;
        } else {
            // Freeze the end of each replay sweep. Even a growing queue
            // eventually wraps back to the oldest message.
            if self.replay == self.sweep_end {
                self.replay = 0;
                self.sweep_end = self.sent;
            }
            self.message = self.replay;
            self.replay += 1;
            self.prefer_new = true;
        }
    }

    pub fn retry_if_stalled(&mut self) -> Option<String> {
        if Instant::now() < self.deadline? { return None; }
        self.phase = Phase::Stopping;
        self.deadline = Some(Instant::now() + Duration::from_secs(5));
        Some("morse-stop\n".into())
    }

    pub fn serial(&mut self, line: &str) -> Option<String> {
        match (&self.phase, line) {
            (Phase::Stopping, "I,Morse stopped") => {}
            (Phase::Starting, "I,morse sending") => {
                self.phase = Phase::Sending;
                let seconds = morse::airtime_seconds(&self.history[self.message].parts[self.part]);
                self.deadline = Some(Instant::now() + Duration::from_secs_f64(seconds * 1.25 + 10.0));
                return None;
            }
            (Phase::Sending, "I,morse complete") => self.advance(),
            (_, "I,Morse stopped" | "I,malcom role=rx" | "I,malcom role=idle") => {
                *self = Self::default();
                return None;
            }
            _ => return None,
        }
        self.phase = Phase::Starting;
        self.deadline = Some(Instant::now() + Duration::from_secs(5));
        Some(format!("morse {}\n", self.history[self.message].parts[self.part]))
    }
}

struct Assembly {
    len: usize,
    parts: Vec<Option<Vec<u8>>>,
    parity: Option<Vec<u8>>,
    // Only count repaired frames actually used in the verified assembly.
    repaired: Vec<bool>,
    parity_repaired: bool,
}

/// Try exactly one Morse-character edit. The canonical spelling and packet CRC
/// select candidates. A tie is an erasure. Whole-message verification is separate.
fn read_packet(body: &[u8]) -> Option<(Vec<u8>, bool)> {
    fn checked(symbols: &[u8]) -> Option<Vec<u8>> {
        let mut raw = BASE32_NOPAD.decode(symbols).ok()?;
        let end = raw.len().checked_sub(4)?;
        if !(15..=14 + PART).contains(&end) || raw[end..] != crc32fast::hash(&raw[..end]).to_be_bytes() {
            return None;
        }
        raw.truncate(end);
        Some(raw)
    }
    if let Some(packet) = checked(body) { return Some((packet, false)); }
    // A valid body encodes 19..30 bytes (31..48 symbols).
    if !(30..=49).contains(&body.len()) || !body.is_ascii() { return None; }
    let mut found = None;
    let mut try_candidate = |symbols: &[u8]| -> Option<()> {
        if let Some(packet) = checked(symbols) {
            if found.as_ref().is_some_and(|p| p != &packet) { return None; }
            found = Some(packet);
        }
        Some(())
    };
    let mut candidate = body.to_vec();
    for i in 0..=body.len() {
        if i < body.len() {
            let original = candidate.remove(i);
            try_candidate(&candidate)?;
            candidate.insert(i, original);
            for &symbol in ALPHABET {
                if symbol != original {
                    candidate[i] = symbol;
                    try_candidate(&candidate)?;
                }
            }
            candidate[i] = original;
        }
        candidate.insert(i, b'A');
        for &symbol in ALPHABET {
            candidate[i] = symbol;
            try_candidate(&candidate)?;
        }
        candidate.remove(i);
    }
    found.map(|packet| (packet, true))
}

pub struct Receipt {
    pub id: Id,
    pub parts: usize,
    pub text: String,
    pub repaired: usize,
    pub reconstructed: bool,
}

#[derive(Default)]
struct Ordered {
    next: u64,
    waiting: BTreeMap<u64, Receipt>,
}

#[derive(Default)]
pub struct Receiver {
    pending: HashMap<Id, Assembly>,
    seen: HashSet<Id>,
    sessions: HashMap<SessionId, Ordered>,
    pub receipts: Vec<Receipt>,
    pub rejected: usize,
}

impl Receiver {
    pub fn gaps(&self) -> usize {
        self.sessions.values().map(|s| s.waiting.len()).sum()
    }

    pub fn accept(&mut self, frame: &str, private: bool, key: Option<&encrypted::Key>) {
        if self.part(frame, private, key, false).is_none() { self.rejected += 1; }
    }

    /// Earlier radio recordings used RD1 with an eight-byte salt and no sequence.
    pub fn accept_recorded(&mut self, frame: &str) {
        if self.part(frame, false, None, frame.starts_with("RD1 ")).is_none() { self.rejected += 1; }
    }

    pub fn incomplete(&self) -> impl Iterator<Item = (&Id, usize, usize)> {
        self.pending.iter().map(|(id, a)| (id, a.parts.iter().flatten().count(), a.parts.len()))
    }

    fn part(&mut self, frame: &str, private: bool, key: Option<&encrypted::Key>, legacy: bool) -> Option<()> {
        if frame.len() > 80 { return None; }
        let (prefix, header_len, domain) = if legacy {
            ("RD1 ", 8, b"MalCom RD1")
        } else {
            (PREFIX, POSITION_BYTES, b"MalCom RS1")
        };
        let (part, repaired) = read_packet(frame.strip_prefix(prefix)?.as_bytes())?;
        let (header, data) = part.split_at_checked(14)?;
        let id: Id = header[..12].try_into().ok()?;
        let len = usize::from(header[12]);
        let index = usize::from(header[13] & 0x7f);
        let count = len.div_ceil(PART);
        if (header[13] & 0x80 != 0) != private || !(header_len..=header_len + MAX_TEXT).contains(&len)
            { return None; }
        let parity = index == usize::from(PARITY);
        if parity {
            if data.len() != PART { return None; }
        } else if index >= count || data.len() != PART.min(len - index * PART) { return None; }
        if self.seen.contains(&id) { return Some(()); }
        let a = self.pending.entry(id).or_insert_with(|| Assembly {
            len, parts: vec![None; count], parity: None, repaired: vec![false; count], parity_repaired: false,
        });
        if a.len != len { return None; }
        if parity {
            a.parity = Some(data.to_vec());
            a.parity_repaired = repaired;
        } else {
            a.parts[index] = Some(data.to_vec());
            a.repaired[index] = repaired;
        }
        let have = a.parts.iter().flatten().count();
        let reconstructed = have != count;
        let mut missing = [0; PART];
        if reconstructed {
            if have + 1 != count { return Some(()); }
            let Some(p) = &a.parity else { return Some(()); };
            missing.copy_from_slice(p);
            for part in a.parts.iter().flatten() { xor_part(&mut missing, part); }
        }
        // Keep a reconstructed part tentative so a later radio copy can replace it.
        let mut bytes = Vec::with_capacity(len);
        for part in &a.parts { bytes.extend_from_slice(part.as_deref().unwrap_or(&missing)); }
        bytes.truncate(len);
        if fingerprint(domain, private, &bytes) != id { return None; }
        let repaired = a.repaired.iter().filter(|&&v| v).count() + usize::from(reconstructed && a.parity_repaired);
        let payload = &bytes[header_len..];
        if legacy {
            let text = std::str::from_utf8(payload).ok()?.to_owned();
            self.receipts.push(Receipt { id, parts: count, text, repaired, reconstructed });
            self.seen.insert(id);
            self.pending.remove(&id);
            return Some(());
        }
        let position = Position {
            session: bytes[..8].try_into().ok()?,
            seq: u64::from_be_bytes(bytes[8..POSITION_BYTES].try_into().ok()?),
        };
        if position.seq == u64::MAX { return None; }
        let text = if private {
            encrypted::open_with_context(key?, &format!("MC1 {}", BASE32_NOPAD.encode(payload)), &position.context())?.1
        } else {
            std::str::from_utf8(payload).ok()?.to_owned()
        };
        let ordered = self.sessions.entry(position.session).or_default();
        if position.seq >= ordered.next {
            ordered.waiting.entry(position.seq).or_insert(Receipt { id, parts: count, text, repaired, reconstructed });
            while let Some(item) = ordered.waiting.remove(&ordered.next) {
                self.receipts.push(item);
                ordered.next += 1;
            }
        }
        self.seen.insert(id);
        self.pending.remove(&id);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_reads_legacy_frames_without_admitting_them_to_the_live_stream() {
        let bytes = b"12345678Hi";
        let mut packet = fingerprint(b"MalCom RD1", false, bytes).to_vec();
        packet.extend_from_slice(&[bytes.len() as u8, 0]);
        packet.extend_from_slice(bytes);
        packet.extend_from_slice(&crc32fast::hash(&packet).to_be_bytes());
        let frame = format!("RD1 {}", BASE32_NOPAD.encode(&packet));
        let mut rx = Receiver::default();
        rx.accept(&frame, false, None);
        assert!(rx.receipts.is_empty());
        rx.accept_recorded(&frame);
        rx.accept_recorded(&frame);
        assert_eq!(rx.receipts.len(), 1);
        assert_eq!(rx.receipts[0].text, "Hi");
    }

    #[test]
    fn incomplete_and_corrupt_parts_never_complete_a_message() {
        let text = "  Different parts lost on each pass! ";
        let t = Transfer::new(Position::first().unwrap(), text, None).unwrap();
        let other = Transfer::new(Position::first().unwrap(), text, None).unwrap();
        assert_ne!(t.position, other.position);
        let mut rx = Receiver::default();
        for part in &t.parts[1..t.parts.len()-1] { rx.accept(part, false, None); }
        rx.accept(&other.parts[0], false, None);
        let mut damaged = BASE32_NOPAD.decode(t.parts[0][4..].as_bytes()).unwrap();
        damaged[14] ^= 1;
        damaged[18] ^= 1;
        rx.accept(&format!("{PREFIX}{}", BASE32_NOPAD.encode(&damaged)), false, None);
        assert_eq!(rx.rejected, 1);
        // A valid part CRC alone cannot validate the assembled message.
        let end = damaged.len() - 4;
        let crc = crc32fast::hash(&damaged[..end]).to_be_bytes();
        damaged[end..].copy_from_slice(&crc);
        rx.accept(&format!("{PREFIX}{}", BASE32_NOPAD.encode(&damaged)), false, None);
        assert!(rx.receipts.is_empty());
        for _ in 0..2 { rx.accept(&t.parts[0], false, None); }
        assert_eq!(rx.receipts.len(), 1);
        let receipt = &rx.receipts[0];
        assert_eq!(receipt.text, text);
    }

    #[test]
    fn simulated_symbol_loss_insertion_and_bit_errors_at_every_position() {
        let t = Transfer::new(Position::first().unwrap(), "Hello World", None).unwrap();
        for frame in &t.parts {
            let body = &frame.as_bytes()[4..];
            let expected = read_packet(body).unwrap().0;
            for i in 0..body.len() {
                let mut lost = body.to_vec();
                lost.remove(i);
                assert_eq!(read_packet(&lost), Some((expected.clone(), true)));
                let mut extra = body.to_vec();
                extra.insert(i, b'?');
                assert_eq!(read_packet(&extra), Some((expected.clone(), true)));
                let value = ALPHABET.iter().position(|b| *b == body[i]).unwrap();
                for bit in 0..5 {
                    let mut flipped = body.to_vec();
                    flipped[i] = ALPHABET[value ^ (1 << bit)];
                    assert_eq!(read_packet(&flipped), Some((expected.clone(), true)));
                }
            }
        }
    }

    #[test]
    fn simulated_parity_recovers_each_missing_part_including_short_tail() {
        let key = encrypted::Key::default();
        let text = " Café 22 ";
        let t = Transfer::new(Position::first().unwrap(), text, Some(&key)).unwrap();
        assert!(t.parts.iter().all(|p| p.len() <= 80));
        for missing in 0..t.parts.len()-1 {
            let mut rx = Receiver::default();
            for (i, frame) in t.parts.iter().enumerate().rev() {
                if i != missing { rx.accept(frame, true, Some(&key)); }
            }
            assert_eq!(rx.receipts.len(), 1);
            assert_eq!(rx.receipts[0].text.as_bytes(), text.as_bytes());
            assert!(rx.receipts[0].reconstructed);
        }
    }

    #[test]
    fn simulated_two_unrecoverable_parts_withhold_receipt_until_one_returns() {
        let t = Transfer::new(Position::first().unwrap(), "  Keep the original bytes.  ", None).unwrap();
        let mut rx = Receiver::default();
        for _ in 0..3 {
            for (i, frame) in t.parts.iter().enumerate() {
                if i < 2 {
                    let mut damaged = frame.clone();
                    damaged.replace_range(7..9, "??");
                    rx.accept(&damaged, false, None);
                } else {
                    rx.accept(frame, false, None);
                }
            }
            assert!(rx.receipts.is_empty());
        }
        rx.accept(&t.parts[1], false, None);
        assert_eq!(rx.receipts.len(), 1);
        assert_eq!(rx.receipts[0].text, "  Keep the original bytes.  ");
        assert!(rx.receipts[0].reconstructed);
    }

    #[test]
    fn encrypted_stream_requires_the_right_key_and_mode() {
        let mut key = encrypted::Key::default();
        let mut wrong = encrypted::Key::default();
        getrandom::fill(&mut key[..]).unwrap();
        getrandom::fill(&mut wrong[..]).unwrap();
        let t = Transfer::new(Position::first().unwrap(), " Café 22 ", Some(&key)).unwrap();
        let mut rx = Receiver::default();
        for p in &t.parts {
            rx.accept(p, false, None);
            rx.accept(p, true, Some(&wrong));
        }
        assert!(rx.receipts.is_empty());
        for p in t.parts.iter().rev() { rx.accept(p, true, Some(&key)); }
        assert_eq!(rx.receipts.len(), 1);
        assert_eq!(rx.receipts[0].text, " Café 22 ");
        assert!(Transfer::new(Position::first().unwrap(), &"a".repeat(81), None).is_err());
        assert!(Transfer::new(Position::first().unwrap(), &"é".repeat(10), Some(&key)).is_err());
    }

    #[test]
    fn stalled_serial_retries_the_same_part_without_dropping_queued_messages() {
        let mut player = Playback::default();
        let first = Arc::new(Transfer::new(Position::first().unwrap(), "first", None).unwrap());
        assert_eq!(player.enqueue(first.clone()), Ok(true));
        let next = player.next_position().unwrap();
        assert_eq!(player.enqueue(Arc::new(Transfer::new(next, "second", None).unwrap())), Ok(false));
        let command = player.serial("I,Morse stopped").unwrap();
        assert_eq!(command, format!("morse {}\n", first.parts[0]));
        assert!(player.serial("I,morse complete").is_none());
        player.serial("I,morse sending");
        player.deadline = Some(Instant::now());
        assert_eq!(player.retry_if_stalled().as_deref(), Some("morse-stop\n"));
        assert_eq!(player.serial("I,Morse stopped"), Some(command));
        assert_eq!(player.next_position().unwrap().seq, 2);
    }

    #[test]
    fn encrypted_stream_position_is_authenticated() {
        let key = encrypted::Key::default();
        let position = Position::first().unwrap();
        let wire = encrypted::seal_with_context(&key, "hello", &position.context()).unwrap();
        let moved = Position { seq: 1, ..position };
        assert!(encrypted::open_with_context(&key, &wire, &moved.context()).is_none());
        assert!(encrypted::open(&key, &wire).is_none());
    }
}
