mod audio;
mod meter;
mod protocol;

pub use audio::{Event, Session, Trace, devices, start};
pub use cpal::DeviceId;
pub use protocol::{MAX_BYTES, Report, seconds};

#[derive(Copy, Clone, PartialEq)]
pub enum Role {
    Sender,
    Listener,
}
