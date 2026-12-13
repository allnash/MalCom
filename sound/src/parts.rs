//! Independently verified pieces for long messages. Keep partial messages across
//! audio gaps and a rebuild of the same listener's microphone stream.
use crate::protocol::{MAX_BYTES, Report};
use std::collections::VecDeque;
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, Mutex};

pub const SIZE: usize = 32;
pub const HEADER: usize = 10;

// Outside the eight possible data part indices. Older senders use only data indices.
const XOR_INDEX: u8 = 0x80;

fn xor_part(parity: &mut [u8], data: &[u8]) {
    for (p, d) in parity.iter_mut().zip(data) {
        *p ^= d;
    }
}

pub fn encode(text: &[u8], recovery: bool) -> Vec<Vec<u8>> {
    let id = RandomState::new().hash_one(text) as u32;
    let crc = crc32fast::hash(text);
    let payload = |index: u8, part: &[u8]| {
        let mut bytes = Vec::with_capacity(HEADER + part.len());
        bytes.extend(id.to_be_bytes());
        bytes.extend(crc.to_be_bytes());
        bytes.extend([text.len() as u8, index]);
        bytes.extend(part);
        bytes
    };
    let mut frames: Vec<_> = text
        .chunks(SIZE)
        .enumerate()
        .map(|(index, part)| payload(index as u8, part))
        .collect();
    if recovery && frames.len() > 1 {
        let mut parity = [0; SIZE];
        for part in text.chunks(SIZE) {
            xor_part(&mut parity, part);
        }
        frames.push(payload(XOR_INDEX, &parity));
    }
    frames
}

#[derive(Default, Clone)]
pub struct Assemblies(Arc<Mutex<VecDeque<Assembly>>>);

struct Assembly {
    id: [u8; 4],
    crc: u32,
    len: usize,
    parts: Vec<Option<Vec<u8>>>,
    parity: Option<[u8; SIZE]>,
    delivered: bool,
}

impl Assemblies {
    pub fn accept(&self, payload: &[u8]) -> Report {
        let Some((header, data)) = payload.split_at_checked(HEADER) else {
            return Report::Damaged;
        };
        let id = header[..4].try_into().unwrap();
        let crc = u32::from_be_bytes(header[4..8].try_into().unwrap());
        let len = usize::from(header[8]);
        let index = usize::from(header[9]);
        let count = len.div_ceil(SIZE);
        let parity = header[9] == XOR_INDEX;
        let valid_size = if parity {
            count > 1 && data.len() == SIZE
        } else {
            index < count && data.len() == SIZE.min(len - index * SIZE)
        };
        if !(1..=MAX_BYTES).contains(&len) || !valid_size {
            return Report::Damaged;
        }

        let mut recent = self.0.lock().unwrap();
        let entry = match recent
            .iter()
            .position(|a| a.id == id && a.crc == crc && a.len == len)
        {
            Some(i) => &mut recent[i],
            None => {
                if recent.len() == 4 {
                    recent.pop_front();
                }
                recent.push_back(Assembly {
                    id,
                    crc,
                    len,
                    parts: vec![None; count],
                    parity: None,
                    delivered: false,
                });
                recent.back_mut().unwrap()
            }
        };
        if entry.delivered {
            return Report::DuplicateBackup;
        }
        if parity {
            entry.parity = Some(data.try_into().unwrap());
        } else {
            entry.parts[index] = Some(data.to_owned());
        }

        let have = entry.parts.iter().flatten().count();
        let mut repair = [0; SIZE];
        if have < count {
            let Some(parity) = entry.parity.filter(|_| have + 1 == count) else {
                return Report::Parts(have, count);
            };
            repair = parity;
            for part in entry.parts.iter().flatten() {
                xor_part(&mut repair, part);
            }
        }
        let mut bytes = Vec::with_capacity(len);
        for part in &entry.parts {
            bytes.extend_from_slice(part.as_deref().unwrap_or(&repair));
        }
        bytes.truncate(len); // The parity calculation zero-pads the short final part.
        if crc32fast::hash(&bytes) != crc {
            return Report::Damaged;
        }
        match String::from_utf8(bytes) {
            Ok(text) => {
                entry.delivered = true;
                Report::Message(text)
            }
            Err(_) => Report::Damaged,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_and_conflicting_parts_never_deliver_text() {
        let store = Assemblies::default();
        let frames = encode(&[b'a'; SIZE + 1], false);
        for (offset, value) in [(8, 0), (8, 241), (9, 255)] {
            let mut invalid = frames[0].clone();
            invalid[offset] = value;
            assert_eq!(store.accept(&invalid), Report::Damaged);
        }
        for truncated in [&frames[0][..2], &frames[0][..HEADER + 1]] {
            assert_eq!(store.accept(truncated), Report::Damaged);
        }
        let mut wrong_data = frames[1].clone();
        wrong_data[HEADER] ^= 1;
        assert_eq!(store.accept(&frames[0]), Report::Parts(1, 2));
        assert_eq!(store.accept(&wrong_data), Report::Damaged);
        assert_eq!(
            store.accept(&frames[1]),
            Report::Message("a".repeat(SIZE + 1))
        );
        let invalid_utf8 = encode(&[0xff; SIZE + 1], false);
        assert_eq!(store.accept(&invalid_utf8[0]), Report::Parts(1, 2));
        assert_eq!(store.accept(&invalid_utf8[1]), Report::Damaged);
    }

    #[test]
    fn recovery_checks_the_whole_message_and_accepts_a_later_good_part() {
        let text = "☕".repeat(MAX_BYTES / 3);
        let mut frames = encode(text.as_bytes(), true);
        let parity = frames.pop().unwrap();
        for missing in 0..frames.len() {
            let store = Assemblies::default();
            let mut wrong = parity.clone();
            wrong[HEADER] ^= 1;
            assert_eq!(store.accept(&wrong), Report::Parts(0, frames.len()));
            for (i, frame) in frames.iter().enumerate() {
                if i != missing {
                    assert!(matches!(
                        store.accept(frame),
                        Report::Parts(..) | Report::Damaged
                    ));
                }
            }
            assert_eq!(store.accept(&wrong), Report::Damaged);
            assert_eq!(store.accept(&parity), Report::Message(text.clone()));
            assert_eq!(store.accept(&frames[missing]), Report::DuplicateBackup);
        }
    }

    #[test]
    fn maximum_message_reassembles_out_of_order_across_receiver_restarts() {
        let store = Assemblies::default();
        let text = "☕".repeat(MAX_BYTES / 3);
        let frames = encode(text.as_bytes(), false);
        let resumed = store.clone();
        assert_eq!(store.accept(frames.last().unwrap()), Report::Parts(1, 8));
        for (i, frame) in frames[..7].iter().enumerate() {
            let expected = if i == 6 {
                Report::Message(text.clone())
            } else {
                Report::Parts(i + 2, 8)
            };
            assert_eq!(resumed.accept(frame), expected);
        }
        assert_eq!(store.accept(&frames[0]), Report::DuplicateBackup);
    }
}
