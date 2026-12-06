//! Where decoded frames go: the [`FrameSink`] trait that
//! [`crate::accessory::AccessorySession::run`], [`crate::Replay::run`] and
//! [`crate::TestPattern::run`] feed. The V4L2 (`/dev/videoN`) sink lives in the
//! Linux-only `squigl-v4l2` crate.

use crate::decode::YuvFrame;
use crate::error::Result;

/// Consumer of decoded frames. A source's `run` calls [`frame`](Self::frame) once per
/// decoded frame, on the decoding thread, at the size the source announced;
/// returning an error ends the session.
///
/// Implemented by `squigl_v4l2::V4l2Sink` and by any `FnMut(&YuvFrame) -> Result<()>`, so a
/// preview or recorder can be a closure (annotate the parameter type; inference
/// can't pick the lifetime on its own):
///
/// ```no_run
/// # use squigl_core::{decode::YuvFrame, TestPattern};
/// # use std::sync::atomic::AtomicBool;
/// # fn main() -> squigl_core::Result<()> {
/// let mut session = TestPattern::new(640, 480);
/// let mut show = |frame: &YuvFrame| {
///     println!("{}x{}", frame.width, frame.height);
///     Ok(())
/// };
/// session.run(&mut show, &AtomicBool::new(false))
/// # }
/// ```
pub trait FrameSink {
    fn frame(&mut self, frame: &YuvFrame) -> Result<()>;
}

impl<F: FnMut(&YuvFrame) -> Result<()>> FrameSink for F {
    fn frame(&mut self, frame: &YuvFrame) -> Result<()> {
        self(frame)
    }
}
