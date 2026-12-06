//! Page geometry: from the five numbers PP-DocLayoutV4's geometry head predicts (or
//! four corners someone dragged) to a homography that squares the page or screen up,
//! and the warp that applies it, to RGB8 or to the I420 planes a camera frame is.
//!
//! This was `lectern-geometry` (the lectern project, folded into squigl in December
//! 2026; `docs/rectify-findings.md` has its measurements). The homography and the gate
//! are a port of PaddleX's `page_rectify.py` (`build_page_homography`,
//! `plan_page_correction`); the tests pin the port to numbers the Python original
//! produced.
//!
//! No dependencies: images are plain byte buffers.

mod calibration;
mod find;
mod homography;
mod warp;

pub use calibration::Calibration;
pub use find::{find_bright_quad, FoundQuad};
pub use homography::Homography;
pub use warp::{fit_output, warp_i420, warp_rgb8, I420};

/// What the geometry head reports for one frame. The values describe the *rectifying*
/// transform, on the square the model saw (the frame stretched to 800 x 800).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WarpParams {
    /// Roll in degrees, in `[-180, 180)`: a quarter-turn multiple plus a residual.
    pub roll: f64,
    /// Confidence in the quarter turn, 0 to 1.
    pub confidence: f64,
    /// Shear in degrees.
    pub shear: f64,
    /// Horizontal keystone.
    pub kx: f64,
    /// Vertical keystone.
    pub ky: f64,
}

impl WarpParams {
    /// From the model's `warp_params` output row.
    pub fn from_array(v: [f32; 5]) -> Self {
        Self {
            roll: v[0] as f64,
            confidence: v[1] as f64,
            shear: v[2] as f64,
            kx: v[3] as f64,
            ky: v[4] as f64,
        }
    }

    /// The roll split into quarter turns (0 to 3) and the residual in degrees.
    pub fn split_roll(&self) -> (i32, f64) {
        let n = (self.roll / 90.0).round();
        ((n as i32).rem_euclid(4), self.roll - 90.0 * n)
    }
}

/// How a frame should be corrected.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Correction {
    /// Roll, shear and keystone together.
    Full(Homography),
    /// Only a quarter turn: the residual is too small to be worth resampling for.
    QuarterTurn(Homography),
    /// Nothing to correct.
    None,
    /// The model was not confident about the page's orientation.
    LowConfidence,
}

impl Correction {
    /// The homography to apply, if any.
    pub fn homography(&self) -> Option<Homography> {
        match self {
            Correction::Full(h) | Correction::QuarterTurn(h) => Some(*h),
            Correction::None | Correction::LowConfidence => None,
        }
    }
}

/// The thresholds of [`plan`]. The defaults are PaddleX's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gate {
    /// Below this confidence nothing is corrected.
    pub min_confidence: f64,
    /// A residual roll, shear or keystone of at least this many degrees earns the full
    /// correction.
    pub min_degrees: f64,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            min_confidence: 0.9,
            min_degrees: 2.0,
        }
    }
}

const MIN_DENOMINATOR: f64 = 0.15;
const MAX_TILT: f64 = 1.5;

fn projective(mut kx: f64, mut ky: f64, side: f64) -> Homography {
    let half = 0.5 * (kx.abs() + ky.abs());
    if 1.0 - half < MIN_DENOMINATOR && half > 1e-12 {
        let s = (1.0 - MIN_DENOMINATOR) / half;
        kx *= s;
        ky *= s;
    }
    Homography([
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [kx / side, ky / side, 1.0],
    ])
}

/// The homography that rectifies a `width` x `height` frame, mapping frame pixels to
/// rectified pixels (unbounded: see [`fit_output`]). `None` when the parameters amount
/// to the identity.
pub fn rectifying_homography(width: u32, height: u32, p: &WarpParams) -> Option<Homography> {
    let (w, h) = (width as f64, height as f64);
    let side = w.max(h);
    let mut m = Homography::IDENTITY;
    if p.kx.abs().max(p.ky.abs()) <= MAX_TILT {
        m = projective(p.kx, p.ky, side);
    }
    let (s, c) = p.roll.to_radians().sin_cos();
    m = Homography([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]]) * m;
    let t = p.shear.to_radians().tan();
    m = Homography([[1.0, t, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]) * m;
    if m.approx_eq(&Homography::IDENTITY, 1e-8) {
        return None;
    }
    // The model works on a square; a quarter turn swaps the output's sides.
    let odd = ((p.roll / 90.0).round() as i64).rem_euclid(2) == 1;
    let (ow, oh) = if odd { (h, w) } else { (w, h) };
    let sq_in = Homography::scale(side / w, side / h);
    let sq_out_inv = Homography::scale(ow / side, oh / side);
    let ctr = Homography::translate(-side / 2.0, -side / 2.0);
    let ctr_inv = Homography::translate(side / 2.0, side / 2.0);
    Some(sq_out_inv * ctr_inv * m * ctr * sq_in)
}

/// The keystone as an angle in degrees, the scale the gate compares it on.
pub fn keystone_degrees(width: u32, height: u32, kx: f64, ky: f64) -> f64 {
    let (w, h) = (width as f64, height as f64);
    let a = (kx.abs() * h / (2.0 * w)).atan();
    let b = (ky.abs() * w / (2.0 * h)).atan();
    a.max(b).to_degrees()
}

