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
}

impl SoundMode {
    pub fn send_seconds(self, bytes: usize, backup: bool) -> f32 {
        match self {
            Self::Classic => protocol::send_seconds(bytes, backup),
            Self::TwoTone => two_tone::seconds(bytes, backup),
        }
    }
}
