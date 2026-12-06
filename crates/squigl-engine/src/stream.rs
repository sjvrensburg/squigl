//! The camera worker thread: connects to the phone on USB (or plays a recording),
//! decodes, and publishes the latest frame for the UI, reconnecting with backoff when
//! the stream drops (the same policy as the `squigl-cli` CLI). Optionally tees every
//! frame to a V4L2 device too.

use crate::rectify::Rectifier;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use squigl_core::accessory::{
    usb, wire, AccessoryControl, AccessorySession, LinkReader, LinkWriter,
};
use squigl_core::convert::rgba_to_i420;
use squigl_core::decode::{Backend, YuvFrame};
use squigl_core::sink::FrameSink;
use squigl_core::{Facing, Replay, TestPattern};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What the worker is doing, for the status bar.
#[derive(Debug, Clone)]
pub enum Status {
    Connecting,
    Streaming {
        width: u32,
        height: u32,
    },
    /// The last attempt failed (or the stream ended); retrying after the backoff.
    Waiting {
        reason: String,
        retry_at: Instant,
        /// What a person can do about it, when it is something they can.
        problem: Option<Problem>,
    },
    Stopped,
}

#[derive(Debug, Clone, Copy)]
pub enum Resolution {
    PhoneDefault,
    Max,
    Fixed(u32, u32),
}

/// Why a source is not delivering, in terms of what a person can do about it: a
/// front end's guidance follows it. Worked out from the error by [`classify`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Problem {
    /// Another app has the phone's camera.
    CameraInUse,
    /// The file to show or play is not there or cannot be read.
    FileMissing,
    /// Nothing plugged in looks like a phone.
    UsbNoPhone,
    /// A phone is there and would not go into accessory mode (on Windows, USB
    /// debugging is off).
    UsbSwitch,
    /// The phone is in accessory mode and this computer may not open it (the
    /// udev rule on Linux, the driver on Windows).
    UsbAccess,
    /// The phone is ready and squigl's app on it does not answer: it is not
    /// installed, Android is still asking whether to open it, or it was closed.
    AppSilent,
    /// The person pressed Stop in the app. Nothing is retried until they say so.
    StoppedOnPhone,
    /// The app may not use the phone's camera.
    CameraDenied,
    /// Something else; the reason says what.
    Other,
}

/// What [`Problem`] an error from a source is.
pub fn classify(error: &anyhow::Error) -> Problem {
    use squigl_core::Error as E;
    for cause in error.chain() {
        if let Some(e) = cause.downcast_ref::<E>() {
            match e {
                E::Recording(_) => return Problem::FileMissing,
                E::NoUsbPhone => return Problem::UsbNoPhone,
                E::UsbSwitchRefused(_) => return Problem::UsbSwitch,
                E::UsbAccess(_) => return Problem::UsbAccess,
                E::AccessoryTimeout(_) | E::AppNotAnswering => return Problem::AppSilent,
                E::PhoneRefused { code, .. } => match code.as_str() {
                    "stopped" => return Problem::StoppedOnPhone,
                    "camera-in-use" => return Problem::CameraInUse,
                    "permission" => return Problem::CameraDenied,
                    _ => {}
                },
                _ => {}
            }
        }
        if cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            || cause
                .downcast_ref::<image::ImageError>()
                .is_some_and(|e| matches!(e, image::ImageError::IoError(_)))
        {
            return Problem::FileMissing;
        }
    }
    Problem::Other
}

/// Where the worker's frames come from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "path", rename_all = "kebab-case")]
pub enum SourceSpec {
    /// A recording made with `squigl-cli --record`, looping.
    Replay(PathBuf),
    /// A still image -- a scanned or photographed page -- shown as one frame.
    Image(PathBuf),
    /// Synthetic colour bars.
    TestPattern,
    /// The phone over USB as an accessory, with squigl's app on it
    /// (`squigl_core::accessory`), per [`StreamConfig::options`] and `resolution`.
    Usb,
}

/// Which camera controls the current source has; a front end shows only these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub zoom: bool,
    pub torch: bool,
    pub facing: bool,
}

impl SourceSpec {
    /// What the source can do before anything is known of it: nothing. A phone's
    /// controls are its camera's ([`Shared::capabilities`]).
    pub fn capabilities(&self) -> Capabilities {
        Capabilities {
            zoom: false,
            torch: false,
            facing: false,
        }
    }

    /// The source for a file a user picked or dropped: a recording (`.sqrec`) plays,
    /// anything else is opened as an image.
    pub fn for_file(path: PathBuf) -> Self {
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("sqrec"))
        {
            SourceSpec::Replay(path)
        } else {
            SourceSpec::Image(path)
        }
    }

    /// What to call it in a status line: "phone", or the file's name.
    pub fn describe(&self) -> String {
        match self {
            SourceSpec::Replay(path) | SourceSpec::Image(path) => path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into(),
            ),
            SourceSpec::TestPattern => "test pattern".to_string(),
            SourceSpec::Usb => "phone".to_string(),
        }
    }
}

/// How the phone's camera is asked for, and which decoder reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct PhoneOptions {
    /// The camera facing this way, unless one was picked by id.
    pub facing: Facing,
    pub max_fps: Option<u32>,
    /// Target H.264 bitrate in bits per second; `None` is 8 Mbit/s.
    pub bitrate_bps: Option<u32>,
    /// Which H.264 decoder to use, for recordings too.
    pub decoder: Backend,
    /// The zoom ratio to bring the camera to; `None` is 1.0.
    pub zoom: Option<f32>,
    pub torch: bool,
}

