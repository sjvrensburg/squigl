//! What squigl and its Android app say to each other over the accessory's two bulk
//! endpoints. The link is a byte stream with no message boundaries, so every
//! message is `kind: u8`, `length: u32` (little-endian), then `length` bytes. Video
//! is binary; everything else is JSON, small and rare.
//!
//! | kind | from  | payload |
//! |------|-------|---------|
//! | 0x01 | phone | [`Hello`]: who it is and what cameras it has, once, on opening |
//! | 0x02 | host  | [`Start`]: which camera, size, rate, bitrate |
//! | 0x03 | phone | [`Started`]: the size the encoder runs at |
//! | 0x04 | host  | stop the stream (empty) |
//! | 0x05 | host  | a key frame, please (empty) |
//! | 0x06 | both  | start over: 16 bytes of the host's choosing, which the phone sends back |
//! | 0x10 | phone | video: `pts: u64` (µs), `flags: u8` (1 parameter sets, 2 key frame), Annex-B |
//! | 0x20 | host  | zoom to this ratio: `f32` |
//! | 0x21 | host  | torch: `u8`, 0 or 1 |
//! | 0x22 | phone | [`CameraState`]: just before each 0x03, and after each change |
//! | 0x30 | host  | ping: `u64`, echoed in 0x31 |
//! | 0x31 | phone | pong |
//! | 0x40 | phone | audio (reserved; not sent yet) |
//! | 0x7f | phone | [`Failure`]: a request refused, and why |
//!
//! A session begins with 0x06, since the link may be older than the session: a
//! squigl that starts while the phone is still an accessory finds the app where the
//! last one left it, perhaps in the middle of a message. The app stops its camera
//! and answers with the same 16 bytes and then its hello; the host throws away
//! everything up to those bytes ([`after_reset`]).
//!
//! A kind a side does not know is skipped by its length, so either side can be the
//! newer one. The Kotlin half is `android/` (`Wire.kt`); keep the two in step.

use crate::error::{Error, Result};
use crate::packet::FramePacket;
use serde::{Deserialize, Serialize};

/// The protocol's version, in [`Hello::protocol`]. Raised only when an older peer
/// could not make sense of the stream at all.
pub const PROTOCOL: u32 = 1;

/// Longer than any message there is reason to send (a 4K key frame is a few MB):
/// a length beyond it means the stream is out of step.
pub const MAX_LENGTH: usize = 64 << 20;

const HELLO: u8 = 0x01;
const START: u8 = 0x02;
const STARTED: u8 = 0x03;
const STOP: u8 = 0x04;
const KEY_FRAME: u8 = 0x05;
const RESET: u8 = 0x06;
const VIDEO: u8 = 0x10;
const SET_ZOOM: u8 = 0x20;
const SET_TORCH: u8 = 0x21;
const CAMERA_STATE: u8 = 0x22;
const PING: u8 = 0x30;
const PONG: u8 = 0x31;
const FAILURE: u8 = 0x7f;

const FLAG_CONFIG: u8 = 1;
const FLAG_KEY_FRAME: u8 = 2;

/// Which way a camera looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Lens {
    Back,
    Front,
    /// Plugged into the phone.
    External,
}

/// One of the phone's cameras, as Camera2 reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    /// Camera2's id: what [`Start::camera`] names.
    pub id: String,
    pub lens: Lens,
    /// The sizes its encoder takes, largest first (width, height).
    pub sizes: Vec<(u32, u32)>,
    /// The lowest and highest zoom ratio, when it zooms.
    #[serde(default)]
    pub zoom: Option<(f32, f32)>,
    #[serde(default)]
    pub torch: bool,
}

/// Which of a camera's sizes to run at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeWanted {
    /// 1920x1080, or the largest below it; the smallest where all are larger.
    Usual,
    /// The largest there is.
    Largest,
    /// This one (the app answers a size the camera lacks with its nearest).
    Exactly(u32, u32),
}

