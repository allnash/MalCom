mod audio;
mod capture;
mod meter;
mod parts;
mod protocol;
mod two_tone;

pub use audio::{Event, Session, Trace, devices, send, send_in_mode, start};
pub use capture::Listener;
pub use cpal::DeviceId;
pub use protocol::{MAX_BYTES, Report, seconds, send_seconds};
pub use two_tone::Band as TwoToneBand;

#[derive(Copy, Clone, PartialEq)]
pub enum Role {
    Sender,
    Listener,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum SoundMode {
    #[default]
    Classic,
    TwoTone,
    Audible,
    Tuned(TwoToneBand),
}

#[derive(Clone, Copy)]
pub struct SendEstimate {
    pub total_seconds: f32,
    pub backup_start_seconds: Option<f32>,
}

impl SendEstimate {
    /// Average useful text rate over all scheduled playback, including any backup.
    pub fn characters_per_second(self, character_count: usize) -> f32 {
        character_count as f32 / self.total_seconds
    }

    /// One typed message occupies the speaker for the full transmission.
    pub fn messages_per_second(self) -> f32 {
        self.total_seconds.recip()
    }
}

impl SoundMode {
    pub fn from_band(band: TwoToneBand) -> Self {
        match band {
            TwoToneBand::AUDIBLE => Self::Audible,
            TwoToneBand::ULTRASONIC => Self::TwoTone,
            _ => Self::Tuned(band),
        }
    }

    pub fn band(self) -> Option<TwoToneBand> {
        match self {
            Self::Classic => None,
            Self::TwoTone => Some(TwoToneBand::ULTRASONIC),
            Self::Audible => Some(TwoToneBand::AUDIBLE),
            Self::Tuned(band) => Some(band),
        }
    }

    pub fn send_estimate(self, bytes: usize, backup: bool) -> Option<SendEstimate> {
        (1..=MAX_BYTES).contains(&bytes).then(|| SendEstimate {
            total_seconds: self.send_seconds(bytes, backup),
            backup_start_seconds: backup.then(|| match self.band() {
                Some(_) => two_tone::seconds(bytes, true) / 2.0,
                None => protocol::send_seconds(bytes, true) / 2.0,
            }),
        })
    }

    pub fn send_seconds(self, bytes: usize, backup: bool) -> f32 {
        match self.band() {
            None => protocol::send_seconds(bytes, backup),
            Some(band) => two_tone::scheduled_seconds(band, bytes, backup),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimated_character_rate_matches_the_complete_waveform() {
        let rate = 48_000;
        let multipart = format!("{}é", "a".repeat(31));
        for mode in [SoundMode::Classic, SoundMode::TwoTone, SoundMode::Audible] {
            for backup in [false, true] {
                assert!(mode.send_estimate(0, backup).is_none());
                assert!(mode.send_estimate(MAX_BYTES + 1, backup).is_none());
                for (text, characters) in [("HELLO", 5), (multipart.as_str(), 32)] {
                    let samples = match mode.band() {
                        None => {
                            let mut wave =
                                protocol::Transmission::with_backup(text, rate, backup).unwrap();
                            std::iter::from_fn(|| wave.next_sample()).count()
                        }
                        Some(band) => two_tone::waveform(text, rate, backup, band)
                            .unwrap()
                            .samples
                            .len(),
                    };
                    let actual_seconds = samples as f32 / rate as f32;
                    let estimate = mode.send_estimate(text.len(), backup).unwrap();
                    assert!(
                        (actual_seconds * estimate.characters_per_second(characters)
                            - characters as f32)
                            .abs()
                            < 0.001,
                        "{mode:?}, {text:?}, backup={backup}, {actual_seconds} s"
                    );
                }
            }
        }
    }
}