impl Default for PhoneOptions {
    fn default() -> Self {
        Self {
            facing: Facing::Back,
            max_fps: None,
            bitrate_bps: None,
            decoder: Backend::default(),
            zoom: None,
            torch: false,
        }
    }
}

/// Everything the worker needs to (re)connect. Changing the facing or the source
/// takes effect on the next connection, which [`Shared::restart`] forces.
#[derive(Debug, Clone)]
pub struct StreamConfig {
    /// Where frames come from. The phone settings below are kept whichever it is,
    /// so going back to the phone picks them up again.
    pub source: SourceSpec,
    pub options: PhoneOptions,
    pub resolution: Resolution,
    /// Also write frames to this v4l2loopback device (Linux only; always `None`
    /// elsewhere).
    pub tee_device: Option<PathBuf>,
}

pub struct Shared {
    stop: AtomicBool,
    restart: AtomicBool,
    frames: AtomicU64,
    /// The newest frame and its number (the `frames` count when it arrived), as it
    /// is shown: squared up when the rectified view has a transform.
    latest: Mutex<Option<(u64, Arc<YuvFrame>)>>,
    /// The newest frame as the source gave it. Held while `latest` is made from it,
    /// so a frame and a [`republish`](Self::republish) cannot overtake each other.
    raw: Mutex<Option<Arc<YuvFrame>>>,
    /// The rectified view ([`crate::rectify`]).
    rectifier: Rectifier,
    /// The source sends one frame and no more (an image).
    still: AtomicBool,
    status: Mutex<Status>,
    /// Bumped on every status change, so a watcher can tell without comparing.
    status_changes: AtomicU64,
    config: Mutex<StreamConfig>,
    /// The cameras the app listed in its hello.
    usb_cameras: Mutex<Vec<wire::Camera>>,
    /// The camera asked for by id ([`Shared::use_camera`]); otherwise the one
    /// facing as the config says.
    usb_choice: Mutex<Option<String>>,
    /// The streaming session's controls. Zoom is any ratio in range and the
    /// app reports where it is, so nothing is walked in steps.
    accessory: Mutex<Option<AccessoryControl>>,
    /// A link handed over by [`Shared::attach`] for the worker to take.
    attached: Mutex<Option<AttachedLink>>,
    /// Once a link was attached, the worker leaves the real USB alone.
    attach_only: AtomicBool,
}

type AttachedLink = (Box<dyn LinkReader>, Box<dyn LinkWriter>);

/// One step of [`Shared::step_zoom`].
pub const ZOOM_STEP: f32 = 1.0625;

impl Shared {
    /// The most recently decoded frame, if any.
    pub fn latest(&self) -> Option<Arc<YuvFrame>> {
        self.latest
            .lock()
            .unwrap()
            .as_ref()
            .map(|(_, f)| Arc::clone(f))
    }

    /// The most recently decoded frame with its number (counting from 1 over the
    /// worker's life).
    pub fn latest_numbered(&self) -> Option<(u64, Arc<YuvFrame>)> {
        self.latest.lock().unwrap().clone()
    }

    /// The rectified view's state: what frames go through before they are shown.
    pub fn rectifier(&self) -> &Rectifier {
        &self.rectifier
    }

    /// The newest frame as the source gave it, before any squaring up.
    pub fn latest_raw(&self) -> Option<Arc<YuvFrame>> {
        self.raw.lock().unwrap().clone()
    }

    /// Shows the newest raw frame again, as the rectified view now has it: for when
    /// that changed and the source may not send another frame (an image) or soon.
    /// The frame gets a new number. Returns whether there was one.
    pub fn republish(&self) -> bool {
        let raw = self.raw.lock().unwrap();
        let Some(frame) = raw.as_ref() else {
            return false;
        };
        self.publish(frame);
        true
    }

    /// Puts `raw` (the caller holds the raw frame's lock) up as the newest frame.
    fn publish(&self, raw: &Arc<YuvFrame>) {
        let still = self.still.load(Ordering::Relaxed);
        let shown = match self.rectifier.apply(raw, still) {
            Some(squared) => Arc::new(squared),
            None => Arc::clone(raw),
        };
        let number = self.frames.fetch_add(1, Ordering::Relaxed) + 1;
        *self.latest.lock().unwrap() = Some((number, shown));
    }