impl Camera {
    /// The size to ask for, among those `fits` allows (what the decoder takes).
    /// `None` when it allows none of them.
    pub fn size(&self, wanted: SizeWanted, fits: impl Fn(u32, u32) -> bool) -> Option<(u32, u32)> {
        let area = |&(w, h): &(u32, u32)| u64::from(w) * u64::from(h);
        let allowed = || self.sizes.iter().copied().filter(|&(w, h)| fits(w, h));
        match wanted {
            SizeWanted::Exactly(w, h) => fits(w, h).then_some((w, h)),
            SizeWanted::Largest => allowed().max_by_key(area),
            SizeWanted::Usual => allowed()
                .filter(|s| area(s) <= 1920 * 1080)
                .max_by_key(area)
                .or_else(|| allowed().min_by_key(area)),
        }
    }
}

/// The camera to use of `cameras`: the one with this `id` if it is there, else the
/// first with this `lens`, else the first.
pub fn choose_camera<'a>(
    cameras: &'a [Camera],
    id: Option<&str>,
    lens: Lens,
) -> Option<&'a Camera> {
    id.and_then(|id| cameras.iter().find(|c| c.id == id))
        .or_else(|| cameras.iter().find(|c| c.lens == lens))
        .or_else(|| cameras.first())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u32,
    /// The app's version, for a message to the person.
    pub app: String,
    /// The phone, as a person would name it ("samsung SM-A307FN").
    pub device: String,
    /// The Android API level.
    pub android: u32,
    pub cameras: Vec<Camera>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    pub camera: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Bits a second.
    pub bitrate: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    pub width: u32,
    pub height: u32,
}

/// The running camera's controls; `None` where it has none.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct CameraState {
    #[serde(default)]
    pub zoom: Option<f32>,
    #[serde(default)]
    pub torch: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    /// `camera-in-use`, `no-such-camera`, `no-such-size`, `permission`, `encoder`,
    /// `stopped` (the person stopped it on the phone) or, for anything else,
    /// `error`.
    pub code: String,
    /// In words, for the log.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Hello(Hello),
    Start(Start),
    Started(Started),
    Stop,
    KeyFrame,
    /// Start over; see the module's account.
    Reset([u8; 16]),
    Video(FramePacket),
    SetZoom(f32),
    SetTorch(bool),
    CameraState(CameraState),
    Ping(u64),
    Pong(u64),
    Failure(Failure),
    /// A kind this build does not know, skipped.
    Unknown(u8),
}

impl Message {
    /// The message as it goes on the link.
    pub fn encode(&self) -> Vec<u8> {
        fn json<T: Serialize>(value: &T) -> Vec<u8> {
            serde_json::to_vec(value).expect("plain data serialises")
        }
        let (kind, payload) = match self {
            Message::Hello(m) => (HELLO, json(m)),
            Message::Start(m) => (START, json(m)),
            Message::Started(m) => (STARTED, json(m)),
            Message::Stop => (STOP, Vec::new()),
            Message::KeyFrame => (KEY_FRAME, Vec::new()),
            Message::Reset(token) => (RESET, token.to_vec()),
            Message::Video(p) => {
                let mut payload = Vec::with_capacity(9 + p.data.len());
                payload.extend_from_slice(&p.pts_us.to_le_bytes());
                payload.push(
                    if p.is_config { FLAG_CONFIG } else { 0 }
                        | if p.is_key_frame { FLAG_KEY_FRAME } else { 0 },
                );
                payload.extend_from_slice(&p.data);
                (VIDEO, payload)
            }
            Message::SetZoom(ratio) => (SET_ZOOM, ratio.to_le_bytes().to_vec()),
            Message::SetTorch(on) => (SET_TORCH, vec![u8::from(*on)]),
            Message::CameraState(m) => (CAMERA_STATE, json(m)),
            Message::Ping(n) => (PING, n.to_le_bytes().to_vec()),
            Message::Pong(n) => (PONG, n.to_le_bytes().to_vec()),
            Message::Failure(m) => (FAILURE, json(m)),
            Message::Unknown(kind) => (*kind, Vec::new()),
        };
        let mut bytes = Vec::with_capacity(5 + payload.len());
        bytes.push(kind);
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&payload);
        bytes
    }

    fn decode(kind: u8, payload: &[u8]) -> Result<Message> {
        fn json<'a, T: Deserialize<'a>>(what: &str, payload: &'a [u8]) -> Result<T> {
            serde_json::from_slice(payload)
                .map_err(|e| Error::AccessoryProtocol(format!("{what}: {e}")))
        }
        fn fixed<const N: usize>(what: &str, payload: &[u8]) -> Result<[u8; N]> {
            payload.try_into().map_err(|_| {
                Error::AccessoryProtocol(format!("{what} of {} bytes, not {N}", payload.len()))
            })
        }
        Ok(match kind {
            HELLO => Message::Hello(json("hello", payload)?),
            START => Message::Start(json("start", payload)?),
            STARTED => Message::Started(json("started", payload)?),
            STOP => Message::Stop,
            KEY_FRAME => Message::KeyFrame,
            RESET => Message::Reset(fixed("reset", payload)?),
            VIDEO => {
                if payload.len() < 9 {
                    return Err(Error::AccessoryProtocol(format!(
                        "video of {} bytes",
                        payload.len()
                    )));
                }
                Message::Video(FramePacket {
                    pts_us: u64::from_le_bytes(payload[..8].try_into().expect("8 bytes")),
                    is_config: payload[8] & FLAG_CONFIG != 0,
                    is_key_frame: payload[8] & FLAG_KEY_FRAME != 0,
                    data: payload[9..].to_vec(),
                })
            }
            SET_ZOOM => Message::SetZoom(f32::from_le_bytes(fixed("zoom", payload)?)),
            SET_TORCH => Message::SetTorch(fixed::<1>("torch", payload)?[0] != 0),
            CAMERA_STATE => Message::CameraState(json("camera state", payload)?),
            PING => Message::Ping(u64::from_le_bytes(fixed("ping", payload)?)),
            PONG => Message::Pong(u64::from_le_bytes(fixed("pong", payload)?)),
            FAILURE => Message::Failure(json("failure", payload)?),
            other => Message::Unknown(other),
        })
    }
}

