//! Microphone in, virtual cable out.
//!
//! This crate knows nothing about voice effects. It opens the microphone, hands the sound to a
//! [`Voice`] that the app supplies, and plays the result into VB-CABLE ("CABLE Input") and, when
//! asked, into the default speakers so the user can hear themself.
//!
//! It is kept apart from MicMask so the other LMS microphone apps can use it later.

mod clock;
mod devices;
mod engine;
mod ring;
mod stream;

pub use clock::now_100ns;
pub use devices::{list_microphones, MicInfo};
pub use ring::Ring;
pub use engine::{Engine, Output, Status, StreamStatus, TapeStatus, Voice, VoiceFactory};
