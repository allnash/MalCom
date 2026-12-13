//! Permission to use the microphone.
//!
//! macOS only hands audio to an app the person has allowed; one that is not
//! allowed gets silence and no error. So before opening the microphone the
//! scope asks macOS where it stands, has it put up its prompt if the question
//! has never been asked, and says what to do if the answer was no.
//!
//! macOS files the permission under the app that started the program: MalCom
//! Scope itself when it is opened as an app, or the terminal or editor when
//! the bare program is run from one.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Access {
    Allowed,
    /// macOS has never asked the person.
    NotAsked,
    /// Refused, or switched off by a policy on this Mac.
    Refused,
}

#[cfg(target_os = "macos")]
mod macos {
    use super::Access;
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2::{class, msg_send};
    use objc2_foundation::NSString;
    use std::sync::atomic::{AtomicU8, Ordering};

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}

    /// What the person answered in the prompt: 0 nothing yet, 1 allowed, 2 refused.
    static ANSWER: AtomicU8 = AtomicU8::new(0);

    pub fn access() -> Access {
        let audio = NSString::from_str("soun"); // AVMediaTypeAudio
        // AVAuthorizationStatus: 0 not determined, 1 restricted, 2 denied, 3 authorized.
        let status: isize = unsafe { msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: &*audio] };
        match status {
            3 => Access::Allowed,
            0 => Access::NotAsked,
            _ => Access::Refused,
        }
    }

    /// Has macOS put up its prompt. The answer arrives later, through `answer`.
    pub fn ask() {
        ANSWER.store(0, Ordering::SeqCst);
        let audio = NSString::from_str("soun");
        let done = RcBlock::new(|allowed: Bool| {
            ANSWER.store(if allowed.as_bool() { 1 } else { 2 }, Ordering::SeqCst);
        });
        let _: () = unsafe { msg_send![class!(AVCaptureDevice), requestAccessForMediaType: &*audio, completionHandler: &*done] };
    }

    pub fn answer() -> Option<bool> {
        match ANSWER.load(Ordering::SeqCst) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }

    pub fn open_settings() {
        let _ = std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
            .spawn();
    }
}

#[cfg(target_os = "macos")]
pub use macos::{access, answer, ask, open_settings};

// Elsewhere opening the microphone either works or reports why not.
#[cfg(not(target_os = "macos"))]
pub fn access() -> Access {
    Access::Allowed
}
#[cfg(not(target_os = "macos"))]
pub fn ask() {}
#[cfg(not(target_os = "macos"))]
pub fn answer() -> Option<bool> {
    Some(true)
}
#[cfg(not(target_os = "macos"))]
pub fn open_settings() {}
