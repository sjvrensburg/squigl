//! A phone for tests: the app's half of the link played over in-memory channels,
//! sending openh264-encoded colour bars ([`crate::TestPattern`]). Behind the
//! `testing` feature for the crates whose tests stream through a session.

use super::wire::{
    Camera, CameraState, Failure, Hello, Lens, Message, Reassembler, Started, PROTOCOL,
};
use super::{LinkReader, LinkWriter};
use crate::error::{Error, Result};
use crate::packet::FramePacket;
use crate::test_pattern::TestPattern;
use openh264::encoder::Encoder;
use openh264::formats::YUVBuffer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// The fake's one camera zooms over this range.
pub const ZOOM_RANGE: (f32, f32) = (1.0, 8.0);

#[derive(Debug, Clone)]
pub struct FakePhoneOptions {
    /// The sizes its camera offers, largest first; a start at any other size gets
    /// the first.
    pub sizes: Vec<(u32, u32)>,
    pub fps: u32,
    /// Answer a start with this failure code.
    pub refuse: Option<&'static str>,
    /// Never say hello (an app that is not open).
    pub silent: bool,
    /// Also list a front camera, "1", with no zoom and no torch.
    pub front: bool,
}

impl Default for FakePhoneOptions {
    fn default() -> Self {
        Self {
            sizes: vec![(320, 240)],
            fps: 30,
            refuse: None,
            silent: false,
            front: false,
        }
    }
}

struct ChannelReader(Receiver<Vec<u8>>);

impl LinkReader for ChannelReader {
    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        match self.0.recv_timeout(timeout) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(Error::AccessoryClosed),
        }
    }
}

struct ChannelWriter(Sender<Vec<u8>>);

impl LinkWriter for ChannelWriter {
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.0
            .send(bytes.to_vec())
            .map_err(|_| Error::AccessoryClosed)
    }
}

/// The phone's end. Dropping it is unplugging the phone.
pub struct FakePhone {
    stop: Arc<AtomicBool>,
    camera: Arc<Mutex<(f32, bool)>>,
    starts: Arc<Mutex<Vec<super::wire::Start>>>,
    thread: Option<JoinHandle<()>>,
}

impl FakePhone {
    /// A phone on a new link, and the host's two halves of that link.
    pub fn start(options: FakePhoneOptions) -> (Box<dyn LinkReader>, Box<dyn LinkWriter>, Self) {
        let (to_host, from_phone) = mpsc::channel();
        let (to_phone, from_host) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let camera = Arc::new(Mutex::new((ZOOM_RANGE.0, false)));
        let starts = Arc::new(Mutex::new(Vec::new()));
        let thread = {
            let (stop, camera, starts) = (stop.clone(), camera.clone(), starts.clone());
            std::thread::Builder::new()
                .name("fake-phone".into())
                .spawn(move || play(options, to_host, from_host, &stop, &camera, &starts))
                .expect("spawn the fake phone")
        };
        (
            Box::new(ChannelReader(from_phone)),
            Box::new(ChannelWriter(to_phone)),
            Self {
                stop,
                camera,
                starts,
                thread: Some(thread),
            },
        )
    }

    /// The zoom and torch its camera is at.
    pub fn camera(&self) -> (f32, bool) {
        *self.camera.lock().expect("camera lock")
    }

    /// Every start it was asked for, in order.
    pub fn starts(&self) -> Vec<super::wire::Start> {
        self.starts.lock().expect("starts lock").clone()
    }
}

