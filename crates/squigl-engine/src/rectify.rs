//! The rectified view: a page or a screen seen at an angle, squared up.
//!
//! The camera and what it looks at stand still, so the geometry is worked out once
//! and held (this was the lectern project's live view; `docs/rectified-view.md`). While
//! *calibrating*, raw frames go to a [`GeometryEstimator`] (PP-DocLayoutV4's geometry
//! head, from outside this crate) on a thread of its own, one at a time, the newest
//! only; after [`SAMPLES`] estimates over at least [`MIN_TIME`] their median is
//! *locked*, the model rests, and every frame from then on is warped by the one
//! homography before anything else sees it -- so the view, a capture, the blocks and
//! a read all work on the squared-up picture and none of them knows. The gate
//! (PaddleX's) may decide a quarter turn is enough, or that nothing needs doing, or
//! that the model was not sure: then frames pass as they are. Four corners set by
//! hand take the model's place and crop as well.

use crate::geometry::Crop;
use crate::layout::Quad;
use crate::model::ModelPhase;
use anyhow::Result;
use serde::Serialize;
use squigl_core::convert::{decimated_size, i420_to_rgba_decimated, Rotation};
use squigl_core::decode::YuvFrame;
use squigl_rectify::{
    fit_output, plan, rectifying_homography, warp_i420, Calibration, Correction, Gate, Homography,
    I420,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The picture an estimator is given.
pub use image::RgbImage;
pub use squigl_rectify::WarpParams;

/// Estimates a moving picture's geometry is locked after.
pub const SAMPLES: usize = 20;
/// The least time those estimates are spread over.
pub const MIN_TIME: Duration = Duration::from_secs(1);
/// Estimates in a row that may fail before calibration gives up.
const MAX_FAILURES: u32 = 5;
/// The side of the square the model sees: a frame is thinned out towards it first.
const MODEL_SIDE: usize = 800;

/// Something that says how a page or screen lies in a picture. Implementations may
/// block; they are called on the rectifier's own thread.
pub trait GeometryEstimator: Send + Sync {
    /// What to call it in a list of models.
    fn name(&self) -> &str {
        "page geometry"
    }
    /// Where its model is in getting ready; `None` if it has none to prepare.
    fn phase(&self) -> Option<ModelPhase> {
        None
    }
    fn ready(&self) -> bool;
    /// See [`crate::transcribe::Transcriber::prepare`].
    fn prepare(&self) {}
    /// See [`crate::transcribe::Transcriber::cancel_prepare`].
    fn cancel_prepare(&self) {}
    /// The geometry of what `img` shows.
    fn estimate(&self, img: &RgbImage) -> Result<WarpParams>;
}

/// What a locked estimate led to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Applied {
    /// Roll, shear and keystone.
    Full,
    /// A quarter turn (or two) only.
    QuarterTurn,
    /// Nothing: the picture is square enough.
    Nothing,
    /// Nothing: the model was not sure which way up the page is.
    Unsure,
}

/// Where the rectified view is.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RectifyState {
    #[default]
    Off,
    /// This build has no geometry model.
    Unavailable,
    /// The model is not ready: see it in the models slice.
    NeedsModel,
    /// Waiting for a first frame, or estimating.
    Calibrating {
        samples: usize,
        needed: usize,
    },
    Locked {
        applied: Applied,
        /// The estimate held, for the curious.
        roll: f64,
        shear: f64,
        keystone: [f64; 2],
        confidence: f64,
    },
    /// Squared up by the corners set by hand.
    Corners,
    /// The raw picture is shown for its corners to be set.
    Editing,
    Failed {
        error: String,
    },
}

/// The rectified view, for a front end.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct RectifySlice {
    pub enabled: bool,
    /// Whether the gate decides (else every estimate is applied in full).
    pub gate: bool,
    pub state: RectifyState,
    /// The corners set by hand, in the raw picture's view space, clockwise from the
    /// top-left.
    pub corners: Option<Quad>,
    /// While the corners are being set: a guess at them, where something bright and
    /// four-sided stands out of the picture ([`squigl_rectify::find_bright_quad`]).
    /// A place to start the handles from.
    pub suggested: Option<Quad>,
}

/// Four corners in a frame's pixels.
pub type Corners = [(f64, f64); 4];

/// A homography fitted to its output frame.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Transform {
    homography: Homography,
    width: usize,
    height: usize,
}

