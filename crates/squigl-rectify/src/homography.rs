use std::ops::Mul;

/// A 3 x 3 projective transform of the plane, row-major.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Homography(pub [[f64; 3]; 3]);

impl Homography {
    pub const IDENTITY: Homography =
        Homography([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

    pub fn scale(sx: f64, sy: f64) -> Self {
        Homography([[sx, 0.0, 0.0], [0.0, sy, 0.0], [0.0, 0.0, 1.0]])
    }

    pub fn translate(dx: f64, dy: f64) -> Self {
        Homography([[1.0, 0.0, dx], [0.0, 1.0, dy], [0.0, 0.0, 1.0]])
    }

    /// The map from a `width` x `height` image to itself turned `k` quarter turns
    /// counter-clockwise (what NumPy's `rot90(img, k)` does to pixel coordinates).
    pub fn quarter_turns(k: i32, width: u32, height: u32) -> Self {
        let (mut w, mut h) = (width as f64, height as f64);
        let mut m = Homography::IDENTITY;
        for _ in 0..k.rem_euclid(4) {
            m = Homography([[0.0, 1.0, 0.0], [-1.0, 0.0, w - 1.0], [0.0, 0.0, 1.0]]) * m;
            std::mem::swap(&mut w, &mut h);
        }
        m
    }

    /// Where the point lands. `None` if it maps to infinity.
    pub fn apply(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let m = &self.0;
        let d = m[2][0] * x + m[2][1] * y + m[2][2];
        if d.abs() < 1e-12 {
            return None;
        }
        Some((
            (m[0][0] * x + m[0][1] * y + m[0][2]) / d,
            (m[1][0] * x + m[1][1] * y + m[1][2]) / d,
        ))
    }

    /// The inverse transform. `None` if the matrix is singular.
    pub fn inverse(&self) -> Option<Self> {
        let m = &self.0;
        let c = |r1: usize, c1: usize, r2: usize, c2: usize| {
            m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]
        };
        let adj = [
            [c(1, 1, 2, 2), -c(0, 1, 2, 2), c(0, 1, 1, 2)],
            [-c(1, 0, 2, 2), c(0, 0, 2, 2), -c(0, 0, 1, 2)],
            [c(1, 0, 2, 1), -c(0, 0, 2, 1), c(0, 0, 1, 1)],
        ];
        let det = m[0][0] * adj[0][0] + m[0][1] * adj[1][0] + m[0][2] * adj[2][0];
        if det.abs() < 1e-15 {
            return None;
        }
        let mut out = [[0.0; 3]; 3];
        for r in 0..3 {
            for col in 0..3 {
                out[r][col] = adj[r][col] / det;
            }
        }
        Some(Homography(out))
    }

    /// The transform that takes `from`'s four points to `to`'s, in order. `None`
    /// when the points do not determine one (three in a line, two the same).
    pub fn from_points(from: [(f64, f64); 4], to: [(f64, f64); 4]) -> Option<Self> {
        // The eight unknowns of a matrix with its last element 1, two equations a
        // point pair: x' (g x + h y + 1) = a x + b y + c, and the same for y'.
        let mut m = [[0.0f64; 9]; 8];
        for i in 0..4 {
            let ((x, y), (u, v)) = (from[i], to[i]);
            m[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
            m[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
        }
        // Gaussian elimination with partial pivoting.
        for col in 0..8 {
            let pivot = (col..8).max_by(|&a, &b| m[a][col].abs().total_cmp(&m[b][col].abs()))?;
            if m[pivot][col].abs() < 1e-10 {
                return None;
            }
            m.swap(col, pivot);
            for row in 0..8 {
                if row != col {
                    let f = m[row][col] / m[col][col];
                    if f != 0.0 {
                        let pivot_row = m[col];
                        for (v, p) in m[row].iter_mut().zip(pivot_row).skip(col) {
                            *v -= f * p;
                        }
                    }
                }
            }
        }
        let s: Vec<f64> = (0..8).map(|i| m[i][8] / m[i][i]).collect();
        let h = Homography([[s[0], s[1], s[2]], [s[3], s[4], s[5]], [s[6], s[7], 1.0]]);
        h.0.iter().flatten().all(|v| v.is_finite()).then_some(h)
    }

    pub fn approx_eq(&self, other: &Self, tolerance: f64) -> bool {
        self.0
            .iter()
            .flatten()
            .zip(other.0.iter().flatten())
            .all(|(a, b)| (a - b).abs() <= tolerance + 1e-5 * b.abs())
    }
}

impl Mul for Homography {
    type Output = Homography;

    fn mul(self, rhs: Homography) -> Homography {
        let mut out = [[0.0; 3]; 3];
        for (r, row) in out.iter_mut().enumerate() {
            for (c, v) in row.iter_mut().enumerate() {
                *v = (0..3).map(|k| self.0[r][k] * rhs.0[k][c]).sum();
            }
        }
        Homography(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_undoes_the_transform() {
        let h = Homography([[1.2, 0.1, -30.0], [0.05, 0.9, 12.0], [0.0004, -0.0002, 1.0]]);
        let (x, y) = h.apply(100.0, 50.0).unwrap();
        let (bx, by) = h.inverse().unwrap().apply(x, y).unwrap();
        assert!((bx - 100.0).abs() < 1e-9 && (by - 50.0).abs() < 1e-9);
    }

    #[test]
    fn four_points_determine_the_transform() {
        let from = [(10.0, 20.0), (300.0, 40.0), (280.0, 220.0), (30.0, 200.0)];
        let to = [(0.0, 0.0), (320.0, 0.0), (320.0, 180.0), (0.0, 180.0)];
        let h = Homography::from_points(from, to).unwrap();
        for (f, t) in from.iter().zip(to) {
            let (x, y) = h.apply(f.0, f.1).unwrap();
            assert!((x - t.0).abs() < 1e-6 && (y - t.1).abs() < 1e-6, "{f:?}");
        }
        // Three corners in a line determine nothing.
        let flat = [(0.0, 0.0), (10.0, 0.0), (20.0, 0.0), (0.0, 10.0)];
        assert!(Homography::from_points(flat, to).is_none());
    }

    #[test]
    fn a_singular_matrix_has_no_inverse() {
        assert!(
            Homography([[1.0, 2.0, 3.0], [2.0, 4.0, 6.0], [0.0, 0.0, 1.0]])
                .inverse()
                .is_none()
        );
    }

    #[test]
    fn four_quarter_turns_come_back_round() {
        assert_eq!(Homography::quarter_turns(4, 640, 480), Homography::IDENTITY);
        // One turn sends the top-right corner to the top-left.
        let (x, y) = Homography::quarter_turns(1, 640, 480)
            .apply(639.0, 0.0)
            .unwrap();
        assert_eq!((x, y), (0.0, 0.0));
    }
}