/// Decides what to do with a frame: the full correction, a bare quarter turn, or nothing.
pub fn plan(width: u32, height: u32, p: &WarpParams, gate: &Gate) -> Correction {
    if p.confidence < gate.min_confidence {
        return Correction::LowConfidence;
    }
    let (quarters, residual) = p.split_roll();
    let d = gate.min_degrees;
    if residual.abs() >= d || p.shear.abs() >= d || keystone_degrees(width, height, p.kx, p.ky) >= d
    {
        if let Some(h) = rectifying_homography(width, height, p) {
            return Correction::Full(h);
        }
    }
    if quarters != 0 {
        return Correction::QuarterTurn(Homography::quarter_turns(
            (4 - quarters) % 4,
            width,
            height,
        ));
    }
    Correction::None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wp(v: [f64; 5]) -> WarpParams {
        WarpParams {
            roll: v[0],
            confidence: v[1],
            shear: v[2],
            kx: v[3],
            ky: v[4],
        }
    }

    fn assert_matrix(h: Homography, want: [f64; 9]) {
        for (i, w) in want.iter().enumerate() {
            let got = h.0[i / 3][i % 3];
            assert!(
                (got - w).abs() <= 1e-6 * w.abs().max(1.0),
                "element {i}: got {got}, want {w}"
            );
        }
    }

    // Reference values: lectern's research/scripts/rectify.py (build_page_homography,
    // plan), the Python copy of PaddleX's page_rectify.py.

    #[test]
    fn full_correction_matches_the_reference() {
        let p = wp([10.306, 0.957, 8.546, 0.364, 0.066]);
        let want = [
            1.192750737,
            0.002589596115,
            -62.30173884,
            0.2706789348,
            1.016866308,
            -90.66517314,
            0.00056875,
            0.0001375,
            0.785,
        ];
        assert_matrix(rectifying_homography(640, 480, &p).unwrap(), want);
        match plan(640, 480, &p, &Gate::default()) {
            Correction::Full(h) => assert_matrix(h, want),
            other => panic!("expected a full correction, got {other:?}"),
        }
    }

    #[test]
    fn a_small_residual_on_a_turned_page_is_a_bare_quarter_turn() {
        let p = wp([-89.9, 1.0, -0.1, 0.003, -0.001]);
        assert_matrix(
            rectifying_homography(640, 360, &p).unwrap(),
            [
                0.002807244412,
                0.9994954307,
                -0.8074957445,
                -0.9984984769,
                0.002213917095,
                639.1210075,
                4.6875e-06,
                -2.777777778e-06,
                0.999,
            ],
        );
        match plan(640, 360, &p, &Gate::default()) {
            Correction::QuarterTurn(h) => {
                assert_matrix(h, [0.0, 1.0, 0.0, -1.0, 0.0, 639.0, 0.0, 0.0, 1.0])
            }
            other => panic!("expected a quarter turn, got {other:?}"),
        }
    }

    #[test]
    fn a_half_turn_is_two_quarter_turns() {
        let p = wp([179.8, 0.95, -0.1, 0.0, 0.0]);
        match plan(800, 600, &p, &Gate::default()) {
            Correction::QuarterTurn(h) => {
                assert_matrix(h, [-1.0, 0.0, 799.0, 0.0, -1.0, 599.0, 0.0, 0.0, 1.0])
            }
            other => panic!("expected a quarter turn, got {other:?}"),
        }
    }

    #[test]
    fn an_upright_page_is_left_alone() {
        let p = wp([0.2, 0.99, 0.3, 0.001, 0.0]);
        assert_eq!(plan(640, 480, &p, &Gate::default()), Correction::None);
        // The ungated homography still exists: the gate, not the maths, declines it.
        assert!(rectifying_homography(640, 480, &p).is_some());
    }

    #[test]
    fn low_confidence_corrects_nothing() {
        let p = wp([3.0, 0.5, 0.0, 0.0, 0.0]);
        assert_eq!(
            plan(640, 480, &p, &Gate::default()),
            Correction::LowConfidence
        );
    }

    #[test]
    fn strong_keystone_is_clamped_away_from_the_degenerate_case() {
        let p = wp([0.0, 1.0, 0.0, 1.4, 1.4]);
        assert_matrix(
            rectifying_homography(640, 480, &p).unwrap(),
            [
                1.425,
                0.5666666667,
                -272.0,
                0.31875,
                1.425,
                -204.0,
                0.001328125,
                0.001770833333,
                0.15,
            ],
        );
    }

    #[test]
    fn identity_parameters_give_no_homography() {
        assert!(rectifying_homography(640, 480, &wp([0.0, 1.0, 0.0, 0.0, 0.0])).is_none());
    }

    #[test]
    fn roll_splits_into_quarters_and_residual() {
        let (q, r) = wp([-93.2, 1.0, 0.0, 0.0, 0.0]).split_roll();
        assert_eq!(q, 3);
        assert!((r + 3.2).abs() < 1e-9);
    }
}
