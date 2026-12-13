//! MC1 envelopes are created and authenticated on the laptops. The radio sees ASCII Morse.
use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::{Aead, Payload}};
use data_encoding::{BASE32_NOPAD, HEXLOWER_PERMISSIVE};
use std::collections::HashSet;
use zeroize::Zeroizing;

pub const MAX_BYTES: usize = 19;
const VERSION: &[u8] = b"MC1";
const PREFIX: &str = "MC1 ";
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
pub type Key = Zeroizing<[u8; 32]>;

pub fn parse_key(hex: &str) -> Option<Key> {
    if hex.len() != 64 {
        return None;
    }
    let mut key = Key::default();
    HEXLOWER_PERMISSIVE.decode_mut(hex.as_bytes(), &mut key[..]).ok()?;
    Some(key)
}

pub fn seal(key: &Key, text: &str) -> Result<String, &'static str> {
    seal_with_context(key, text, VERSION)
}

pub(crate) fn seal_with_context(key: &Key, text: &str, context: &[u8]) -> Result<String, &'static str> {
    if text.len() > MAX_BYTES {
        return Err("Message exceeds 19 UTF-8 bytes.");
    }
    let mut nonce = [0; NONCE_BYTES];
    getrandom::fill(&mut nonce).map_err(|_| "OS randomness unavailable.")?;
    let cipher = Aes256Gcm::new((&**key).into());
    let sealed = cipher.encrypt(&nonce.into(), Payload { msg: text.as_bytes(), aad: context })
        .map_err(|_| "Could not encrypt message.")?;
    let mut bytes = nonce.to_vec();
    bytes.extend_from_slice(&sealed);
    Ok(format!("{PREFIX}{}", BASE32_NOPAD.encode(&bytes)))
}

pub(crate) fn open(key: &Key, frame: &str) -> Option<([u8; NONCE_BYTES], String)> {
    open_with_context(key, frame, VERSION)
}

pub(crate) fn open_with_context(key: &Key, frame: &str, context: &[u8]) -> Option<([u8; NONCE_BYTES], String)> {
    let body = frame.strip_prefix(PREFIX)?;
    if frame.len() > 80 {
        return None;
    }
    // BASE32_NOPAD rejects lowercase, padding, invalid lengths and nonzero trailing bits.
    let bytes = BASE32_NOPAD.decode(body.as_bytes()).ok()?;
    if !(NONCE_BYTES + TAG_BYTES..=NONCE_BYTES + TAG_BYTES + MAX_BYTES).contains(&bytes.len()) {
        return None;
    }
    let nonce: [u8; NONCE_BYTES] = bytes[..NONCE_BYTES].try_into().ok()?;
    let cipher = Aes256Gcm::new((&**key).into());
    let plain = cipher.decrypt(&Nonce::from(nonce), Payload { msg: &bytes[NONCE_BYTES..], aad: context }).ok()?;
    Some((nonce, String::from_utf8(plain).ok()?))
}

/// Prepared bytes make the airtime preview exact and retries byte-identical.
/// The editor resets this state whenever its key or plaintext changes.
#[derive(Default)]
pub struct Draft {
    next: Option<Result<String, &'static str>>,
    last_sent: Option<String>,
}

impl Draft {
    pub fn prepare(&mut self, key: &Key, text: &str) -> Result<&str, &'static str> {
        self.next.get_or_insert_with(|| seal(key, text)).as_deref().map_err(|e| *e)
    }

    pub fn repeat(&self) -> Option<&str> {
        self.last_sent.as_deref()
            .or_else(|| self.next.as_ref()?.as_deref().ok())
    }

    pub fn submitted(&mut self, wire: String) {
        if self.next.as_ref().and_then(|r| r.as_ref().ok()) == Some(&wire) {
            self.next = None;
        }
        self.last_sent = Some(wire);
    }
}

#[derive(Default)]
pub struct Session {
    pub key: Option<Key>,
    seen: HashSet<[u8; NONCE_BYTES]>,
    pub verified: Vec<String>,
    pub failed: bool,
}

impl Session {
    pub fn new(key: Option<Key>) -> Self {
        Self { key, ..Self::default() }
    }