/// What follows the phone's answer to a [`Message::Reset`] with `token` in
/// `stream`, everything received since the reset was sent: `None` until the answer
/// is all there.
pub fn after_reset<'a>(stream: &'a [u8], token: &[u8; 16]) -> Option<&'a [u8]> {
    let answer = Message::Reset(*token).encode();
    stream
        .windows(answer.len())
        .position(|window| window == answer)
        .map(|at| &stream[at + answer.len()..])
}

/// Cuts the byte stream back into messages: [`feed`](Self::feed) what arrives, in
/// whatever pieces, and take [`next`](Self::next) until it has no whole message.
#[derive(Default)]
pub struct Reassembler {
    pending: Vec<u8>,
    /// Where the next message starts in `pending`.
    at: usize,
}

impl Reassembler {
    pub fn feed(&mut self, bytes: &[u8]) {
        if self.at > 0 && self.at == self.pending.len() {
            self.pending.clear();
            self.at = 0;
        } else if self.at > (1 << 20) {
            self.pending.drain(..self.at);
            self.at = 0;
        }
        self.pending.extend_from_slice(bytes);
    }

    #[allow(clippy::should_implement_trait)] // fallible, and more may come after `None`
    pub fn next(&mut self) -> Result<Option<Message>> {
        let rest = &self.pending[self.at..];
        if rest.len() < 5 {
            return Ok(None);
        }
        let length = u32::from_le_bytes(rest[1..5].try_into().expect("4 bytes")) as usize;
        if length > MAX_LENGTH {
            return Err(Error::AccessoryProtocol(format!(
                "a message of {length} bytes (kind {:#04x}): the stream is out of step",
                rest[0]
            )));
        }
        if rest.len() - 5 < length {
            return Ok(None);
        }
        let message = Message::decode(rest[0], &rest[5..5 + length])?;
        self.at += 5 + length;
        Ok(Some(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello() -> Hello {
        Hello {
            protocol: PROTOCOL,
            app: "0.1.0".into(),
            device: "samsung SM-A307FN".into(),
            android: 33,
            cameras: vec![Camera {
                id: "0".into(),
                lens: Lens::Back,
                sizes: vec![(1920, 1080), (1280, 720)],
                zoom: Some((1.0, 8.0)),
                torch: true,
            }],
        }
    }

    fn every_message() -> Vec<Message> {
        vec![
            Message::Hello(hello()),
            Message::Start(Start {
                camera: "0".into(),
                width: 1920,
                height: 1080,
                fps: 30,
                bitrate: 8_000_000,
            }),
            Message::Started(Started {
                width: 1920,
                height: 1080,
            }),
            Message::Stop,
            Message::KeyFrame,
            Message::Reset(*b"0123456789abcdef"),
            Message::Video(FramePacket {
                is_config: false,
                is_key_frame: true,
                pts_us: 123_456_789,
                data: vec![0, 0, 0, 1, 0x65, 9, 9],
            }),
            Message::Video(FramePacket {
                is_config: true,
                is_key_frame: false,
                pts_us: 0,
                data: vec![0, 0, 0, 1, 0x67],
            }),
            Message::SetZoom(2.5),
            Message::SetTorch(true),
            Message::CameraState(CameraState {
                zoom: Some(2.5),
                torch: Some(false),
            }),
            Message::Ping(7),
            Message::Pong(7),
            Message::Failure(Failure {
                code: "camera-in-use".into(),
                message: "another app has the camera".into(),
            }),
        ]
    }

    #[test]
    fn every_message_survives_the_link_in_any_pieces() {
        let messages = every_message();
        let bytes: Vec<u8> = messages.iter().flat_map(Message::encode).collect();
        for piece in [1, 3, 512, bytes.len()] {
            let mut r = Reassembler::default();
            let mut seen = Vec::new();
            for chunk in bytes.chunks(piece) {
                r.feed(chunk);
                while let Some(m) = r.next().unwrap() {
                    seen.push(m);
                }
            }
            assert_eq!(seen, messages, "in pieces of {piece}");
        }
    }

    #[test]
    fn the_layout_is_what_the_app_writes() {
        // Kind, length, payload: pinned, since the other half is Kotlin.
        assert_eq!(Message::Stop.encode(), [0x04, 0, 0, 0, 0]);
        assert_eq!(
            Message::SetTorch(true).encode(),
            [0x21, 1, 0, 0, 0, 1],
            "torch"
        );
        assert_eq!(
            Message::Ping(0x0102).encode(),
            [0x30, 8, 0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0]
        );
        let video = Message::Video(FramePacket {
            is_config: false,
            is_key_frame: true,
            pts_us: 1,
            data: vec![0xaa],
        })
        .encode();
        assert_eq!(video, [0x10, 10, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2, 0xaa]);
        let start = Message::Start(Start {
            camera: "0".into(),
            width: 640,
            height: 480,
            fps: 30,
            bitrate: 1,
        })
        .encode();
        assert_eq!(
            std::str::from_utf8(&start[5..]).unwrap(),
            r#"{"camera":"0","width":640,"height":480,"fps":30,"bitrate":1}"#
        );
    }

    #[test]
    fn a_camera_and_a_size_are_chosen_as_a_person_would() {
        let camera = |id: &str, lens, sizes: &[(u32, u32)]| Camera {
            id: id.into(),
            lens,
            sizes: sizes.to_vec(),
            zoom: None,
            torch: false,
        };
        let cameras = [
            camera(
                "0",
                Lens::Back,
                &[(4000, 3000), (3840, 2160), (1920, 1080), (640, 480)],
            ),
            camera("1", Lens::Front, &[(3840, 2160), (2560, 1440)]),
        ];
        let chosen = |id, lens| choose_camera(&cameras, id, lens).map(|c| c.id.as_str());
        assert_eq!(chosen(Some("1"), Lens::Back), Some("1"));
        assert_eq!(chosen(Some("7"), Lens::Front), Some("1"));
        assert_eq!(chosen(None, Lens::External), Some("0"));
        assert_eq!(choose_camera(&[], None, Lens::Back), None);

        let any = |_, _| true;
        let small = |w: u32, h: u32| w * h <= 3840 * 2160;
        assert_eq!(cameras[0].size(SizeWanted::Usual, any), Some((1920, 1080)));
        assert_eq!(cameras[1].size(SizeWanted::Usual, any), Some((2560, 1440)));
        assert_eq!(
            cameras[0].size(SizeWanted::Largest, any),
            Some((4000, 3000))
        );
        assert_eq!(
            cameras[0].size(SizeWanted::Largest, small),
            Some((3840, 2160))
        );
        assert_eq!(
            cameras[0].size(SizeWanted::Exactly(1280, 720), any),
            Some((1280, 720))
        );
        assert_eq!(
            cameras[0].size(SizeWanted::Exactly(4000, 3000), small),
            None
        );
        assert_eq!(cameras[1].size(SizeWanted::Usual, |_, _| false), None);
    }

    #[test]
    fn a_kind_from_the_future_is_skipped() {
        let mut r = Reassembler::default();
        r.feed(&[0x55, 3, 0, 0, 0, 1, 2, 3]);
        r.feed(&Message::Stop.encode());
        assert_eq!(r.next().unwrap(), Some(Message::Unknown(0x55)));
        assert_eq!(r.next().unwrap(), Some(Message::Stop));
        assert_eq!(r.next().unwrap(), None);
    }

    #[test]
    fn a_hello_with_fields_from_the_future_and_none_of_the_optional_ones_reads() {
        let json = br#"{"protocol":1,"app":"9","device":"d","android":36,"new":true,
            "cameras":[{"id":"1","lens":"front","sizes":[[640,480]],"hdr":true}]}"#;
        let mut bytes = vec![0x01];
        bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
        bytes.extend_from_slice(json);
        let mut r = Reassembler::default();
        r.feed(&bytes);
        let Some(Message::Hello(h)) = r.next().unwrap() else {
            panic!("not a hello");
        };
        assert_eq!(h.cameras[0].lens, Lens::Front);
        assert_eq!((h.cameras[0].zoom, h.cameras[0].torch), (None, false));
    }

    #[test]
    fn nonsense_is_an_error_not_a_wait() {
        let mut r = Reassembler::default();
        r.feed(&[0x10, 0xff, 0xff, 0xff, 0xff]);
        assert!(matches!(r.next(), Err(Error::AccessoryProtocol(_))));
        let mut r = Reassembler::default();
        r.feed(&[0x01, 2, 0, 0, 0, b'n', b'o']);
        assert!(matches!(r.next(), Err(Error::AccessoryProtocol(_))));
        let mut r = Reassembler::default();
        r.feed(&[0x10, 2, 0, 0, 0, 1, 2]);
        assert!(matches!(r.next(), Err(Error::AccessoryProtocol(_))));
    }

    #[test]
    fn a_reset_is_found_after_whatever_came_before() {
        let token = *b"fedcba9876543210";
        // The tail of a video message the last session left, then the answer.
        let mut stream = vec![0x10, 0xff, 0xff, 0x01, 0x06, 9, 9, 9];
        assert_eq!(after_reset(&stream, &token), None);
        stream.extend(Message::Reset(token).encode());
        assert_eq!(after_reset(&stream, &token), Some(&[][..]));
        stream.extend(Message::Ping(1).encode());
        let rest = after_reset(&stream, &token).unwrap();
        let mut incoming = Reassembler::default();
        incoming.feed(rest);
        assert_eq!(incoming.next().unwrap(), Some(Message::Ping(1)));
        // Another session's token is not this one's.
        assert_eq!(after_reset(&stream, b"0000000000000000"), None);
    }

    /// `testdata/accessory/messages.txt` is every message as it goes on the link,
    /// one a line as hex. The app's tests (`android/`, `WireTest.kt`) read the same
    /// file, which is what keeps the two halves in step. `SQUIGL_BLESS=1` rewrites it.
    #[test]
    fn the_messages_are_the_ones_the_app_is_tested_against() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/testdata/accessory/messages.txt"
        );
        let written: String = every_message()
            .iter()
            .map(|m| {
                let hex: String = m.encode().iter().map(|b| format!("{b:02x}")).collect();
                format!("{hex}\n")
            })
            .collect();
        if std::env::var_os("SQUIGL_BLESS").is_some() {
            std::fs::write(path, &written).unwrap();
        }
        // Line by line: a Windows checkout may end them with CR LF.
        let recorded: String = std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(
            recorded, written,
            "the wire format changed: see the test's comment"
        );
        // And read back, they are the same messages.
        let mut r = Reassembler::default();
        for line in recorded.lines() {
            let bytes: Vec<u8> = (0..line.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&line[i..i + 2], 16).unwrap())
                .collect();
            r.feed(&bytes);
        }
        for message in every_message() {
            assert_eq!(r.next().unwrap(), Some(message));
        }
    }
}
