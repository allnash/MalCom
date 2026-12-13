//! Individually checked Morse parts. A receiver keeps valid parts across radio fades.
use crate::{encrypted, morse};
use data_encoding::{BASE32_NOPAD, HEXUPPER};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_TEXT: usize = 80;
const PREFIX: &str = "RD1 ";
const PART: usize = 12;
const SALT: usize = 8;
type Id = [u8; 12];

fn fingerprint(private: bool, bytes: &[u8]) -> Id {
    let hash = Sha256::new().chain_update(b"MalCom RD1").chain_update([private as u8])
        .chain_update(bytes).finalize();
    hash[..12].try_into().unwrap()
}

pub struct Transfer {
    pub id: String,
    pub parts: Vec<String>,
    pub seconds: f64,
}

impl Transfer {
    pub fn new(text: &str, key: Option<&encrypted::Key>) -> Result<Self, &'static str> {
        if text.len() > MAX_TEXT { return Err("Maximum distance-test message is 80 UTF-8 bytes."); }
        let mut salt = [0; SALT];
        getrandom::fill(&mut salt).map_err(|_| "OS randomness unavailable.")?;
        let mut bytes = salt.to_vec();
        if let Some(key) = key {
            let sealed = encrypted::seal(key, text)?;
            // Carry the binary MC1 envelope to avoid Base32-encoding it twice.
            bytes.extend(BASE32_NOPAD.decode(sealed[4..].as_bytes()).expect("local MC1 frame"));
        } else {
            bytes.extend_from_slice(text.as_bytes());
        }
        let id = fingerprint(key.is_some(), &bytes);
        let parts: Vec<_> = bytes.chunks(PART).enumerate().map(|(i, chunk)| {
            let mut packet = id.to_vec();
            packet.push(bytes.len() as u8);
            packet.push(i as u8 | if key.is_some() { 0x80 } else { 0 });
            packet.extend_from_slice(chunk);
            packet.extend_from_slice(&crc32fast::hash(&packet).to_be_bytes());
            format!("{PREFIX}{}", BASE32_NOPAD.encode(&packet))
        }).collect();
        let seconds = parts.iter().map(|p| morse::airtime_seconds(p)).sum();
        Ok(Self { id: HEXUPPER.encode(&id), parts, seconds })
    }
}

#[derive(Default, PartialEq)]
enum Phase { #[default] Idle, Stopping, Starting, Sending }

/// Driven by the local TX dongle's serial responses, independently of window redraws.
#[derive(Default)]
pub struct Playback {
    transfer: Option<Arc<Transfer>>,
    phase: Phase,
    index: usize,
    repeat: bool,
    pub passes: usize,
}

impl Playback {
    pub fn start(&mut self, transfer: Arc<Transfer>, repeat: bool) {
        *self = Self { transfer: Some(transfer), phase: Phase::Stopping, repeat, ..Self::default() };
    }

    pub fn active(&self) -> bool { self.phase != Phase::Idle }

    pub fn status(&self) -> Option<String> {
        let t = self.transfer.as_ref()?;
        Some(if self.active() {
            format!("Trial {} · pass {}, part {}/{}", t.id, self.passes + 1, self.index + 1, t.parts.len())
        } else {
            format!("Trial {} · {} full passes sent", t.id, self.passes)
        })
    }

    pub fn serial(&mut self, line: &str) -> Option<String> {
        let transfer = self.transfer.as_ref()?;
        match (&self.phase, line) {
            (Phase::Stopping, "I,Morse stopped") => {}
            (Phase::Starting, "I,morse sending") => { self.phase = Phase::Sending; return None; }
            (Phase::Sending, "I,morse complete") => {
                self.index += 1;
                if self.index == transfer.parts.len() {
                    self.passes += 1;
                    self.index = 0;
                    if !self.repeat { self.phase = Phase::Idle; return None; }
                }
            }
            (_, "I,Morse stopped" | "I,morse busy" | "I,malcom role=rx" | "I,malcom role=idle") => {
                self.phase = Phase::Idle;
                return None;
            }
            _ => return None,
        }
        self.phase = Phase::Starting;
        Some(format!("morse {}\n", transfer.parts[self.index]))
    }
}

struct Assembly {
    id: Id,
    len: usize,
    parts: Vec<Option<Vec<u8>>>,
}

pub struct Receipt {
    id: Id,
    pub text: String,
    pub meters: Option<f64>,
    pub parts: usize,
    private: bool,
    received: SystemTime,
}

impl Receipt {
    pub fn trial(&self) -> String { HEXUPPER.encode(&self.id) }

    pub fn record(&self) -> String {
        let distance = self.meters.map(|m| format!("{m} m")).unwrap_or_else(|| "unrecorded".into());
        let timestamp = self.received.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        format!("MalCom RD1 receiver receipt\nTrial: {}\nReceived (Unix seconds): {timestamp}\nOperator-entered separation: {distance}\nDistinct parts: {}\nAES-GCM authenticated: {}\nUTF-8 bytes: {}\nHex: {}",
            self.trial(), self.parts, self.private, self.text.len(), HEXUPPER.encode(self.text.as_bytes()))
    }
}

#[derive(Default)]
pub struct Receiver {
    pending: VecDeque<Assembly>,
    pub receipts: Vec<Receipt>,
    pub progress: Option<(String, usize, usize)>,
    pub rejected: usize,
}

impl Receiver {
    pub fn clear_partial(&mut self) {
        self.pending.clear();
        self.progress = None;
    }
    pub fn accept(&mut self, frame: &str, private: bool, key: Option<&encrypted::Key>, meters: Option<f64>) {
        if self.part(frame, private, key, meters).is_none() { self.rejected += 1; }
    }