    /// How many times the status has changed; a different number means
    /// [`status`](Self::status) may say something new.
    pub fn status_changes(&self) -> u64 {
        self.status_changes.load(Ordering::Relaxed)
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Frames decoded since the worker started (all sessions).
    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    pub fn facing(&self) -> Facing {
        self.config.lock().unwrap().options.facing
    }

    pub fn source(&self) -> SourceSpec {
        self.config.lock().unwrap().source.clone()
    }

    /// What the source can do; for the phone, what its camera reported.
    pub fn capabilities(&self) -> Capabilities {
        let source = self.source();
        if source != SourceSpec::Usb {
            return source.capabilities();
        }
        let camera = self.usb_camera();
        Capabilities {
            zoom: camera.as_ref().is_some_and(|c| c.zoom.is_some()),
            torch: camera.as_ref().is_some_and(|c| c.torch),
            // Another camera to switch to.
            facing: self.usb_cameras.lock().unwrap().len() > 1,
        }
    }

    /// The cameras of the phone on USB, as its app listed them; empty until it has.
    pub fn usb_cameras(&self) -> Vec<wire::Camera> {
        self.usb_cameras.lock().unwrap().clone()
    }

    /// The camera of the phone on USB that is (or will be) in use: the one chosen
    /// by [`use_camera`](Self::use_camera), else the first facing as configured,
    /// else the first there is. `None` for another source or before the app's hello.
    pub fn usb_camera(&self) -> Option<wire::Camera> {
        if self.source() != SourceSpec::Usb {
            return None;
        }
        let lens = match self.facing() {
            Facing::Back => wire::Lens::Back,
            Facing::Front => wire::Lens::Front,
        };
        let chosen = self.usb_choice.lock().unwrap().clone();
        let cameras = self.usb_cameras.lock().unwrap();
        wire::choose_camera(&cameras, chosen.as_deref(), lens).cloned()
    }

    /// Switches the phone on USB to the camera with this id (one of
    /// [`usb_cameras`](Self::usb_cameras)), through a restart.
    pub fn use_camera(&self, id: &str) {
        let current = self.usb_camera().map(|c| c.id);
        *self.usb_choice.lock().unwrap() = Some(id.to_string());
        if self.source() == SourceSpec::Usb && current.as_deref() != Some(id) {
            self.restart();
        }
    }

    /// Shows the phone at the other end of this link ([`SourceSpec::Usb`]) in place
    /// of one found on USB: how tests and `--dev-fake-usb` put
    /// `squigl_core::accessory::testing::FakePhone` there. From then on the worker
    /// takes only attached links.
    pub fn attach(&self, reader: Box<dyn LinkReader>, writer: Box<dyn LinkWriter>) {
        self.attach_only.store(true, Ordering::Relaxed);
        *self.attached.lock().unwrap() = Some((reader, writer));
        if self.source() == SourceSpec::Usb {
            self.restart();
        } else {
            self.use_source(SourceSpec::Usb);
        }
    }

    /// The controls of the phone on USB, while it is the source and streaming.
    fn accessory(&self) -> Option<AccessoryControl> {
        if self.source() != SourceSpec::Usb {
            return None;
        }
        self.accessory.lock().unwrap().clone()
    }

    /// The camera's zoom range, once known.
    pub fn zoom_range(&self) -> Option<(f32, f32)> {
        self.usb_camera().and_then(|c| c.zoom)
    }

    /// Switches to `source` (through a restart) unless it is already in use.
    pub fn use_source(&self, source: SourceSpec) {
        let mut cfg = self.config.lock().unwrap();
        if cfg.source != source {
            cfg.source = source;
            // Before the lock goes: see the worker's loop.
            self.restart();
        }
    }

    /// The zoom ratio the user asked for (what a slider should show).
    pub fn zoom(&self) -> f32 {
        let asked = self.config.lock().unwrap().options.zoom.unwrap_or(1.0);
        match self.zoom_range() {
            Some((min, max)) => asked.clamp(min, max),
            None => 1.0,
        }
    }

    /// The zoom ratio the phone says its camera is at right now.
    pub fn zoom_applied(&self) -> f32 {
        self.accessory()
            .and_then(|a| a.state().zoom)
            .unwrap_or_else(|| self.zoom())
    }

    /// Asks for the camera zoom `zoom`: any ratio in the camera's range, asked at
    /// once when a session is up and remembered for the next either way. Returns
    /// whether it moved; it does not while the source has no zoom.
    pub fn set_zoom(&self, zoom: f32) -> bool {
        if !self.capabilities().zoom {
            return false;
        }
        let (min, max) = self.zoom_range().unwrap_or((1.0, 1.0));
        let zoom = zoom.clamp(min, max);
        if (self.zoom() - zoom).abs() < 0.005 {
            return false;
        }
        self.config.lock().unwrap().options.zoom = Some(zoom);
        if let Some(control) = self.accessory() {
            if let Err(e) = control.set_zoom(zoom) {
                log::warn!("zoom over the accessory link failed: {e}");
            }
        }
        true
    }

    /// [`ZOOM_STEP`] in (`+1`) or out (`-1`) from where the zoom is. Returns
    /// whether it moved (it does not past the ends of the range).
    pub fn step_zoom(&self, steps: i32) -> bool {
        self.set_zoom(self.zoom() * ZOOM_STEP.powi(steps))
    }

    pub fn torch(&self) -> bool {
        self.config.lock().unwrap().options.torch
    }

    /// Torch on/off: live when a session is up, and remembered for the next one.
    pub fn set_torch(&self, on: bool) {
        self.config.lock().unwrap().options.torch = on;
        if let Some(control) = self.accessory() {
            if let Err(e) = control.set_torch(on) {
                log::warn!("torch over the accessory link failed: {e}");
            }
        }
    }

    /// Switches camera: takes effect through a reconnect (when the phone is the
    /// source; otherwise the next time it is).
    pub fn set_facing(&self, facing: Facing) {
        let mut cfg = self.config.lock().unwrap();
        if cfg.options.facing != facing {
            cfg.options.facing = facing;
            let phone = cfg.source == SourceSpec::Usb;
            drop(cfg);
            // The camera facing that way, not one picked by id before.
            self.usb_choice.lock().unwrap().take();
            if phone {
                self.restart();
            }
        }
    }

    /// Ends the current session (if any) and connects again with the current config.
    pub fn restart(&self) {
        self.restart.store(true, Ordering::Relaxed);
    }

    /// The state for a worker that has not connected yet.
    fn new(config: StreamConfig) -> Self {
        Self {
            stop: AtomicBool::new(false),
            restart: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            latest: Mutex::new(None),
            raw: Mutex::new(None),
            rectifier: Rectifier::new(),
            still: AtomicBool::new(false),
            status_changes: AtomicU64::new(0),
            status: Mutex::new(Status::Connecting),
            config: Mutex::new(config),
            usb_cameras: Mutex::new(Vec::new()),
            usb_choice: Mutex::new(None),
            accessory: Mutex::new(None),
            attached: Mutex::new(None),
            attach_only: AtomicBool::new(false),
        }
    }

    fn set_status(&self, status: Status) {
        *self.status.lock().unwrap() = status;
        self.status_changes.fetch_add(1, Ordering::Relaxed);
    }
}

pub struct Worker {
    pub shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    /// Starts streaming in the background. `wake` is called after every frame and
    /// status change so the UI can repaint.
    pub fn start(config: StreamConfig, wake: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Shared::new(config));
        let thread_shared = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("squigl-stream".into())
            .spawn(move || run_loop(&thread_shared, &wake))
            .expect("spawning stream thread");
        Self {
            shared,
            handle: Some(handle),
        }
    }

