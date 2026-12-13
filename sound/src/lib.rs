mod audio;
mod capture;
mod meter;
mod parts;
mod protocol;

pub use audio::{Event, Session, Trace, devices, send, start};
pub use capture::Listener;
pub use cpal::DeviceId;
pub use protocol::{MAX_BYTES, Report, seconds, send_seconds};

#[derive(Copy, Clone, PartialEq)]
pub enum Role {
    Sender,
    Listener,
}
