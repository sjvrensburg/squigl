use crate::WarpParams;

/// Turns a run of per-frame estimates into one to hold.
///
/// The camera and the screen are fixed, so the geometry is estimated over a short run of
/// frames and then locked. A single frame's estimate wobbles by about a degree (measured
/// on real footage, see `docs/rectify-findings.md`); the median over the run does not, and a
/// presenter crossing the screen during the run only costs a few outliers.
#[derive(Debug, Clone)]
pub struct Calibration {
    samples: Vec<WarpParams>,
    needed: usize,
}

impl Calibration {
    /// A calibration that locks after `needed` frames (at least one).
    pub fn new(needed: usize) -> Self {
        Self {
            samples: Vec::new(),
            needed: needed.max(1),
        }
    }

    /// Adds one frame's estimate.
    pub fn push(&mut self, p: WarpParams) {
        self.samples.push(p);
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// The estimate to hold, once enough frames are in. The quarter turn is the one most
    /// frames agree on; the residual roll, shear and keystone are medians over the frames
    /// that agree with it; the confidence is the lowest among those frames.
    pub fn locked(&self) -> Option<WarpParams> {
        if self.samples.len() < self.needed {
            return None;
        }
        let mut votes = [0usize; 4];
        for s in &self.samples {
            votes[s.split_roll().0 as usize] += 1;
        }
        let quarter = (0..4).max_by_key(|&q| votes[q]).unwrap() as i32;
        let agreeing: Vec<&WarpParams> = self
            .samples
            .iter()
            .filter(|s| s.split_roll().0 == quarter)
            .collect();
        let median = |f: &dyn Fn(&WarpParams) -> f64| -> f64 {
            let mut v: Vec<f64> = agreeing.iter().map(|s| f(s)).collect();
            v.sort_by(|a, b| a.total_cmp(b));
            let n = v.len();
            if n % 2 == 1 {
                v[n / 2]
            } else {
                0.5 * (v[n / 2 - 1] + v[n / 2])
            }
        };
        let roll = 90.0 * quarter as f64 + median(&|s| s.split_roll().1);
        Some(WarpParams {
            // Back into [-180, 180), the range the model reports.
            roll: (roll + 180.0).rem_euclid(360.0) - 180.0,
            confidence: agreeing
                .iter()
                .map(|s| s.confidence)
                .fold(f64::INFINITY, f64::min),
            shear: median(&|s| s.shear),
            kx: median(&|s| s.kx),
            ky: median(&|s| s.ky),
        })
    }

    /// Starts over, e.g. after the camera was moved.
    pub fn reset(&mut self) {
        self.samples.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wp(roll: f64, shear: f64, kx: f64) -> WarpParams {
        WarpParams {
            roll,
            confidence: 0.98,
            shear,
            kx,
            ky: 0.0,
        }
    }

    #[test]
    fn nothing_is_locked_before_enough_frames() {
        let mut c = Calibration::new(3);
        c.push(wp(5.0, 1.0, 0.1));
        c.push(wp(5.2, 1.1, 0.1));
        assert!(c.locked().is_none());
        c.push(wp(4.8, 0.9, 0.1));
        assert!(c.locked().is_some());
    }

    #[test]
    fn the_median_ignores_an_outlier() {
        let mut c = Calibration::new(5);
        for p in [
            wp(5.0, 4.0, 0.30),
            wp(5.2, 4.2, 0.31),
            wp(4.9, 3.9, 0.29),
            wp(5.1, 4.1, 0.30),
            wp(14.0, 11.0, 0.9),
        ] {
            c.push(p);
        }
        let l = c.locked().unwrap();
        assert!((l.roll - 5.1).abs() < 1e-9);
        assert!((l.shear - 4.1).abs() < 1e-9);
        assert!((l.kx - 0.30).abs() < 1e-9);
    }

    #[test]
    fn a_minority_quarter_turn_is_outvoted_and_left_out() {
        let mut c = Calibration::new(3);
        c.push(wp(1.0, 0.0, 0.0));
        c.push(wp(-178.0, 9.0, 0.0)); // one frame read upside down
        c.push(wp(1.4, 0.2, 0.0));
        let l = c.locked().unwrap();
        assert!((l.roll - 1.2).abs() < 1e-9);
        assert!((l.shear - 0.1).abs() < 1e-9);
    }

    #[test]
    fn a_half_turn_stays_in_the_models_range() {
        let mut c = Calibration::new(2);
        c.push(wp(179.5, 0.0, 0.0));
        c.push(wp(-179.5, 0.0, 0.0));
        let l = c.locked().unwrap();
        assert!((-180.0..180.0).contains(&l.roll));
        assert_eq!(l.split_roll().0, 2);
    }
}
