//! Independently verified pieces for long messages. Keep partial messages across
//! audio gaps and a rebuild of the same listener's microphone stream.
use crate::protocol::{MAX_BYTES, Report};
use std::collections::VecDeque;
use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, Mutex};

pub const SIZE: usize = 32;
pub const HEADER: usize = 10;

pub fn encode(text: &[u8]) -> Vec<Vec<u8>> {
    let id = RandomState::new().hash_one(text) as u32;
    let crc = crc32fast::hash(text);
    text.chunks(SIZE)
        .enumerate()
        .map(|(index, part)| {
            let mut payload = Vec::with_capacity(HEADER + part.len());
            payload.extend(id.to_be_bytes());
            payload.extend(crc.to_be_bytes());
            payload.extend([text.len() as u8, index as u8]);
            payload.extend(part);
            payload
        })
        .collect()
}

#[derive(Default, Clone)]
pub struct Assemblies(Arc<Mutex<VecDeque<Assembly>>>);

struct Assembly {
    id: [u8; 4],
    crc: u32,
    len: usize,
    parts: Vec<Option<Vec<u8>>>,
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
        if !(SIZE + 1..=MAX_BYTES).contains(&len)
            || index >= count
            || data.len() != SIZE.min(len - index * SIZE)
        {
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
                    delivered: false,
                });
                recent.back_mut().unwrap()
            }
        };
        if entry.delivered {
            return Report::DuplicateBackup;
        }
        entry.parts[index] = Some(data.to_owned());
        let have = entry.parts.iter().flatten().count();
        if have < count {
            return Report::Parts(have, count);
        }
        let bytes: Vec<u8> = entry.parts.iter().flatten().flatten().copied().collect();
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
        let frames = encode(&[b'a'; SIZE + 1]);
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
        let invalid_utf8 = encode(&[0xff; SIZE + 1]);
        assert_eq!(store.accept(&invalid_utf8[0]), Report::Parts(1, 2));
        assert_eq!(store.accept(&invalid_utf8[1]), Report::Damaged);
    }

    #[test]
    fn maximum_message_reassembles_out_of_order_across_receiver_restarts() {
        let store = Assemblies::default();
        let text = "☕".repeat(MAX_BYTES / 3);
        let frames = encode(text.as_bytes());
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