#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    Calibrating,
    Locked(WarpParams, Applied),
    Failed(String),
}

struct State {
    enabled: bool,
    gate: bool,
    editing: bool,
    /// The raw frame size all of this is about.
    size: Option<(usize, usize)>,
    /// Corners set by hand, in raw frame pixels, clockwise from what is to be the
    /// output's top-left.
    corners: Option<[(f64, f64); 4]>,
    /// A guess at the corners, made as editing began, in raw frame pixels.
    suggestion: Option<[(f64, f64); 4]>,
    /// Bumped whenever calibration starts over: an estimate from before is dropped.
    epoch: u64,
    calibration: Calibration,
    /// When this calibration first offered a frame.
    since: Option<Instant>,
    outcome: Outcome,
    failures: u32,
    /// What frames are warped by now, if anything.
    transform: Option<Transform>,
}

impl State {
    fn restart(&mut self) {
        self.epoch += 1;
        self.calibration.reset();
        self.since = None;
        self.failures = 0;
        self.outcome = Outcome::Calibrating;
        self.resolve();
    }

    /// Works `transform` out again from the corners, or the locked estimate.
    fn resolve(&mut self) {
        self.transform = None;
        let Some((w, h)) = self.size else {
            return;
        };
        if let Some(corners) = self.corners {
            self.transform = corner_transform(corners, w, h);
            return;
        }
        let Outcome::Locked(params, _) = self.outcome else {
            return;
        };
        let (w32, h32) = (w as u32, h as u32);
        let (homography, applied) = if self.gate {
            match plan(w32, h32, &params, &Gate::default()) {
                Correction::Full(m) => (Some(m), Applied::Full),
                Correction::QuarterTurn(m) => (Some(m), Applied::QuarterTurn),
                Correction::None => (None, Applied::Nothing),
                Correction::LowConfidence => (None, Applied::Unsure),
            }
        } else {
            match rectifying_homography(w32, h32, &params) {
                Some(m) => (Some(m), Applied::Full),
                None => (None, Applied::Nothing),
            }
        };
        self.outcome = Outcome::Locked(params, applied);
        let Some(m) = homography else {
            return;
        };
        match fit_output(&m, w32, h32, w.max(h) as u32) {
            Some((fitted, ow, oh)) => {
                self.transform = Some(Transform {
                    homography: fitted,
                    width: even(ow as usize),
                    height: even(oh as usize),
                });
            }
            None => {
                self.outcome =
                    Outcome::Failed("the estimate sends part of the picture to infinity".into());
            }
        }
    }
}

/// An I420 frame's sides are even.
fn even(n: usize) -> usize {
    (n & !1).max(2)
}

/// The transform taking four corners of a `w` x `h` frame to an upright rectangle
/// of their size (the longer of each pair of opposite edges), no larger than the
/// frame's longer side.
fn corner_transform(corners: [(f64, f64); 4], w: usize, h: usize) -> Option<Transform> {
    let len = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    let ow = len(corners[0], corners[1]).max(len(corners[3], corners[2]));
    let oh = len(corners[0], corners[3]).max(len(corners[1], corners[2]));
    if ow < 8.0 || oh < 8.0 {
        return None;
    }
    let scale = (w.max(h) as f64 / ow.max(oh)).min(1.0);
    let (ow, oh) = (
        even((ow * scale).round() as usize),
        even((oh * scale).round() as usize),
    );
    let (fw, fh) = (ow as f64, oh as f64);
    let homography =
        Homography::from_points(corners, [(0.0, 0.0), (fw, 0.0), (fw, fh), (0.0, fh)])?;
    Some(Transform {
        homography,
        width: ow,
        height: oh,
    })
}

#[derive(Default)]
struct Mail {
    /// The newest frame to estimate, the epoch it was offered in, and whether it is
    /// all its source will ever send.
    frame: Option<(u64, Arc<YuvFrame>, bool)>,
    closed: bool,
}

type Waker = Arc<dyn Fn() + Send + Sync>;

struct Inner {
    state: Mutex<State>,
    mail: Mutex<Mail>,
    arrived: Condvar,
    /// Bumped whenever what [`Rectifier::apply`] does to a frame changes.
    generation: AtomicU64,
    estimator: Mutex<Option<Arc<dyn GeometryEstimator>>>,
    wake: Mutex<Option<Waker>>,
}

impl Inner {
    fn changed(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.wake();
    }

