//! The phone over USB as an Android Open Accessory, talking to squigl's own app on
//! it: no ADB, no network (roadmap spike S9). [`wire`] is what the two say to each
//! other; an [`AccessorySession`] is the host's half of the conversation over any
//! [`LinkReader`]/[`LinkWriter`] pair -- the USB endpoints, or, for tests, the
//! in-memory ones `testing::FakePhone` answers (the `testing` feature).
//!
//! A session goes: tell the app to start over and take its [`wire::Hello`]
//! ([`AccessorySession::open`]), which lists the cameras; [`start`](AccessorySession::start) one; then
//! [`run`](AccessorySession::run), which blocks decoding as
//! [`crate::CameraSession::run`] does. Zoom and torch are absolute and reported
//! back, through an [`AccessoryControl`] usable from any thread meanwhile.

pub mod usb;
pub mod wire;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

use crate::decode::{Backend, Decoder};
use crate::error::{Error, Result};
use crate::packet::CodecMeta;
use crate::replay::Recorder;
use crate::session::STALL_TIMEOUT;
use crate::sink::FrameSink;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wire::{CameraState, Hello, Message, Reassembler, Start};

/// How long the app has to say hello: Android starts it when the accessory
/// attaches, and the first time it asks the person whether it may.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the app has to answer a [`Start`]: opening a camera and an encoder.
pub const START_TIMEOUT: Duration = Duration::from_secs(10);

/// How long an app that should be running already has to answer.
const REVIVE_TIMEOUT: Duration = Duration::from_millis(2500);

/// How often the app is asked to start over until it answers.
const RESET_INTERVAL: Duration = Duration::from_secs(1);

/// Sixteen bytes no earlier session chose: nothing secret, only unlikely to be in
/// the stream already.
fn token() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher};
    let mut token = [0u8; 16];
    for half in token.chunks_mut(8) {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        half.copy_from_slice(&hasher.finish().to_le_bytes());
    }
    token
}

/// How long one [`LinkReader::read`] waits, so `stop` is noticed promptly.
const POLL: Duration = Duration::from_millis(100);

/// The receiving half of a link to the app.
pub trait LinkReader: Send {
    /// The next bytes to arrive (any number, in order), or `None` when `timeout`
    /// passed with nothing. [`Error::AccessoryClosed`] once the link is gone.
    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>>;
}

/// The sending half.
pub trait LinkWriter: Send {
    /// Sends all of `bytes`.
    fn write(&mut self, bytes: &[u8]) -> Result<()>;
}

type SharedWriter = Arc<Mutex<Box<dyn LinkWriter>>>;

fn send(writer: &SharedWriter, message: &Message) -> Result<()> {
    writer.lock().expect("writer lock").write(&message.encode())
}

/// The running camera's zoom and torch, from any thread while
/// [`AccessorySession::run`] blocks.
#[derive(Clone)]
pub struct AccessoryControl {
    writer: SharedWriter,
    state: Arc<Mutex<CameraState>>,
}

impl AccessoryControl {
    /// Asks for this zoom ratio; the app clamps it to the camera's range and
    /// reports what it set ([`state`](Self::state)).
    pub fn set_zoom(&self, ratio: f32) -> Result<()> {
        send(&self.writer, &Message::SetZoom(ratio))
    }

    pub fn set_torch(&self, on: bool) -> Result<()> {
        send(&self.writer, &Message::SetTorch(on))
    }

    /// Asks the encoder for a key frame (a decoder that lost its place).
    pub fn request_key_frame(&self) -> Result<()> {
        send(&self.writer, &Message::KeyFrame)
    }

    /// What the app last reported.
    pub fn state(&self) -> CameraState {
        *self.state.lock().expect("state lock")
    }
}

pub struct AccessorySession {
    reader: Box<dyn LinkReader>,
    writer: SharedWriter,
    incoming: Reassembler,
    hello: Hello,
    meta: Option<CodecMeta>,
    state: Arc<Mutex<CameraState>>,
    backend: Backend,
    recorder: Option<Recorder<Box<dyn Write + Send>>>,
    frames_decoded: u64,
}