    /// Asks the worker to stop and waits for it (which stops the phone's camera).
    pub fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_loop(shared: &Arc<Shared>, wake: &dyn Fn()) {
    const MIN_BACKOFF: Duration = Duration::from_secs(1);
    const MAX_BACKOFF: Duration = Duration::from_secs(10);
    const USB_MAX_BACKOFF: Duration = Duration::from_secs(2);

    let mut backoff = MIN_BACKOFF;
    let mut tee: Option<Tee> = None;
    while !shared.stop.load(Ordering::Relaxed) {
        // Taken together, under the config's lock, as `use_source` sets them: a
        // restart asked for with a new source is either still to come (and ends
        // the session about to start) or is this very pass, never both.
        let config = {
            let config = shared.config.lock().unwrap();
            shared.restart.store(false, Ordering::Relaxed);
            config.clone()
        };
        shared.set_status(Status::Connecting);
        wake();

        let outcome = run_session(shared, &config, &mut tee, wake, &mut backoff);
        if shared.stop.load(Ordering::Relaxed) {
            break;
        }
        if shared.restart.load(Ordering::Relaxed) {
            backoff = MIN_BACKOFF;
            continue;
        }
        let (reason, problem) = match outcome {
            Ok(()) => ("stream ended".to_string(), None),
            Err(e) => (format!("{e:#}"), Some(classify(&e))),
        };
        if problem == Some(Problem::StoppedOnPhone) {
            // Their word stands until they give another: a restart ("try now"), or
            // the cable out (and, in time, back in).
            log::info!("{reason}; waiting to be asked again");
            shared.set_status(Status::Waiting {
                reason,
                retry_at: Instant::now(),
                problem,
            });
            wake();
            let real = !shared.attach_only.load(Ordering::Relaxed);
            let mut checked = Instant::now();
            while !shared.stop.load(Ordering::Relaxed) && !shared.restart.load(Ordering::Relaxed) {
                if real && checked.elapsed() > Duration::from_secs(1) {
                    checked = Instant::now();
                    if !usb::accessory_present() {
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            backoff = MIN_BACKOFF;
            continue;
        }
        log::warn!("{reason}; reconnecting in {backoff:?}");
        shared.set_status(Status::Waiting {
            reason,
            retry_at: Instant::now() + backoff,
            problem,
        });
        wake();
        sleep_unless(backoff, || {
            shared.stop.load(Ordering::Relaxed) || shared.restart.load(Ordering::Relaxed)
        });
        // A phone being plugged in should be noticed soon, and looking is cheap.
        let longest = if config.source == SourceSpec::Usb {
            USB_MAX_BACKOFF
        } else {
            MAX_BACKOFF
        };
        backoff = (backoff * 2).min(longest);
    }
    shared.set_status(Status::Stopped);
    wake();
}

fn run_session(
    shared: &Arc<Shared>,
    config: &StreamConfig,
    tee: &mut Option<Tee>,
    wake: &dyn Fn(),
    backoff: &mut Duration,
) -> Result<()> {
    // The session's own stop flag: raised by the outer stop or by a restart request,
    // both of which end `run()` at the next packet.
    let session_stop = AtomicBool::new(false);
    let session_stop = &session_stop;
    let frames_before = shared.frames();
    shared.still.store(
        matches!(config.source, SourceSpec::Image(_)),
        Ordering::Relaxed,
    );
    let result = match &config.source {
        SourceSpec::Replay(path) => {
            let mut replay = Replay::open(path, config.options.decoder)?.looping(true);
            let size = (replay.meta.width, replay.meta.height);
            log::info!("replaying {} ({}x{})", path.display(), size.0, size.1);
            run_local(shared, config, size, session_stop, tee, wake, |sink| {
                replay.run(sink, session_stop)
            })
        }
        SourceSpec::Image(path) => {
            let frame = load_image(path)?;
            let size = (frame.width as u32, frame.height as u32);
            log::info!("showing {} ({}x{})", path.display(), size.0, size.1);
            run_local(shared, config, size, session_stop, tee, wake, |sink| {
                sink.frame(&frame)?;
                // One frame is the whole source: hold it until told otherwise.
                while !shared.stop.load(Ordering::Relaxed)
                    && !shared.restart.load(Ordering::Relaxed)
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Ok(())
            })
        }
        SourceSpec::TestPattern => {
            let mut pattern = TestPattern::new(640, 480);
            let (w, h) = pattern.size();
            run_local(
                shared,
                config,
                (w as u32, h as u32),
                session_stop,
                tee,
                wake,
                |sink| pattern.run(sink, session_stop),
            )
        }
        SourceSpec::Usb => run_accessory(shared, config, session_stop, tee, wake),
    };
    // Only a session that delivered frames resets the backoff; one that fails right
    // after the handshake must keep backing off.
    if shared.frames() > frames_before {
        *backoff = Duration::from_secs(1);
    }
    result
}

/// A session with a source that needs no phone: open the tee at its `size`, report
/// it as streaming, and hand `run` the worker's frame delivery.
fn run_local(
    shared: &Shared,
    config: &StreamConfig,
    (w, h): (u32, u32),
    session_stop: &AtomicBool,
    tee: &mut Option<Tee>,
    wake: &dyn Fn(),
    run: impl FnOnce(&mut dyn FrameSink) -> squigl_core::Result<()>,
) -> Result<()> {
    if let Some(path) = &config.tee_device {
        open_tee(tee, path, w, h)?;
    }
    shared.set_status(Status::Streaming {
        width: w,
        height: h,
    });
    let mut sink = |frame: &YuvFrame| deliver(shared, tee, session_stop, wake, frame);
    run(&mut sink).with_context(|| config.source.describe())
}

/// The size to ask a camera of the phone on USB for, per the configured
/// resolution and what the decoder takes.
fn usb_size(camera: &wire::Camera, resolution: Resolution, decoder: Backend) -> Result<(u32, u32)> {
    let wanted = match resolution {
        Resolution::Fixed(w, h) => wire::SizeWanted::Exactly(w, h),
        Resolution::Max => wire::SizeWanted::Largest,
        Resolution::PhoneDefault => wire::SizeWanted::Usual,
    };
    camera
        .size(wanted, |w, h| decoder.fits(w, h))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "camera {} offers no size the {} decoder can handle",
                camera.id,
                decoder.name()
            )
        })
}

/// A session with the phone on USB: put it into accessory mode (or take the link
/// [`Shared::attach`] handed over), hear what cameras its app has, start one and
/// stream.
fn run_accessory(
    shared: &Shared,
    config: &StreamConfig,
    session_stop: &AtomicBool,
    tee: &mut Option<Tee>,
    wake: &dyn Fn(),
) -> Result<()> {
    let ended = || shared.stop.load(Ordering::Relaxed) || shared.restart.load(Ordering::Relaxed);
    // Until frames flow, nothing else would pass a stop or a restart on.
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if ended() {
                    session_stop.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let result = accessory_session(shared, config, session_stop, tee, wake);
        done.store(true, Ordering::Relaxed);
        shared.accessory.lock().unwrap().take();
        result
    })
}