    fn wake(&self) {
        let wake = self.wake.lock().unwrap().clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    fn estimator(&self) -> Option<Arc<dyn GeometryEstimator>> {
        self.estimator.lock().unwrap().clone()
    }
}

/// The rectified view's state and its estimating thread. One per stream worker.
pub struct Rectifier {
    inner: Arc<Inner>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Default for Rectifier {
    fn default() -> Self {
        Self::new()
    }
}

impl Rectifier {
    /// Off, with no estimator.
    pub fn new() -> Self {
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                enabled: false,
                gate: true,
                editing: false,
                size: None,
                corners: None,
                suggestion: None,
                epoch: 0,
                calibration: Calibration::new(1),
                since: None,
                outcome: Outcome::Calibrating,
                failures: 0,
                transform: None,
            }),
            mail: Mutex::new(Mail::default()),
            arrived: Condvar::new(),
            generation: AtomicU64::new(0),
            estimator: Mutex::new(None),
            wake: Mutex::new(None),
        });
        let thread_inner = Arc::clone(&inner);
        let thread = std::thread::Builder::new()
            .name("squigl-rectify".into())
            .spawn(move || estimate_loop(&thread_inner))
            .expect("spawning the rectifier's thread");
        Self {
            inner,
            thread: Mutex::new(Some(thread)),
        }
    }

    /// The model to estimate with (`None`: corners by hand only).
    pub fn set_estimator(&self, estimator: Option<Arc<dyn GeometryEstimator>>) {
        *self.inner.estimator.lock().unwrap() = estimator;
        self.inner.changed();
    }

    pub fn estimator(&self) -> Option<Arc<dyn GeometryEstimator>> {
        self.inner.estimator()
    }

    /// Called, from any thread, when the state moved.
    pub fn set_waker(&self, wake: Waker) {
        *self.inner.wake.lock().unwrap() = Some(wake);
    }

    /// Turns the rectified view on or off, and says whether the gate decides.
    /// Turning it on calibrates afresh.
    pub fn configure(&self, enabled: bool, gate: bool) {
        let mut state = self.inner.state.lock().unwrap();
        if state.enabled == enabled && state.gate == gate {
            return;
        }
        let turned_on = enabled && !state.enabled;
        state.enabled = enabled;
        state.gate = gate;
        if turned_on {
            state.restart();
        } else {
            state.resolve();
        }
        if !enabled {
            state.editing = false;
            state.suggestion = None;
        }
        drop(state);
        self.inner.changed();
    }

    /// Starts calibrating again: the camera or the page was moved. Corners set by
    /// hand are for the old arrangement and go too.
    pub fn recalibrate(&self) {
        let mut state = self.inner.state.lock().unwrap();
        state.corners = None;
        state.restart();
        drop(state);
        self.inner.changed();
    }

    /// Shows the raw picture (for corners to be set on it), or stops doing so.
    /// `raw` is the picture as it is now, to guess the corners in.
    pub fn set_editing(&self, on: bool, raw: Option<&YuvFrame>) {
        let mut state = self.inner.state.lock().unwrap();
        if state.editing == on {
            return;
        }
        state.editing = on;
        state.suggestion = raw
            .filter(|f| on && state.size == Some((f.width, f.height)))
            .and_then(suggest_corners);
        drop(state);
        self.inner.changed();
    }

    /// Sets the corners by hand, in raw frame pixels, clockwise from the one to
    /// become the top-left (`None`: back to the model's estimate). Ends editing.
    pub fn set_corners(&self, corners: Option<[(f64, f64); 4]>) {
        let mut state = self.inner.state.lock().unwrap();
        state.editing = false;
        state.suggestion = None;
        state.corners = corners;
        state.resolve();
        drop(state);
        self.inner.changed();
    }

    /// The corners set by hand, in raw frame pixels, and that frame's size.
    pub fn corners(&self) -> Option<(Corners, (usize, usize))> {
        let state = self.inner.state.lock().unwrap();
        Some((state.corners?, state.size?))
    }

    /// The raw frame's size, once one was seen.
    pub fn raw_size(&self) -> Option<(usize, usize)> {
        self.inner.state.lock().unwrap().size
    }

    /// A number that changes whenever [`apply`](Self::apply) would treat the same
    /// frame differently: a frame shown before then is out of date.
    pub fn generation(&self) -> u64 {
        self.inner.generation.load(Ordering::SeqCst)
    }

    /// What to show for a raw frame: the frame squared up, or `None` for the frame
    /// as it is (off, calibrating, nothing to correct). A frame that arrives while
    /// calibrating is offered to the estimator; `still` says it is all its source
    /// will send, so one estimate must do.
    pub fn apply(&self, raw: &Arc<YuvFrame>, still: bool) -> Option<YuvFrame> {
        let mut state = self.inner.state.lock().unwrap();
        if !state.enabled {
            return None;
        }
        let size = (raw.width, raw.height);
        if state.size != Some(size) {
            // Another camera, another size: nothing known holds.
            state.size = Some(size);
            state.corners = None;
            state.restart();
        }
        if state.editing {
            return None;
        }
        if state.corners.is_none() && state.outcome == Outcome::Calibrating {
            state.since.get_or_insert_with(Instant::now);
            let epoch = state.epoch;
            let mut mail = self.inner.mail.lock().unwrap();
            mail.frame = Some((epoch, Arc::clone(raw), still));
            self.inner.arrived.notify_one();
        }
        let transform = state.transform?;
        drop(state);
        let (y, u, v) = warp_i420(
            I420 {
                width: raw.width,
                height: raw.height,
                y: &raw.y,
                u: &raw.u,
                v: &raw.v,
            },
            &transform.homography,
            transform.width,
            transform.height,
        );
        Some(YuvFrame {
            width: transform.width,
            height: transform.height,
            y,
            u,
            v,
        })
    }

    /// The state for a front end; `rotation` turns the corners into view space.
    pub fn slice(&self, rotation: Rotation) -> RectifySlice {
        let estimator = self.inner.estimator();
        let state = self.inner.state.lock().unwrap();
        let corners = match (state.corners, state.size) {
            (Some(c), Some(size)) => Some(corners_to_view(c, rotation, size)),
            _ => None,
        };
        let suggested = match (state.suggestion, state.size) {
            (Some(c), Some(size)) => Some(upright(c.map(|p| point_to_view(p, rotation, size)))),
            _ => None,
        };
        let model_ready = estimator.as_ref().map(|e| e.ready());
        let rectify_state = if !state.enabled {
            RectifyState::Off
        } else if state.editing {
            RectifyState::Editing
        } else if state.corners.is_some() {
            RectifyState::Corners
        } else {
            match (&state.outcome, model_ready) {
                (Outcome::Locked(p, applied), _) => RectifyState::Locked {
                    applied: *applied,
                    roll: p.roll,
                    shear: p.shear,
                    keystone: [p.kx, p.ky],
                    confidence: p.confidence,
                },
                (Outcome::Failed(error), _) => RectifyState::Failed {
                    error: error.clone(),
                },
                (Outcome::Calibrating, None) => RectifyState::Unavailable,
                (Outcome::Calibrating, Some(false)) => RectifyState::NeedsModel,
                (Outcome::Calibrating, Some(true)) => RectifyState::Calibrating {
                    samples: state.calibration.len(),
                    needed: SAMPLES,
                },
            }
        };
        RectifySlice {
            enabled: state.enabled,
            gate: state.gate,
            state: rectify_state,
            corners,
            suggested,
        }
    }
}