impl AccessorySession {
    /// The phone on USB, ready to [`start`](Self::start): finds it, puts it into
    /// accessory mode ([`usb::connect`]) and [`open`](Self::open)s the link.
    /// `Ok(None)` when `stop` was set first.
    ///
    /// A phone that was an accessory already (squigl was restarted, the cable
    /// stayed in) should answer at once. When it does not, the app is gone, and
    /// the phone is reset so that Android starts it afresh;
    /// [`Error::AppNotAnswering`] where that cannot be done.
    pub fn connect_usb(backend: Backend, stop: &AtomicBool) -> Result<Option<Self>> {
        let Some(link) = usb::connect(stop)? else {
            return Ok(None);
        };
        if link.fresh {
            return Self::open(link.reader, link.writer, backend, stop);
        }
        match Self::open_within(link.reader, link.writer, backend, REVIVE_TIMEOUT, stop) {
            Err(Error::AccessoryTimeout(_)) => {
                log::info!("the phone is an accessory but its app does not answer: resetting it");
                if !usb::reset_accessory()? {
                    return Err(Error::AppNotAnswering);
                }
                let Some(link) = usb::connect(stop)? else {
                    return Ok(None);
                };
                Self::open(link.reader, link.writer, backend, stop)
            }
            other => other,
        }
    }

    /// Has the app start over and takes its hello: on a link that has just come
    /// up, or one an earlier session left. `Ok(None)` when `stop` was set first;
    /// [`Error::AccessoryTimeout`] after [`HELLO_TIMEOUT`].
    pub fn open(
        reader: Box<dyn LinkReader>,
        writer: Box<dyn LinkWriter>,
        backend: Backend,
        stop: &AtomicBool,
    ) -> Result<Option<Self>> {
        Self::open_within(reader, writer, backend, HELLO_TIMEOUT, stop)
    }

    /// [`open`](Self::open) with another patience.
    pub fn open_within(
        reader: Box<dyn LinkReader>,
        writer: Box<dyn LinkWriter>,
        backend: Backend,
        timeout: Duration,
        stop: &AtomicBool,
    ) -> Result<Option<Self>> {
        let mut session = Self {
            reader,
            writer: Arc::new(Mutex::new(writer)),
            incoming: Reassembler::default(),
            hello: Hello {
                protocol: 0,
                app: String::new(),
                device: String::new(),
                android: 0,
                cameras: Vec::new(),
            },
            meta: None,
            state: Arc::default(),
            backend,
            recorder: None,
            frames_decoded: 0,
        };
        // The app may not be reading yet (Android is still starting it, or asking
        // the person whether it may), or may be where the last session left it:
        // ask it to start over until it answers, and read from after the answer.
        let token = token();
        let began = Instant::now();
        let mut stream = Vec::new();
        let mut asked: Option<Instant> = None;
        let rest = loop {
            if stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
            if began.elapsed() > timeout {
                return Err(Error::AccessoryTimeout(timeout));
            }
            if asked.is_none_or(|at| at.elapsed() > RESET_INTERVAL) {
                match send(&session.writer, &Message::Reset(token)) {
                    Ok(()) | Err(Error::AccessoryTimeout(_)) => {}
                    Err(e) => return Err(e),
                }
                asked = Some(Instant::now());
            }
            if let Some(bytes) = session.reader.read(POLL)? {
                stream.extend_from_slice(&bytes);
                if let Some(rest) = wire::after_reset(&stream, &token) {
                    break rest.to_vec();
                }
                // Only the end can still become the answer.
                let keep = stream.len().min(32);
                stream.drain(..stream.len() - keep);
            }
        };
        session.incoming.feed(&rest);
        let hello = session.wait(timeout.saturating_sub(began.elapsed()), stop, |m| match m {
            Message::Hello(h) => Ok(Some(h)),
            _ => Ok(None),
        })?;
        let Some(hello) = hello else {
            return Ok(None);
        };
        if hello.protocol != wire::PROTOCOL {
            return Err(Error::AccessoryProtocol(format!(
                "the app speaks version {} of the link, this squigl version {}: update the older one",
                hello.protocol,
                wire::PROTOCOL
            )));
        }
        log::info!(
            "{} (Android API {}), app {}: {} camera(s)",
            hello.device,
            hello.android,
            hello.app,
            hello.cameras.len()
        );
        session.hello = hello;
        Ok(Some(session))
    }