    fn part(&mut self, frame: &str, private: bool, key: Option<&encrypted::Key>, meters: Option<f64>) -> Option<()> {
        if frame.len() > 80 { return None; }
        let raw = BASE32_NOPAD.decode(frame.strip_prefix(PREFIX)?.as_bytes()).ok()?;
        let (part, crc) = raw.split_at_checked(raw.len().checked_sub(4)?)?;
        if crc != crc32fast::hash(part).to_be_bytes() { return None; }
        let (header, data) = part.split_at_checked(14)?;
        let id: Id = header[..12].try_into().ok()?;
        let len = usize::from(header[12]);
        let index = usize::from(header[13] & 0x7f);
        let count = len.div_ceil(PART);
        if (header[13] & 0x80 != 0) != private || !(SALT..=SALT + MAX_TEXT).contains(&len)
            || index >= count || data.len() != PART.min(len - index * PART) { return None; }
        if self.receipts.iter().any(|r| r.id == id) { return Some(()); }

        let pos = match self.pending.iter().position(|a| a.id == id) {
            Some(p) => p,
            None => {
                if self.pending.len() == 8 { self.pending.pop_front(); }
                self.pending.push_back(Assembly { id, len, parts: vec![None; count] });
                self.pending.len() - 1
            }
        };
        let a = &mut self.pending[pos];
        if a.len != len { return None; }
        a.parts[index] = Some(data.to_vec());
        let have = a.parts.iter().flatten().count();
        self.progress = Some((HEXUPPER.encode(&id), have, count));
        if have != count { return Some(()); }
        let bytes: Vec<u8> = a.parts.iter().flatten().flatten().copied().collect();
        if fingerprint(private, &bytes) != id { return None; }
        let payload = &bytes[SALT..];
        let text = if private {
            encrypted::open(key?, &format!("MC1 {}", BASE32_NOPAD.encode(payload)))?.1
        } else {
            std::str::from_utf8(payload).ok()?.to_owned()
        };
        self.receipts.push(Receipt { id, text, meters, parts: count, private, received: SystemTime::now() });
        self.pending.remove(pos);
        self.progress = None;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_and_corrupt_parts_never_complete_a_trial() {
        let text = "  Different parts lost on each pass! ";
        let t = Transfer::new(text, None).unwrap();
        let other = Transfer::new(text, None).unwrap();
        assert_ne!(t.id, other.id);
        let mut rx = Receiver::default();
        for part in &t.parts[1..] { rx.accept(part, false, None, None); }
        rx.accept(&other.parts[0], false, None, None);
        let mut damaged = BASE32_NOPAD.decode(t.parts[0][4..].as_bytes()).unwrap();
        damaged[14] ^= 1;
        rx.accept(&format!("{PREFIX}{}", BASE32_NOPAD.encode(&damaged)), false, None, None);
        assert_eq!(rx.rejected, 1);
        // A valid part CRC alone cannot validate the assembled message.
        let end = damaged.len() - 4;
        let crc = crc32fast::hash(&damaged[..end]).to_be_bytes();
        damaged[end..].copy_from_slice(&crc);
        rx.accept(&format!("{PREFIX}{}", BASE32_NOPAD.encode(&damaged)), false, None, None);
        assert!(rx.receipts.is_empty());
        for _ in 0..2 { rx.accept(&t.parts[0], false, None, Some(40.0)); }
        assert_eq!(rx.receipts.len(), 1);
        let receipt = &rx.receipts[0];
        assert_eq!((&receipt.text, receipt.trial()), (&text.to_string(), t.id));
        assert_eq!(receipt.meters, Some(40.0));
        assert!(receipt.record().contains("40 m"));
    }

    #[test]
    fn encrypted_distance_trial_requires_the_right_key_and_mode() {
        let mut key = encrypted::Key::default();
        let mut wrong = encrypted::Key::default();
        getrandom::fill(&mut key[..]).unwrap();
        getrandom::fill(&mut wrong[..]).unwrap();
        let t = Transfer::new(" Café 22 ", Some(&key)).unwrap();
        let mut rx = Receiver::default();
        for p in &t.parts {
            rx.accept(p, false, None, None);
            rx.accept(p, true, Some(&wrong), None);
        }
        assert!(rx.receipts.is_empty());
        for p in t.parts.iter().rev() { rx.accept(p, true, Some(&key), None); }
        assert_eq!(rx.receipts.len(), 1);
        assert_eq!(rx.receipts[0].text, " Café 22 ");
        assert!(Transfer::new(&"a".repeat(81), None).is_err());
        assert!(Transfer::new(&"é".repeat(10), Some(&key)).is_err());
    }

    #[test]
    fn local_completions_advance_parts_and_repeat_the_identical_trial() {
        let t = Arc::new(Transfer::new("hello world", None).unwrap());
        for repeat in [false, true] {
            let mut player = Playback::default();
            player.start(t.clone(), repeat);
            assert!(player.serial("I,morse complete").is_none());
            let mut cmd = player.serial("I,Morse stopped");
            for p in &t.parts {
                assert_eq!(cmd, Some(format!("morse {p}\n")));
                assert!(player.serial("I,morse complete").is_none());
                assert!(player.serial("I,morse sending").is_none());
                cmd = player.serial("I,morse complete");
            }
            assert_eq!(player.passes, 1);
            assert_eq!(cmd, repeat.then(|| format!("morse {}\n", t.parts[0])));
            assert_eq!(player.active(), repeat);
        }
    }
}