impl Drop for Rectifier {
    fn drop(&mut self) {
        self.inner.mail.lock().unwrap().closed = true;
        self.inner.arrived.notify_all();
        if let Some(thread) = self.thread.lock().unwrap().take() {
            let _ = thread.join();
        }
    }
}

/// The estimating thread: takes the newest offered frame, asks the model, and locks
/// once there are enough answers.
fn estimate_loop(inner: &Inner) {
    loop {
        let (epoch, frame, still) = {
            let mut mail = inner.mail.lock().unwrap();
            loop {
                if mail.closed {
                    return;
                }
                if let Some(m) = mail.frame.take() {
                    break m;
                }
                mail = inner.arrived.wait(mail).unwrap();
            }
        };
        let Some(estimator) = inner.estimator().filter(|e| e.ready()) else {
            // A moving picture offers another frame; a still one must wait here for
            // the model.
            let mut mail = inner.mail.lock().unwrap();
            if still && mail.frame.is_none() && !mail.closed {
                mail.frame = Some((epoch, frame, still));
                let _ = inner
                    .arrived
                    .wait_timeout(mail, Duration::from_millis(200))
                    .unwrap();
            }
            continue;
        };
        if inner.state.lock().unwrap().epoch != epoch {
            continue;
        }
        let result = estimator.estimate(&model_input(&frame));
        let mut state = inner.state.lock().unwrap();
        if state.epoch != epoch
            || state.outcome != Outcome::Calibrating
            || state.size != Some((frame.width, frame.height))
        {
            continue;
        }
        let mut changed = false;
        match result {
            Ok(params) => {
                state.failures = 0;
                state.calibration.push(params);
                let long_enough = state.since.is_some_and(|t| t.elapsed() >= MIN_TIME);
                if still || (state.calibration.len() >= SAMPLES && long_enough) {
                    let locked = state.calibration.locked().expect("at least one estimate");
                    log::info!(
                        "page geometry locked over {} frames: roll {:.2}, shear {:.2}, keystone ({:.3}, {:.3}), confidence {:.2}",
                        state.calibration.len(),
                        locked.roll,
                        locked.shear,
                        locked.kx,
                        locked.ky,
                        locked.confidence
                    );
                    state.outcome = Outcome::Locked(locked, Applied::Nothing);
                    state.resolve();
                    changed = true;
                }
            }
            Err(e) => {
                state.failures += 1;
                log::warn!("estimating the page's geometry: {e:#}");
                if still || state.failures >= MAX_FAILURES {
                    state.outcome = Outcome::Failed(format!("{e:#}"));
                    changed = true;
                }
            }
        }
        drop(state);
        if changed {
            inner.changed();
        } else {
            inner.wake();
        }
    }
}