    /// Ends the session (the app is told to stop its camera) and gives the link
    /// back, for another to be [`open`](Self::open)ed on it.
    pub fn into_link(mut self) -> (Box<dyn LinkReader>, Box<dyn LinkWriter>) {
        struct Gone;
        impl LinkReader for Gone {
            fn read(&mut self, _: Duration) -> Result<Option<Vec<u8>>> {
                Err(Error::AccessoryClosed)
            }
        }
        // The writer may still be held by an `AccessoryControl`: share it.
        struct Shared(SharedWriter);
        impl LinkWriter for Shared {
            fn write(&mut self, bytes: &[u8]) -> Result<()> {
                self.0.lock().expect("writer lock").write(bytes)
            }
        }
        let reader = std::mem::replace(&mut self.reader, Box::new(Gone));
        (reader, Box::new(Shared(self.writer.clone())))
    }

    /// Who is at the other end, and its cameras.
    pub fn hello(&self) -> &Hello {
        &self.hello
    }

    /// Starts a camera. The size returned is the one frames will have (the app may
    /// not have the size asked for exactly). `Ok(None)` when `stop` was set first.
    pub fn start(&mut self, start: &Start, stop: &AtomicBool) -> Result<Option<CodecMeta>> {
        send(&self.writer, &Message::Start(start.clone()))?;
        let state = self.state.clone();
        let started = self.wait(START_TIMEOUT, stop, |m| match m {
            Message::Started(s) => Ok(Some(s)),
            Message::Failure(f) => Err(Error::PhoneRefused {
                code: f.code,
                message: f.message,
            }),
            Message::CameraState(s) => {
                *state.lock().expect("state lock") = s;
                Ok(None)
            }
            _ => Ok(None),
        })?;
        Ok(started.map(|s| {
            let meta = CodecMeta {
                width: s.width,
                height: s.height,
            };
            self.meta = Some(meta);
            meta
        }))
    }

    /// The running stream's size, once [`start`](Self::start)ed.
    pub fn meta(&self) -> Option<CodecMeta> {
        self.meta
    }

    pub fn control(&self) -> AccessoryControl {
        AccessoryControl {
            writer: self.writer.clone(),
            state: self.state.clone(),
        }
    }

    pub fn frames_decoded(&self) -> u64 {
        self.frames_decoded
    }

    /// Tees every packet [`run`](Self::run) reads into `out` as a
    /// [`crate::replay`] recording. Call after [`start`](Self::start) and before
    /// `run`.
    pub fn record_to(&mut self, out: impl Write + Send + 'static) -> Result<()> {
        let meta = self
            .meta
            .ok_or_else(|| Error::Recording("nothing to record: no camera started".into()))?;
        self.recorder = Some(Recorder::new(Box::new(out) as Box<dyn Write + Send>, meta)?);
        Ok(())
    }

    /// Reads messages until `pick` takes one, `timeout` passes
    /// ([`Error::AccessoryTimeout`]) or `stop` is set (`Ok(None)`).
    fn wait<T>(
        &mut self,
        timeout: Duration,
        stop: &AtomicBool,
        mut pick: impl FnMut(Message) -> Result<Option<T>>,
    ) -> Result<Option<T>> {
        let began = Instant::now();
        loop {
            while let Some(message) = self.incoming.next()? {
                if let Some(found) = pick(message)? {
                    return Ok(Some(found));
                }
            }
            if stop.load(Ordering::Relaxed) {
                return Ok(None);
            }
            if began.elapsed() > timeout {
                return Err(Error::AccessoryTimeout(timeout));
            }
            if let Some(bytes) = self.reader.read(POLL)? {
                self.incoming.feed(&bytes);
            }
        }
    }