impl Drop for FakePhone {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Stream {
    pattern: TestPattern,
    encoder: Encoder,
    index: usize,
}

fn play(
    options: FakePhoneOptions,
    to_host: Sender<Vec<u8>>,
    from_host: Receiver<Vec<u8>>,
    stop: &AtomicBool,
    camera: &Mutex<(f32, bool)>,
    starts: &Mutex<Vec<super::wire::Start>>,
) {
    // In pieces, as USB delivers: a message is rarely one read.
    let say = |message: &Message| {
        message
            .encode()
            .chunks(16 * 1024)
            .all(|piece| to_host.send(piece.to_vec()).is_ok())
    };
    let front = std::cell::Cell::new(false);
    let state = || {
        let (zoom, torch) = *camera.lock().expect("camera lock");
        Message::CameraState(if front.get() {
            CameraState::default()
        } else {
            CameraState {
                zoom: Some(zoom),
                torch: Some(torch),
            }
        })
    };
    let hello = || {
        Message::Hello(Hello {
            protocol: PROTOCOL,
            app: "fake".into(),
            device: "fake phone".into(),
            android: 33,
            cameras: {
                let mut cameras = vec![Camera {
                    id: "0".into(),
                    lens: Lens::Back,
                    sizes: options.sizes.clone(),
                    zoom: Some(ZOOM_RANGE),
                    torch: true,
                }];
                if options.front {
                    cameras.push(Camera {
                        id: "1".into(),
                        lens: Lens::Front,
                        sizes: options.sizes.clone(),
                        zoom: None,
                        torch: false,
                    });
                }
                cameras
            },
        })
    };
    let mut incoming = Reassembler::default();
    let mut stream: Option<Stream> = None;
    let frame_time = Duration::from_secs(1) / options.fps.max(1);
    while !stop.load(Ordering::Relaxed) {
        loop {
            match from_host.try_recv() {
                Ok(bytes) => incoming.feed(&bytes),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        while let Ok(Some(message)) = incoming.next() {
            let alive = match message {
                Message::Start(start) => {
                    starts.lock().expect("starts lock").push(start.clone());
                    if let Some(code) = options.refuse {
                        say(&Message::Failure(Failure {
                            code: code.into(),
                            message: format!("the fake phone refuses: {code}"),
                        }))
                    } else {
                        front.set(start.camera == "1");
                        // A camera starts at 1x with its torch off.
                        *camera.lock().expect("camera lock") = (ZOOM_RANGE.0, false);
                        let asked = (start.width, start.height);
                        let (w, h) = if options.sizes.contains(&asked) {
                            asked
                        } else {
                            options.sizes[0]
                        };
                        stream = Some(Stream {
                            pattern: TestPattern::new(w as usize, h as usize),
                            encoder: Encoder::new().expect("openh264 encoder"),
                            index: 0,
                        });
                        // The state first, so it is known once the start is answered.
                        say(&state())
                            && say(&Message::Started(Started {
                                width: w,
                                height: h,
                            }))
                    }
                }
                Message::Stop => {
                    stream = None;
                    true
                }
                Message::Reset(_) if options.silent => true,
                Message::Reset(token) => {
                    stream = None;
                    say(&Message::Reset(token)) && say(&hello())
                }
                Message::KeyFrame => {
                    if let Some(s) = &mut stream {
                        s.encoder.force_intra_frame();
                    }
                    true
                }
                Message::SetZoom(ratio) => {
                    camera.lock().expect("camera lock").0 = ratio.clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
                    say(&state())
                }
                Message::SetTorch(on) => {
                    camera.lock().expect("camera lock").1 = on;
                    say(&state())
                }
                Message::Ping(n) => say(&Message::Pong(n)),
                _ => true,
            };
            if !alive {
                return;
            }
        }
        if let Some(s) = &mut stream {
            let frame = s.pattern.frame(s.index);
            let mut yuv = frame.y;
            yuv.extend_from_slice(&frame.u);
            yuv.extend_from_slice(&frame.v);
            let data = s
                .encoder
                .encode(&YUVBuffer::from_vec(yuv, frame.width, frame.height))
                .expect("encode")
                .to_vec();
            let sent = say(&Message::Video(FramePacket {
                is_config: false,
                is_key_frame: s.index == 0,
                pts_us: s.index as u64 * frame_time.as_micros() as u64,
                data,
            }));
            if !sent {
                return;
            }
            s.index += 1;
            std::thread::sleep(frame_time);
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