/// A guess at the page's corners in a raw frame: the bright four-sided thing in it,
/// when one stands out, fits its outline well and is neither a speck nor the whole
/// picture.
fn suggest_corners(frame: &YuvFrame) -> Option<[(f64, f64); 4]> {
    let found = squigl_rectify::find_bright_quad(&frame.y, frame.width, frame.height)?;
    (found.fit >= 0.9 && found.coverage <= 0.95).then_some(found.corners)
}

/// Four corners of a view in the order a front end has them: clockwise from the
/// one nearest the top-left.
fn upright(mut q: Quad) -> Quad {
    let first = (0..4)
        .min_by(|&a, &b| (q[a][0] + q[a][1]).total_cmp(&(q[b][0] + q[b][1])))
        .unwrap_or(0);
    q.rotate_left(first);
    let turn =
        (q[1][0] - q[0][0]) * (q[2][1] - q[1][1]) - (q[1][1] - q[0][1]) * (q[2][0] - q[1][0]);
    if turn < 0.0 {
        q.swap(1, 3);
    }
    q
}

/// A frame as the model takes it: RGB, thinned out by whole steps while both sides
/// stay at least the model's (it stretches the rest of the way itself).
fn model_input(frame: &YuvFrame) -> RgbImage {
    let step = (frame.width.min(frame.height) / MODEL_SIDE).max(1);
    let (w, h) = decimated_size(frame, step);
    let mut rgba = vec![0u8; w * h * 4];
    i420_to_rgba_decimated(frame, step, &mut rgba);
    let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect();
    RgbImage::from_raw(w as u32, h as u32, rgb).expect("w x h RGB")
}

/// A point of the view (the `w` x `h` frame turned by `rotation`) in the frame.
fn point_to_source(p: [f32; 2], rotation: Rotation, (w, h): (usize, usize)) -> (f64, f64) {
    let (x, y) = (p[0] as f64, p[1] as f64);
    let (w, h) = (w as f64, h as f64);
    match rotation {
        Rotation::None => (x, y),
        // The view is h x w.
        Rotation::Cw90 => (y, h - x),
        Rotation::Cw180 => (w - x, h - y),
        Rotation::Cw270 => (w - y, x),
    }
}

/// A point of the `w` x `h` frame in its view.
fn point_to_view((x, y): (f64, f64), rotation: Rotation, (w, h): (usize, usize)) -> [f32; 2] {
    let (w, h) = (w as f64, h as f64);
    let (vx, vy) = match rotation {
        Rotation::None => (x, y),
        Rotation::Cw90 => (h - y, x),
        Rotation::Cw180 => (w - x, h - y),
        Rotation::Cw270 => (y, w - x),
    };
    [vx as f32, vy as f32]
}

