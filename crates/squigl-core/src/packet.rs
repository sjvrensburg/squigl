//! One unit of a camera's H.264 stream, whichever link it came over, and the
//! stream's size. Recordings ([`crate::replay`]) are made of these.

/// The stream's frame size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecMeta {
    pub width: u32,
    pub height: u32,
}

/// An access unit (Annex-B), or the parameter sets alone when `is_config`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FramePacket {
    pub is_config: bool,
    pub is_key_frame: bool,
    pub pts_us: u64,
    pub data: Vec<u8>,
}

/// Which way a camera looks, for asking for one without knowing its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Facing {
    Front,
    Back,
}

/// How long a stream may go without a single byte before the session is declared
/// dead. A camera produces frames continuously, so silence means the phone, the
/// cable or the app went away.
pub const STALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