fn accessory_session(
    shared: &Shared,
    config: &StreamConfig,
    session_stop: &AtomicBool,
    tee: &mut Option<Tee>,
    wake: &dyn Fn(),
) -> Result<()> {
    let decoder = config.options.decoder;
    let session = if shared.attach_only.load(Ordering::Relaxed) {
        let link = loop {
            if let Some(link) = shared.attached.lock().unwrap().take() {
                break link;
            }
            if session_stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        AccessorySession::open(link.0, link.1, decoder, session_stop)
    } else {
        AccessorySession::connect_usb(decoder, session_stop)
    };
    let Some(mut session) = session.context("connecting to the phone over USB")? else {
        return Ok(());
    };
    *shared.usb_cameras.lock().unwrap() = session.hello().cameras.clone();
    let camera = shared
        .usb_camera()
        .ok_or_else(|| anyhow::anyhow!("the phone's app lists no camera"))?;
    let (width, height) = usb_size(&camera, config.resolution, decoder)?;
    let start = wire::Start {
        camera: camera.id.clone(),
        width,
        height,
        fps: config.options.max_fps.unwrap_or(30),
        bitrate: config.options.bitrate_bps.unwrap_or(8_000_000),
    };
    let Some(meta) = session
        .start(&start, session_stop)
        .context("starting the phone's camera")?
    else {
        return Ok(());
    };
    let (w, h) = (meta.width, meta.height);
    log::info!("streaming {w}x{h} from camera {} over USB", camera.id);
    // The camera starts at 1x with the torch off: bring it to where it was left
    // (as it stands now, not when this session was set off).
    let control = session.control();
    let (zoom, torch) = {
        let cfg = shared.config.lock().unwrap();
        (cfg.options.zoom, cfg.options.torch)
    };
    if let (Some(zoom), Some(_)) = (zoom, camera.zoom) {
        control.set_zoom(zoom).context("setting the zoom")?;
    }
    if torch && camera.torch {
        control.set_torch(true).context("turning the torch on")?;
    }
    *shared.accessory.lock().unwrap() = Some(control);

    if let Some(path) = &config.tee_device {
        open_tee(tee, path, w, h)?;
    }
    shared.set_status(Status::Streaming {
        width: w,
        height: h,
    });
    wake();
    let mut sink = |frame: &YuvFrame| deliver(shared, tee, session_stop, wake, frame);
    session.run(&mut sink, session_stop).context("streaming")?;
    // Ended by a stop or a restart, the link still good. The USB one is found
    // again; an attached one has to be kept for the next session.
    if shared.attach_only.load(Ordering::Relaxed) {
        shared.accessory.lock().unwrap().take();
        let link = session.into_link();
        shared.attached.lock().unwrap().get_or_insert(link);
    }
    Ok(())
}

/// A still image as a frame: turned upright by its EXIF orientation (a phone photo
/// is stored sideways), and trimmed to even dimensions for 4:2:0 chroma.
fn load_image(path: &Path) -> Result<YuvFrame> {
    use image::ImageDecoder;
    let open = || -> image::ImageResult<image::DynamicImage> {
        let mut decoder = image::ImageReader::open(path)?
            .with_guessed_format()?
            .into_decoder()?;
        let orientation = decoder.orientation()?;
        let mut img = image::DynamicImage::from_decoder(decoder)?;
        img.apply_orientation(orientation);
        Ok(img)
    };
    let img = open()
        .with_context(|| format!("opening {}", path.display()))?
        .to_rgba8();
    let (w, h) = (img.width() & !1, img.height() & !1);
    anyhow::ensure!(w > 0 && h > 0, "{} is too small to show", path.display());
    let img = if (w, h) == img.dimensions() {
        img
    } else {
        image::imageops::crop_imm(&img, 0, 0, w, h).to_image()
    };
    Ok(rgba_to_i420(img.as_raw(), w as usize, h as usize))
}

/// Publishes a decoded frame to the window (and the tee), and turns a stop or
/// restart request into `session_stop`, which ends the source's `run` at its next
/// packet.
fn deliver(
    shared: &Shared,
    tee: &mut Option<Tee>,
    session_stop: &AtomicBool,
    wake: &dyn Fn(),
    frame: &YuvFrame,
) -> squigl_core::Result<()> {
    // A copy per frame (12 MB at 4K, well under a millisecond) keeps the decoder
    // free to overwrite its buffers while the UI reads this one.
    {
        let mut raw = shared.raw.lock().unwrap();
        let frame = raw.insert(Arc::new(frame.clone()));
        shared.publish(frame);
    }
    if let Some(sink) = tee.as_mut() {
        sink.frame(frame)?;
    }
    if shared.stop.load(Ordering::Relaxed) || shared.restart.load(Ordering::Relaxed) {
        session_stop.store(true, Ordering::Relaxed);
    }
    wake();
    Ok(())
}

/// The optional V4L2 copy of the stream ([`StreamConfig::tee_device`]).
#[cfg(target_os = "linux")]
type Tee = squigl_v4l2::V4l2Sink;

/// Keeps `tee` open at `w`x`h`, reopening it if the stream changed size.
#[cfg(target_os = "linux")]
fn open_tee(tee: &mut Option<Tee>, path: &Path, w: u32, h: u32) -> Result<()> {
    if tee.as_ref().is_some_and(|s| s.size() != (w, h)) {
        *tee = None;
    }
    if tee.is_none() {
        *tee = Some(Tee::open(path, w, h).context("opening V4L2 device")?);
    }
    Ok(())
}

/// V4L2 is Linux-only, so elsewhere there is never a tee to write to.
#[cfg(not(target_os = "linux"))]
enum Tee {}

#[cfg(not(target_os = "linux"))]
impl FrameSink for Tee {
    fn frame(&mut self, _: &YuvFrame) -> squigl_core::Result<()> {
        match *self {}
    }
}

#[cfg(not(target_os = "linux"))]
fn open_tee(_: &mut Option<Tee>, _: &Path, _: u32, _: u32) -> Result<()> {
    anyhow::bail!("writing to a V4L2 device is only possible on Linux")
}

fn sleep_unless(total: Duration, done: impl Fn() -> bool) {
    let deadline = Instant::now() + total;
    while !done() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A worker given a recording streams it with no phone: the status reports its
    /// size and frames keep arriving past the end, since it loops.
    #[test]
    fn a_worker_plays_a_recording_in_a_loop() {
        use openh264::encoder::Encoder;
        use openh264::formats::YUVBuffer;
        use squigl_core::packet::{CodecMeta, FramePacket};

        let (w, h) = (64, 48);
        let path = std::env::temp_dir().join(format!("squigl-replay-{}.sqrec", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let mut rec = squigl_core::Recorder::new(
            file,
            CodecMeta {
                width: w as u32,
                height: h as u32,
            },
        )
        .unwrap();
        let mut encoder = Encoder::new().unwrap();
        for i in 0..3u64 {
            let yuv = YUVBuffer::from_vec(vec![128; w * h * 3 / 2], w, h);
            rec.packet(&FramePacket {
                is_config: false,
                is_key_frame: i == 0,
                pts_us: i * 1_000,
                data: encoder.encode(&yuv).unwrap().to_vec(),
            })
            .unwrap();
        }
        rec.finish().unwrap();

        let mut worker = Worker::start(
            StreamConfig {
                options: PhoneOptions::default(),
                resolution: Resolution::PhoneDefault,
                tee_device: None,
                source: SourceSpec::Replay(path.clone()),
            },
            || {},
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        while worker.shared.frames() < 10 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let status = worker.shared.status();
        worker.stop();
        std::fs::remove_file(&path).unwrap();
        assert!(worker.shared.frames() >= 10, "{status:?}");
        assert!(
            matches!(
                status,
                Status::Streaming {
                    width: 64,
                    height: 48
                }
            ),
            "{status:?}"
        );
        assert_eq!(worker.shared.latest().unwrap().width, w);
    }

    /// Starts a worker on `source` with no phone settings to speak of.
    fn worker(source: SourceSpec) -> Worker {
        Worker::start(
            StreamConfig {
                source,
                options: PhoneOptions::default(),
                resolution: Resolution::PhoneDefault,
                tee_device: None,
            },
            || {},
        )
    }

    /// Waits up to 10 s for `done`.
    fn wait_for(done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn errors_are_classified_by_what_a_person_can_do() {
        use anyhow::Context;
        use squigl_core::Error as E;
        let wrapped = |e: E| {
            Err::<(), _>(e)
                .context("connecting to phone camera")
                .unwrap_err()
        };
        // The phone on USB.
        assert_eq!(classify(&wrapped(E::NoUsbPhone)), Problem::UsbNoPhone);
        assert_eq!(
            classify(&wrapped(E::UsbSwitchRefused("04e8:6860 Galaxy".into()))),
            Problem::UsbSwitch
        );
        assert_eq!(
            classify(&wrapped(E::UsbAccess("permission denied".into()))),
            Problem::UsbAccess
        );
        assert_eq!(
            classify(&wrapped(E::AccessoryTimeout(Duration::from_secs(30)))),
            Problem::AppSilent
        );
        assert_eq!(classify(&wrapped(E::AppNotAnswering)), Problem::AppSilent);
        let refused = |code: &str| {
            wrapped(E::PhoneRefused {
                code: code.into(),
                message: "in words".into(),
            })
        };
        assert_eq!(classify(&refused("stopped")), Problem::StoppedOnPhone);
        assert_eq!(classify(&refused("camera-in-use")), Problem::CameraInUse);
        assert_eq!(classify(&refused("permission")), Problem::CameraDenied);
        assert_eq!(classify(&refused("encoder")), Problem::Other);
        let missing = std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
        assert_eq!(
            classify(&anyhow::Error::from(missing).context("opening scan.png")),
            Problem::FileMissing
        );
        assert_eq!(classify(&anyhow::anyhow!("something odd")), Problem::Other);
    }

    #[test]
    fn a_source_has_no_camera_controls_until_a_phone_lists_them() {
        for other in [
            SourceSpec::Replay("a.sqrec".into()),
            SourceSpec::Image("a.png".into()),
            SourceSpec::TestPattern,
            SourceSpec::Usb,
        ] {
            assert_eq!(
                other.capabilities(),
                Capabilities {
                    zoom: false,
                    torch: false,
                    facing: false
                }
            );
        }
        assert_eq!(
            SourceSpec::Image("/scans/p1.png".into()).describe(),
            "p1.png"
        );
        assert_eq!(
            SourceSpec::for_file("desk.SQREC".into()),
            SourceSpec::Replay("desk.SQREC".into())
        );
        assert_eq!(
            SourceSpec::for_file("scan.jpg".into()),
            SourceSpec::Image("scan.jpg".into())
        );
    }

    /// An image is shown upright and trimmed to even dimensions, and switching from
    /// it to another source happens straight away (no phone camera to release).
    #[test]
    fn a_worker_shows_an_image_then_switches_source() {
        let path = std::env::temp_dir().join(format!("squigl-image-{}.png", std::process::id()));
        // 5x3, odd both ways: white, with a red top-left pixel.
        let mut img = image::RgbaImage::from_pixel(5, 3, image::Rgba([255, 255, 255, 255]));
        img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        img.save(&path).unwrap();

        let mut worker = worker(SourceSpec::Image(path.clone()));
        wait_for(|| worker.shared.frames() > 0);
        let frame = worker.shared.latest().expect("the image as a frame");
        assert_eq!((frame.width, frame.height), (4, 2));
        // White luma, and the red corner's chroma leans to V.
        assert!(frame.y[3] >= 230, "{:?}", frame.y);
        assert!(frame.v[0] > 150, "{:?}", frame.v);
        assert!(worker.shared.usb_camera().is_none());
        assert!(!worker.shared.capabilities().zoom);
        assert!(!worker.shared.set_zoom(2.0), "an image has no zoom");

        let t = Instant::now();
        worker.shared.use_source(SourceSpec::TestPattern);
        wait_for(|| worker.shared.latest().is_some_and(|f| f.width == 640));
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        assert!(matches!(
            worker.shared.status(),
            Status::Streaming {
                width: 640,
                height: 480
            }
        ));
        worker.stop();
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_missing_image_is_reported_and_retried() {
        let mut worker = worker(SourceSpec::Image("/nonexistent/scan.png".into()));
        wait_for(|| matches!(worker.shared.status(), Status::Waiting { .. }));
        let status = worker.shared.status();
        worker.stop();
        let Status::Waiting {
            reason, problem, ..
        } = status
        else {
            panic!("{status:?}");
        };
        assert!(reason.contains("scan.png"), "{reason}");
        assert_eq!(problem, Some(Problem::FileMissing));
    }

    use squigl_core::accessory::testing::{FakePhone, FakePhoneOptions};

    fn attach(w: &Worker, options: FakePhoneOptions) -> FakePhone {
        let (reader, writer, phone) = FakePhone::start(options);
        w.shared.attach(reader, writer);
        phone
    }

    #[test]
    fn a_phone_on_usb_streams_with_its_cameras_zoom_and_torch() {
        let w = worker(SourceSpec::TestPattern);
        let phone = attach(
            &w,
            FakePhoneOptions {
                // (Not the test pattern's size, which shows until the phone does.)
                sizes: vec![(480, 360), (320, 240)],
                ..Default::default()
            },
        );
        assert_eq!(w.shared.source(), SourceSpec::Usb);
        wait_for(|| matches!(w.shared.status(), Status::Streaming { width: 480, .. }));
        // Nothing configured is 1080p or the nearest below: here, the largest.
        assert!(
            matches!(
                w.shared.status(),
                Status::Streaming {
                    width: 480,
                    height: 360
                }
            ),
            "{:?}",
            w.shared.status()
        );
        wait_for(|| w.shared.latest().is_some_and(|f| f.width == 480));
        assert_eq!(w.shared.latest().unwrap().width, 480);
        assert_eq!(
            w.shared.capabilities(),
            Capabilities {
                zoom: true,
                torch: true,
                facing: false
            }
        );
        assert_eq!(w.shared.zoom_range(), Some((1.0, 8.0)));
        assert_eq!(w.shared.usb_cameras().len(), 1);

        // Any ratio, at once, and the phone says where it is.
        assert!(w.shared.set_zoom(2.5));
        assert!(!w.shared.set_zoom(2.5));
        wait_for(|| phone.camera().0 == 2.5 && w.shared.zoom_applied() == 2.5);
        assert_eq!((phone.camera().0, w.shared.zoom_applied()), (2.5, 2.5));
        assert!(w.shared.set_zoom(100.0));
        assert_eq!(w.shared.zoom(), 8.0);
        w.shared.set_torch(true);
        wait_for(|| phone.camera().1);
        assert!(phone.camera().1 && w.shared.torch());

        // A restart brings the camera back to where it was left.
        w.shared.restart();
        wait_for(|| phone.starts().len() == 2 && phone.camera() == (8.0, true));
        assert_eq!(phone.starts().len(), 2);
        assert_eq!(phone.camera(), (8.0, true));
    }

    #[test]
    fn another_camera_of_the_phone_on_usb_is_a_restart_away() {
        let w = worker(SourceSpec::TestPattern);
        let phone = attach(
            &w,
            FakePhoneOptions {
                sizes: vec![(480, 360)],
                front: true,
                ..Default::default()
            },
        );
        wait_for(|| phone.starts().len() == 1 && w.shared.usb_cameras().len() == 2);
        assert_eq!(w.shared.usb_camera().unwrap().id, "0");
        assert!(w.shared.capabilities().facing, "there is another camera");
        assert!(w.shared.set_zoom(3.0));

        w.shared.use_camera("1");
        wait_for(|| phone.starts().len() == 2);
        assert_eq!(phone.starts()[1].camera, "1");
        assert_eq!(w.shared.usb_camera().unwrap().id, "1");
        // The front camera has neither zoom nor torch, and is asked for neither.
        wait_for(|| matches!(w.shared.status(), Status::Streaming { width: 480, .. }));
        assert_eq!(
            w.shared.capabilities(),
            Capabilities {
                zoom: false,
                torch: false,
                facing: true
            }
        );
        assert_eq!(w.shared.zoom(), 1.0);
        assert_eq!(phone.camera(), (1.0, false));

        // Back again, by which way it faces: at the zoom it was left at.
        w.shared.set_facing(Facing::Front);
        w.shared.set_facing(Facing::Back);
        wait_for(|| phone.starts().len() >= 3 && phone.camera().0 == 3.0);
        assert_eq!(phone.starts().last().unwrap().camera, "0");
        assert_eq!(phone.camera().0, 3.0);
    }

    #[test]
    fn the_configured_size_is_asked_of_the_phone_on_usb() {
        let w = Worker::start(
            StreamConfig {
                source: SourceSpec::TestPattern,
                options: PhoneOptions::default(),
                resolution: Resolution::Fixed(320, 240),
                tee_device: None,
            },
            || {},
        );
        let phone = attach(
            &w,
            FakePhoneOptions {
                sizes: vec![(640, 480), (320, 240)],
                ..Default::default()
            },
        );
        wait_for(|| matches!(w.shared.status(), Status::Streaming { width: 320, .. }));
        assert!(matches!(
            w.shared.status(),
            Status::Streaming {
                width: 320,
                height: 240
            }
        ));
        let start = phone.starts().remove(0);
        assert_eq!(
            (start.camera.as_str(), start.fps, start.bitrate),
            ("0", 30, 8_000_000)
        );
    }

    #[test]
    fn a_stop_on_the_phone_is_not_retried_until_asked() {
        let w = worker(SourceSpec::TestPattern);
        let phone = attach(
            &w,
            FakePhoneOptions {
                refuse: Some("stopped"),
                ..Default::default()
            },
        );
        let stopped = |w: &Worker| {
            matches!(
                w.shared.status(),
                Status::Waiting {
                    problem: Some(Problem::StoppedOnPhone),
                    ..
                }
            )
        };
        wait_for(|| stopped(&w));
        assert!(stopped(&w), "{:?}", w.shared.status());
        let changes = w.shared.status_changes();
        std::thread::sleep(Duration::from_millis(1500));
        assert_eq!(
            w.shared.status_changes(),
            changes,
            "it was left alone, and is now {:?}",
            w.shared.status()
        );
        assert_eq!(phone.starts().len(), 1);
        // Asked again, with a phone that agrees.
        drop(phone);
        let _phone = attach(&w, FakePhoneOptions::default());
        wait_for(|| matches!(w.shared.status(), Status::Streaming { .. }));
        assert!(matches!(w.shared.status(), Status::Streaming { .. }));
    }

    #[test]
    fn a_phone_on_usb_whose_app_says_nothing_is_a_problem_with_a_name() {
        let error = Err::<(), _>(squigl_core::Error::AccessoryTimeout(Duration::from_secs(
            30,
        )))
        .context("connecting to the phone over USB")
        .unwrap_err();
        assert_eq!(classify(&error), Problem::AppSilent);
    }
}