    /// Blocks, decoding the stream and handing each frame to `sink`, until `stop`
    /// is set (`Ok`), the link goes ([`Error::AccessoryClosed`]), nothing arrives
    /// for [`STALL_TIMEOUT`] ([`Error::StreamStalled`]), the app reports a failure
    /// or restarts at another size ([`Error::StreamResized`]), or the sink fails.
    pub fn run<S: FrameSink + ?Sized>(&mut self, sink: &mut S, stop: &AtomicBool) -> Result<()> {
        let meta = self
            .meta
            .ok_or_else(|| Error::AccessoryProtocol("run before a camera was started".into()))?;
        let mut decoder = Decoder::with_backend(self.backend)?;
        log::debug!("decoding with {}", decoder.backend().name());

        // As for the ADB session: one bad packet must not end an hours-long
        // session, but a stream that never decodes must surface.
        const MAX_CONSECUTIVE_DECODE_ERRORS: u32 = 300;
        let mut consecutive_errors = 0u32;
        let mut decoded_any = false;
        let mut last_data = Instant::now();
        loop {
            while let Some(message) = self.incoming.next()? {
                match message {
                    Message::Video(packet) => {
                        if let Some(recorder) = &mut self.recorder {
                            recorder.packet(&packet)?;
                        }
                        match decoder.decode(&packet.data) {
                            Ok(Some(frame)) => {
                                self.frames_decoded += 1;
                                decoded_any = true;
                                consecutive_errors = 0;
                                sink.frame(&frame)?;
                            }
                            Ok(None) => {}
                            Err(e) => {
                                consecutive_errors += 1;
                                if consecutive_errors == 30 {
                                    // Most likely a lost reference: start afresh.
                                    let _ = send(&self.writer, &Message::KeyFrame);
                                }
                                if consecutive_errors >= MAX_CONSECUTIVE_DECODE_ERRORS {
                                    if decoded_any {
                                        return Err(e);
                                    }
                                    return Err(Error::Decode(format!(
                                        "no frame decoded after {consecutive_errors} attempts \
                                         at {}x{}: {e}",
                                        meta.width, meta.height
                                    )));
                                }
                            }
                        }
                    }
                    Message::CameraState(state) => {
                        *self.state.lock().expect("state lock") = state;
                    }
                    Message::Started(s) if (s.width, s.height) != (meta.width, meta.height) => {
                        return Err(Error::StreamResized {
                            width: s.width,
                            height: s.height,
                        });
                    }
                    Message::Failure(f) => {
                        return Err(Error::PhoneRefused {
                            code: f.code,
                            message: f.message,
                        });
                    }
                    _ => {}
                }
            }
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            match self.reader.read(POLL)? {
                Some(bytes) => {
                    last_data = Instant::now();
                    self.incoming.feed(&bytes);
                }
                None if last_data.elapsed() > STALL_TIMEOUT => {
                    return Err(Error::StreamStalled(STALL_TIMEOUT));
                }
                None => {}
            }
        }
    }
}