/// How many places the corner list shifts between view order and frame order.
fn quarter_turns(rotation: Rotation) -> usize {
    match rotation {
        Rotation::None => 0,
        Rotation::Cw90 => 1,
        Rotation::Cw180 => 2,
        Rotation::Cw270 => 3,
    }
}

/// Corners drawn on the view (clockwise from its top-left) as corners of the raw
/// `size` frame, clockwise from the one that must become the *frame's* top-left for
/// the turned view to come out upright. `None` when they lie outside the view or
/// enclose next to nothing.
pub fn corners_to_source(
    corners: &Quad,
    rotation: Rotation,
    size: (usize, usize),
) -> Option<[(f64, f64); 4]> {
    let (vw, vh) = rotation.rotated_size(size.0, size.1);
    if corners
        .iter()
        .any(|p| p[0] < 0.0 || p[1] < 0.0 || p[0] > vw as f32 || p[1] > vh as f32)
    {
        return None;
    }
    let mut source = corners.map(|p| point_to_source(p, rotation, size));
    source.rotate_left(quarter_turns(rotation));
    corner_transform(source, size.0, size.1).map(|_| source)
}

/// The inverse of [`corners_to_source`].
fn corners_to_view(corners: [(f64, f64); 4], rotation: Rotation, size: (usize, usize)) -> Quad {
    let mut view = corners.map(|p| point_to_view(p, rotation, size));
    view.rotate_right(quarter_turns(rotation));
    view
}

