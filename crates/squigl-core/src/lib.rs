//! An Android phone's camera as decoded frames: the phone on USB as an Android Open
//! Accessory, talking to squigl's own app ([`accessory`]), or a recording of it
//! ([`Replay`]), or colour bars ([`TestPattern`]). Frames go to any
//! [`sink::FrameSink`]; the Linux V4L2 (`/dev/videoN`) sink is the separate
//! `squigl-v4l2` crate, so nothing here is Linux-specific.

pub mod accessory;
pub mod convert;
pub mod decode;
pub mod error;
pub mod packet;
pub mod replay;
pub mod sink;
pub mod test_pattern;

pub use error::{Error, Result};
pub use packet::{Facing, STALL_TIMEOUT};
pub use replay::{Recorder, Replay};
pub use test_pattern::TestPattern;