impl Drop for AccessorySession {
    fn drop(&mut self) {
        // So the phone lets go of the camera now, not when it notices the silence.
        // (An app that never answered is not there to be told.)
        if self.hello.protocol != 0 {
            let _ = send(&self.writer, &Message::Stop);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{FakePhone, FakePhoneOptions};
    use super::*;
    use crate::decode::YuvFrame;

    fn opened(options: FakePhoneOptions) -> (AccessorySession, FakePhone) {
        let (reader, writer, phone) = FakePhone::start(options);
        let stop = AtomicBool::new(false);
        let session = AccessorySession::open(reader, writer, Backend::default(), &stop)
            .unwrap()
            .unwrap();
        (session, phone)
    }

    fn start_of(session: &AccessorySession) -> Start {
        let camera = &session.hello().cameras[0];
        Start {
            camera: camera.id.clone(),
            width: camera.sizes[0].0,
            height: camera.sizes[0].1,
            fps: 30,
            bitrate: 2_000_000,
        }
    }

    #[test]
    fn a_session_streams_what_the_phone_sends_and_records_it() {
        let (mut session, _phone) = opened(FakePhoneOptions::default());
        assert_eq!(session.hello().device, "fake phone");
        let stop = AtomicBool::new(false);
        let meta = session.start(&start_of(&session), &stop).unwrap().unwrap();
        assert_eq!((meta.width, meta.height), (320, 240));

        let recording = Arc::new(Mutex::new(Vec::new()));
        struct Tee(Arc<Mutex<Vec<u8>>>);
        impl Write for Tee {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        session.record_to(Tee(recording.clone())).unwrap();

        let mut sizes = Vec::new();
        let mut sink = |f: &YuvFrame| {
            sizes.push((f.width, f.height));
            if sizes.len() == 5 {
                stop.store(true, Ordering::Relaxed);
            }
            Ok(())
        };
        session.run(&mut sink, &stop).unwrap();
        assert_eq!(sizes, vec![(320, 240); 5]);
        assert_eq!(session.frames_decoded(), 5);
        drop(session);

        // The recording plays back as the same pictures.
        let bytes = recording.lock().unwrap().clone();
        let mut replay =
            crate::Replay::new(std::io::Cursor::new(bytes), Backend::default()).unwrap();
        let stop = AtomicBool::new(false);
        let mut played = 0;
        replay
            .run(
                &mut |f: &YuvFrame| {
                    assert_eq!((f.width, f.height), (320, 240));
                    played += 1;
                    Ok(())
                },
                &stop,
            )
            .unwrap();
        assert_eq!(played, 5);
    }

    #[test]
    fn zoom_and_torch_reach_the_phone_and_come_back_as_it_set_them() {
        let (mut session, phone) = opened(FakePhoneOptions::default());
        let stop = Arc::new(AtomicBool::new(false));
        session.start(&start_of(&session), &stop).unwrap().unwrap();
        let control = session.control();
        assert_eq!(control.state().zoom, Some(1.0));

        let running = {
            let stop = stop.clone();
            std::thread::spawn(move || session.run(&mut |_: &YuvFrame| Ok(()), &stop))
        };
        control.set_zoom(40.0).unwrap(); // beyond the range: the phone clamps
        control.set_torch(true).unwrap();
        let began = Instant::now();
        while control.state()
            != (CameraState {
                zoom: Some(8.0),
                torch: Some(true),
            })
        {
            assert!(
                began.elapsed() < Duration::from_secs(5),
                "{:?}",
                control.state()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(phone.camera(), (8.0, true));
        stop.store(true, Ordering::Relaxed);
        running.join().unwrap().unwrap();
    }

    #[test]
    fn a_refusal_is_reported_with_its_code() {
        let (mut session, _phone) = opened(FakePhoneOptions {
            refuse: Some("camera-in-use"),
            ..Default::default()
        });
        let stop = AtomicBool::new(false);
        match session.start(&start_of(&session), &stop) {
            Err(Error::PhoneRefused { code, .. }) => assert_eq!(code, "camera-in-use"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_unplugged_phone_ends_the_session() {
        let (mut session, phone) = opened(FakePhoneOptions::default());
        let stop = AtomicBool::new(false);
        session.start(&start_of(&session), &stop).unwrap().unwrap();
        let mut frames = 0;
        let mut phone = Some(phone);
        let result = session.run(
            &mut |_: &YuvFrame| {
                frames += 1;
                if frames == 2 {
                    phone.take(); // dropped: the link goes
                }
                Ok(())
            },
            &stop,
        );
        assert!(matches!(result, Err(Error::AccessoryClosed)), "{result:?}");
    }

    #[test]
    fn a_second_session_starts_over_on_the_link_the_first_left() {
        let (reader, writer, phone) = FakePhone::start(FakePhoneOptions::default());
        let stop = AtomicBool::new(false);
        let mut first = AccessorySession::open(reader, writer, Backend::default(), &stop)
            .unwrap()
            .unwrap();
        let start = Start {
            camera: "0".into(),
            width: 320,
            height: 240,
            fps: 30,
            bitrate: 1_000_000,
        };
        first.start(&start, &stop).unwrap().unwrap();
        // Left mid-stream: video is on its way when the next one opens.
        std::thread::sleep(Duration::from_millis(100));
        let (reader, writer) = first.into_link();
        let mut second = AccessorySession::open(reader, writer, Backend::default(), &stop)
            .unwrap()
            .unwrap();
        assert_eq!(second.hello().cameras.len(), 1);
        second.start(&start, &stop).unwrap().unwrap();
        let mut frames = 0;
        let enough = AtomicBool::new(false);
        let mut sink = |_: &crate::decode::YuvFrame| -> Result<()> {
            frames += 1;
            enough.store(frames >= 3, Ordering::Relaxed);
            Ok(())
        };
        second.run(&mut sink, &enough).unwrap();
        assert_eq!(phone.starts().len(), 2);
    }

    #[test]
    fn stop_while_waiting_for_the_app_is_not_an_error() {
        let (reader, writer, _phone) = FakePhone::start(FakePhoneOptions {
            silent: true,
            ..Default::default()
        });
        let stop = AtomicBool::new(true);
        assert!(
            AccessorySession::open(reader, writer, Backend::default(), &stop)
                .unwrap()
                .is_none()
        );
    }
}