/// The whole view as corners: where a front end's handles start.
pub fn whole_view(rotation: Rotation, size: (usize, usize)) -> Quad {
    let (vw, vh) = rotation.rotated_size(size.0, size.1);
    crate::layout::rect_quad(Crop::whole(vw, vh))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Always the same answer, counting how often it was asked.
    struct Fixed {
        params: WarpParams,
        asked: AtomicUsize,
        ready: bool,
    }

    impl Fixed {
        fn new(params: WarpParams) -> Arc<Self> {
            Arc::new(Self {
                params,
                asked: AtomicUsize::new(0),
                ready: true,
            })
        }
    }

    impl GeometryEstimator for Fixed {
        fn ready(&self) -> bool {
            self.ready
        }
        fn estimate(&self, _: &RgbImage) -> Result<WarpParams> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Ok(self.params)
        }
    }

    const TILTED: WarpParams = WarpParams {
        roll: 10.0,
        confidence: 0.97,
        shear: 4.0,
        kx: 0.2,
        ky: 0.05,
    };

    fn frame(w: usize, h: usize) -> Arc<YuvFrame> {
        Arc::new(YuvFrame {
            width: w,
            height: h,
            y: (0..w * h).map(|i| (i % 200) as u8 + 16).collect(),
            u: vec![128; w * h / 4],
            v: vec![128; w * h / 4],
        })
    }

    fn wait_for(what: impl Fn() -> bool) {
        let start = Instant::now();
        while !what() {
            assert!(start.elapsed() < Duration::from_secs(10), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn locked(r: &Rectifier) -> bool {
        matches!(r.slice(Rotation::None).state, RectifyState::Locked { .. })
    }

    #[test]
    fn off_it_touches_nothing_and_asks_nothing() {
        let model = Fixed::new(TILTED);
        let r = Rectifier::new();
        r.set_estimator(Some(model.clone()));
        assert!(r.apply(&frame(64, 48), true).is_none());
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(model.asked.load(Ordering::SeqCst), 0);
        assert_eq!(r.slice(Rotation::None).state, RectifyState::Off);
    }

    #[test]
    fn a_still_picture_locks_on_one_estimate_and_is_warped_from_then_on() {
        let model = Fixed::new(TILTED);
        let r = Rectifier::new();
        r.set_estimator(Some(model.clone()));
        r.configure(true, true);
        let raw = frame(640, 480);
        // Calibrating: the frame passes as it is.
        assert!(r.apply(&raw, true).is_none());
        let generation = r.generation();
        wait_for(|| locked(&r));
        assert!(r.generation() > generation);
        let shown = r.apply(&raw, true).expect("a warped frame");
        assert!(shown.width.is_multiple_of(2) && shown.height.is_multiple_of(2));
        assert!(shown.width.max(shown.height) <= 640);
        assert_eq!(shown.y.len(), shown.width * shown.height);
        assert_eq!(shown.u.len(), shown.width * shown.height / 4);
        // The model rests once locked.
        let asked = model.asked.load(Ordering::SeqCst);
        r.apply(&raw, true);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(model.asked.load(Ordering::SeqCst), asked);
        assert!(matches!(
            r.slice(Rotation::None).state,
            RectifyState::Locked {
                applied: Applied::Full,
                ..
            }
        ));
    }

    #[test]
    fn a_moving_picture_needs_its_samples_and_its_second() {
        let model = Fixed::new(TILTED);
        let r = Rectifier::new();
        r.set_estimator(Some(model.clone()));
        r.configure(true, true);
        let raw = frame(320, 240);
        let start = Instant::now();
        while !locked(&r) {
            assert!(r.apply(&raw, false).is_none() || locked(&r));
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(start.elapsed() >= MIN_TIME);
        assert!(model.asked.load(Ordering::SeqCst) >= SAMPLES);
        assert!(r.apply(&raw, false).is_some());
    }

    #[test]
    fn the_gate_leaves_a_square_or_doubtful_picture_alone() {
        for (params, applied) in [
            (
                WarpParams {
                    roll: 0.5,
                    confidence: 0.99,
                    shear: 0.2,
                    kx: 0.0,
                    ky: 0.0,
                },
                Applied::Nothing,
            ),
            (
                WarpParams {
                    confidence: 0.4,
                    ..TILTED
                },
                Applied::Unsure,
            ),
        ] {
            let r = Rectifier::new();
            r.set_estimator(Some(Fixed::new(params)));
            r.configure(true, true);
            let raw = frame(320, 240);
            r.apply(&raw, true);
            wait_for(|| locked(&r));
            assert!(r.apply(&raw, true).is_none());
            assert!(
                matches!(r.slice(Rotation::None).state, RectifyState::Locked { applied: a, .. } if a == applied)
            );
        }
        // Without the gate the doubtful estimate is applied all the same.
        let r = Rectifier::new();
        r.set_estimator(Some(Fixed::new(WarpParams {
            confidence: 0.4,
            ..TILTED
        })));
        r.configure(true, false);
        let raw = frame(320, 240);
        r.apply(&raw, true);
        wait_for(|| locked(&r));
        assert!(r.apply(&raw, true).is_some());
    }

    #[test]
    fn another_size_or_a_recalibration_starts_over() {
        let model = Fixed::new(TILTED);
        let r = Rectifier::new();
        r.set_estimator(Some(model.clone()));
        r.configure(true, true);
        let raw = frame(320, 240);
        r.apply(&raw, true);
        wait_for(|| locked(&r));
        let other = frame(480, 270);
        assert!(
            r.apply(&other, true).is_none(),
            "calibrating for the new size"
        );
        wait_for(|| locked(&r));
        assert!(r.apply(&other, true).is_some());
        let asked = model.asked.load(Ordering::SeqCst);
        r.recalibrate();
        assert!(!locked(&r));
        assert!(r.apply(&other, true).is_none());
        wait_for(|| locked(&r));
        assert!(model.asked.load(Ordering::SeqCst) > asked);
    }

    #[test]
    fn a_still_picture_waits_for_a_model_that_is_not_ready() {
        struct Late(AtomicUsize);
        impl GeometryEstimator for Late {
            fn ready(&self) -> bool {
                // Not ready the first few times it is asked.
                self.0.fetch_add(1, Ordering::SeqCst) > 2
            }
            fn estimate(&self, _: &RgbImage) -> Result<WarpParams> {
                Ok(TILTED)
            }
        }
        let r = Rectifier::new();
        r.set_estimator(Some(Arc::new(Late(AtomicUsize::new(0)))));
        r.configure(true, true);
        let raw = frame(320, 240);
        r.apply(&raw, true);
        wait_for(|| locked(&r));
    }

    #[test]
    fn corners_by_hand_crop_and_square_up_without_a_model() {
        let r = Rectifier::new();
        r.configure(true, true);
        let raw = frame(640, 480);
        assert!(r.apply(&raw, true).is_none());
        assert_eq!(r.slice(Rotation::None).state, RectifyState::Unavailable);
        r.set_editing(true, Some(&raw));
        assert_eq!(r.slice(Rotation::None).state, RectifyState::Editing);
        // Nothing stands out of this picture: no guess.
        assert_eq!(r.slice(Rotation::None).suggested, None);
        let drawn: Quad = [[100.0, 80.0], [500.0, 100.0], [520.0, 400.0], [90.0, 380.0]];
        let source = corners_to_source(&drawn, Rotation::None, (640, 480)).unwrap();
        r.set_corners(Some(source));
        let slice = r.slice(Rotation::None);
        assert_eq!(slice.state, RectifyState::Corners);
        assert_eq!(slice.corners, Some(drawn));
        let shown = r.apply(&raw, true).unwrap();
        // About the quad's own size: its longer edges.
        assert!((shown.width as i64 - 430).abs() <= 2, "{}", shown.width);
        assert!((shown.height as i64 - 300).abs() <= 2, "{}", shown.height);
        // The first corner's pixel is the output's first.
        assert_eq!(shown.y[0], raw.y[80 * 640 + 100]);
        r.set_corners(None);
        assert!(r.apply(&raw, true).is_none());
    }

    #[test]
    fn a_bright_page_in_a_dark_picture_is_where_the_handles_start() {
        let (w, h) = (640usize, 480usize);
        // A bright box from (200, 120) to (500, 360).
        let y = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if (200..500).contains(&x) && (120..360).contains(&y) {
                    220
                } else {
                    40
                }
            })
            .collect();
        let raw = Arc::new(YuvFrame {
            width: w,
            height: h,
            y,
            u: vec![128; w * h / 4],
            v: vec![128; w * h / 4],
        });
        let r = Rectifier::new();
        r.configure(true, true);
        r.apply(&raw, true);
        r.set_editing(true, Some(&raw));
        let near = |q: Quad, want: [[f32; 2]; 4]| {
            q.iter()
                .zip(want)
                .all(|(a, b)| (a[0] - b[0]).abs() < 6.0 && (a[1] - b[1]).abs() < 6.0)
        };
        let guess = r.slice(Rotation::None).suggested.expect("a guess");
        assert!(
            near(
                guess,
                [
                    [200.0, 120.0],
                    [500.0, 120.0],
                    [500.0, 360.0],
                    [200.0, 360.0]
                ]
            ),
            "{guess:?}"
        );
        // On the view turned right (480 wide, 640 high) the box is from (120, 200)
        // to (360, 500), and the guess still starts at its top-left.
        let turned = r.slice(Rotation::Cw90).suggested.unwrap();
        assert!(
            near(
                turned,
                [
                    [120.0, 200.0],
                    [360.0, 200.0],
                    [360.0, 500.0],
                    [120.0, 500.0]
                ]
            ),
            "{turned:?}"
        );
        // The guess goes when the setting is over.
        r.set_editing(false, None);
        assert_eq!(r.slice(Rotation::None).suggested, None);
    }

    #[test]
    fn corners_drawn_on_a_turned_view_come_out_upright() {
        let size = (640, 480);
        for rotation in [
            Rotation::None,
            Rotation::Cw90,
            Rotation::Cw180,
            Rotation::Cw270,
        ] {
            let (vw, vh) = rotation.rotated_size(size.0, size.1);
            let (vw, vh) = (vw as f32, vh as f32);
            // A box in the view's top-left quarter.
            let drawn: Quad = [
                [10.0, 20.0],
                [vw / 2.0, 20.0],
                [vw / 2.0, vh / 3.0],
                [10.0, vh / 3.0],
            ];
            let source = corners_to_source(&drawn, rotation, size).unwrap();
            assert_eq!(corners_to_view(source, rotation, size), drawn);
            let t = corner_transform(source, size.0, size.1).unwrap();
            // The output frame, turned as the view is, has the drawn box's shape.
            let (ow, oh) = rotation.rotated_size(t.width, t.height);
            let wide = (vw / 2.0 - 10.0) > (vh / 3.0 - 20.0);
            assert_eq!(ow > oh, wide, "{rotation:?}");
            // And the drawn top-left is the turned output's top-left: in the frame,
            // the corner the list starts at maps to the output's origin, which the
            // rotation then puts where it put the frame's.
            let (x, y) = t.homography.apply(source[0].0, source[0].1).unwrap();
            assert!(x.abs() < 1e-6 && y.abs() < 1e-6);
        }
        // Outside the view, or nothing to speak of: refused.
        let outside: Quad = [[-5.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        assert!(corners_to_source(&outside, Rotation::None, size).is_none());
        let speck: Quad = [[10.0, 10.0], [12.0, 10.0], [12.0, 12.0], [10.0, 12.0]];
        assert!(corners_to_source(&speck, Rotation::None, size).is_none());
    }
}