    pub fn receive(&mut self, candidate: Result<String, ()>) {
        let verified = candidate.ok().and_then(|frame| open(self.key.as_ref()?, &frame));
        self.failed = verified.is_none();
        if let Some((nonce, text)) = verified {
            if self.seen.insert(nonce) {
                self.verified.push(text);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random_key() -> Key {
        let mut key = Key::default();
        getrandom::fill(&mut key[..]).unwrap();
        key
    }

    #[test]
    fn retries_reuse_the_wire_and_new_sends_get_fresh_nonces() {
        let key = random_key();
        let mut draft = Draft::default();
        let first = draft.prepare(&key, "Café 22").unwrap().to_owned();
        assert_eq!(draft.repeat(), Some(first.as_str()));
        draft.submitted(first.clone());
        let second = draft.prepare(&key, "Café 22").unwrap().to_owned();
        assert_ne!(open(&key, &first).unwrap().0, open(&key, &second).unwrap().0);
        assert_eq!(draft.repeat(), Some(first.as_str()));
        draft.submitted(first);
        assert_eq!(draft.prepare(&key, "Café 22").unwrap(), second);
    }

    #[test]
    fn exact_utf8_round_trips_and_wire_budget() {
        let key = random_key();
        for text in ["Hello World", "Café 22", "  padded! ", "   ", "e\u{301}\n🦀", "", "0123456789012345678"] {
            let wire = seal(&key, text).unwrap();
            assert!(wire.starts_with("MC1 ") && wire.len() <= 80);
            assert_eq!(open(&key, &wire).unwrap().1.as_bytes(), text.as_bytes());
        }
        assert_eq!(seal(&key, &"A".repeat(19)).unwrap().len(), 80);
        assert!(seal(&key, &"é".repeat(10)).is_err());
        assert_ne!(seal(&key, "Hello").unwrap(), seal(&key, "Hello").unwrap());
        assert!(parse_key(&data_encoding::HEXUPPER.encode(&key[..])).as_deref() == Some(&*key));
        assert!(parse_key(&"X".repeat(64)).is_none());
        assert!(parse_key(&"1".repeat(63)).is_none());
    }

    #[test]
    fn rejects_wrong_key_mutations_truncation_and_noncanonical_frames() {
        let key = random_key();
        let wire = seal(&key, "Hi!").unwrap();
        let body = &wire[PREFIX.len()..];
        let bytes = BASE32_NOPAD.decode(body.as_bytes()).unwrap();
        assert!(open(&random_key(), &wire).is_none());
        for i in [0, NONCE_BYTES, bytes.len()-1] {
            let mut changed = bytes.clone();
            changed[i] ^= 1;
            assert!(open(&key, &format!("{PREFIX}{}", BASE32_NOPAD.encode(&changed))).is_none());
        }
        for n in 0..wire.len() {
            assert!(open(&key, &wire[..n]).is_none());
        }
        for bad in [wire.to_lowercase(), wire.replace("MC1", "MC2"), format!("{wire}="),
                    format!("{wire} "), format!(" {wire}"), format!("MC1  {body}"),
                    format!("MC1 {}", body.to_lowercase()), format!("{wire}0")] {
            assert!(open(&key, &bad).is_none());
        }
        // 31 bytes leave unused low bits in the final Base32 symbol.
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
        let index = alphabet.iter().position(|c| Some(c) == wire.as_bytes().last()).unwrap();
        let alias = format!("{}{}", &wire[..wire.len()-1], alphabet[index | 1] as char);
        assert!(open(&key, &alias).is_none());
    }

    #[test]
    fn version_is_authenticated_and_only_utf8_is_accepted() {
        let key = random_key();
        let cipher = Aes256Gcm::new((&*key).into());
        for (aad, msg) in [(b"MC2".as_slice(), b"ok".as_slice()), (VERSION, &[0xff][..])] {
            let mut nonce = [0; NONCE_BYTES];
            getrandom::fill(&mut nonce).unwrap();
            let mut raw = nonce.to_vec();
            raw.extend(cipher.encrypt(&nonce.into(), Payload { msg, aad }).unwrap());
            assert!(open(&key, &format!("{PREFIX}{}", BASE32_NOPAD.encode(&raw))).is_none());
        }
    }
}
