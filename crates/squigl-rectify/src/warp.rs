use crate::Homography;

/// Fits a rectifying homography to an output image: translates the mapped frame to the
/// origin and scales it so its longer side is at most `max_side`. Returns the adjusted
/// homography and the output size. `None` if a corner maps to infinity.
pub fn fit_output(
    h: &Homography,
    width: u32,
    height: u32,
    max_side: u32,
) -> Option<(Homography, u32, u32)> {
    let (w, hh) = (width as f64, height as f64);
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for (x, y) in [(0.0, 0.0), (w, 0.0), (w, hh), (0.0, hh)] {
        let (u, v) = h.apply(x, y)?;
        x0 = x0.min(u);
        y0 = y0.min(v);
        x1 = x1.max(u);
        y1 = y1.max(v);
    }
    let (bw, bh) = (x1 - x0, y1 - y0);
    if !(bw.is_finite() && bh.is_finite()) || bw < 1.0 || bh < 1.0 {
        return None;
    }
    let s = (max_side as f64 / bw.max(bh)).min(1.0);
    let fitted = Homography::scale(s, s) * Homography::translate(-x0, -y0) * *h;
    Some((
        fitted,
        (bw * s).round().max(1.0) as u32,
        (bh * s).round().max(1.0) as u32,
    ))
}

/// Warps an RGB8 image by `h` (source pixels to output pixels) into an
/// `out_width` x `out_height` image, bilinear, with `fill` where the source has nothing.
pub fn warp_rgb8(
    src: &[u8],
    width: u32,
    height: u32,
    h: &Homography,
    out_width: u32,
    out_height: u32,
    fill: [u8; 3],
) -> Vec<u8> {
    assert_eq!(
        src.len(),
        (width * height * 3) as usize,
        "src is not width x height RGB8"
    );
    let mut out = vec![0u8; (out_width * out_height * 3) as usize];
    let inv = h.inverse();
    let (w, hh) = (width as i64, height as i64);
    for oy in 0..out_height {
        for ox in 0..out_width {
            let o = ((oy * out_width + ox) * 3) as usize;
            let at = inv.and_then(|m| m.apply(ox as f64, oy as f64));
            let px = match at {
                Some((x, y)) if x > -1.0 && y > -1.0 && x < w as f64 && y < hh as f64 => {
                    let (xf, yf) = (x.floor(), y.floor());
                    let (fx, fy) = (x - xf, y - yf);
                    let (xi, yi) = (xf as i64, yf as i64);
                    let sample = |sx: i64, sy: i64, c: usize| -> f64 {
                        if sx < 0 || sy < 0 || sx >= w || sy >= hh {
                            fill[c] as f64
                        } else {
                            src[((sy * w + sx) * 3) as usize + c] as f64
                        }
                    };
                    let mut p = [0u8; 3];
                    for (c, v) in p.iter_mut().enumerate() {
                        let top = sample(xi, yi, c) * (1.0 - fx) + sample(xi + 1, yi, c) * fx;
                        let bottom =
                            sample(xi, yi + 1, c) * (1.0 - fx) + sample(xi + 1, yi + 1, c) * fx;
                        *v = (top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8;
                    }
                    p
                }
                _ => fill,
            };
            out[o..o + 3].copy_from_slice(&px);
        }
    }
    out
}

/// A frame as a decoder gives it: full-size luma, and chroma at half the width and
/// height (both even).
#[derive(Debug, Clone, Copy)]
pub struct I420<'a> {
    pub width: usize,
    pub height: usize,
    pub y: &'a [u8],
    pub u: &'a [u8],
    pub v: &'a [u8],
}

/// Warps an I420 frame by `h` (source pixels to output pixels) into an
/// `out_width` x `out_height` one (both even), bilinear in each plane, black where
/// the source has nothing. Returns the Y, U and V planes. The rows are shared out
/// over up to eight threads: a camera frame is millions of pixels, thirty times a
/// second.
pub fn warp_i420(
    src: I420<'_>,
    h: &Homography,
    out_width: usize,
    out_height: usize,
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    assert!(
        [src.width, src.height, out_width, out_height]
            .iter()
            .all(|n| n.is_multiple_of(2)),
        "I420 sizes are even"
    );
    assert_eq!(src.y.len(), src.width * src.height, "the luma plane");
    let (cw, ch) = (src.width / 2, src.height / 2);
    assert!(
        src.u.len() == cw * ch && src.v.len() == cw * ch,
        "the chroma planes"
    );
    let (ow, oh) = (out_width, out_height);
    let mut y = vec![16u8; ow * oh];
    let mut u = vec![128u8; (ow / 2) * (oh / 2)];
    let mut v = vec![128u8; (ow / 2) * (oh / 2)];
    let Some(inverse) = h.inverse() else {
        return (y, u, v);
    };
    // A chroma sample sits at the middle of its 2 x 2 luma pixels.
    let to_luma = Homography::translate(0.5, 0.5) * Homography::scale(2.0, 2.0);
    let to_chroma = Homography::scale(0.5, 0.5) * Homography::translate(-0.5, -0.5);
    let chroma = to_chroma * inverse * to_luma;
    warp_plane(src.y, src.width, src.height, &inverse, &mut y, ow, 16);
    warp_plane(src.u, cw, ch, &chroma, &mut u, ow / 2, 128);
    warp_plane(src.v, cw, ch, &chroma, &mut v, ow / 2, 128);
    (y, u, v)
}

/// One plane: `out` (rows of `out_width`) from `src` through `inverse`, which takes
/// an output pixel to where it comes from.
fn warp_plane(
    src: &[u8],
    width: usize,
    height: usize,
    inverse: &Homography,
    out: &mut [u8],
    out_width: usize,
    fill: u8,
) {
    if out_width == 0 || out.is_empty() || width == 0 || height == 0 {
        return;
    }
    let rows = out.len() / out_width;
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(8)
        // Not worth a thread for less than a few thousand pixels each.
        .min((out.len() / 16384).max(1));
    let per = rows.div_ceil(threads);
    let m = &inverse.0;
    let (max_x, max_y) = ((width - 1) as f64, (height - 1) as f64);
    let band = |first_row: usize, band: &mut [u8]| {
        for (r, row) in band.chunks_mut(out_width).enumerate() {
            let oy = (first_row + r) as f64;
            let (x0, y0, d0) = (
                m[0][1] * oy + m[0][2],
                m[1][1] * oy + m[1][2],
                m[2][1] * oy + m[2][2],
            );
            for (ox, px) in row.iter_mut().enumerate() {
                let ox = ox as f64;
                let d = m[2][0] * ox + d0;
                if d.abs() < 1e-12 {
                    *px = fill;
                    continue;
                }
                let (x, y) = ((m[0][0] * ox + x0) / d, (m[1][0] * ox + y0) / d);
                // Half a pixel of grace: the edge pixels reach that far.
                if !(x >= -0.5 && y >= -0.5 && x <= max_x + 0.5 && y <= max_y + 0.5) {
                    *px = fill;
                    continue;
                }
                let (x, y) = (x.clamp(0.0, max_x), y.clamp(0.0, max_y));
                let (xi, yi) = (x as usize, y as usize);
                let (fx, fy) = ((x - xi as f64) as f32, (y - yi as f64) as f32);
                let (x1, y1) = ((xi + 1).min(width - 1), (yi + 1).min(height - 1));
                let at = |sx: usize, sy: usize| src[sy * width + sx] as f32;
                let top = at(xi, yi) * (1.0 - fx) + at(x1, yi) * fx;
                let bottom = at(xi, y1) * (1.0 - fx) + at(x1, y1) * fx;
                *px = (top * (1.0 - fy) + bottom * fy + 0.5) as u8;
            }
        }
    };
    if threads <= 1 {
        band(0, out);
        return;
    }
    std::thread::scope(|scope| {
        for (i, part) in out.chunks_mut(per * out_width).enumerate() {
            let band = &band;
            scope.spawn(move || band(i * per, part));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32) -> Vec<u8> {
        (0..h)
            .flat_map(|y| (0..w).flat_map(move |x| [(x * 7 % 256) as u8, (y * 11 % 256) as u8, 40]))
            .collect()
    }

    #[test]
    fn the_identity_copies_the_image() {
        let src = gradient(16, 9);
        assert_eq!(
            warp_rgb8(&src, 16, 9, &Homography::IDENTITY, 16, 9, [0, 0, 0]),
            src
        );
    }

    #[test]
    fn a_quarter_turn_moves_pixels_exactly() {
        let src = gradient(8, 5);
        let h = Homography::quarter_turns(1, 8, 5);
        let out = warp_rgb8(&src, 8, 5, &h, 5, 8, [0, 0, 0]);
        // Source (7, 0), the top-right corner, lands at output (0, 0).
        assert_eq!(&out[0..3], &src[7 * 3..7 * 3 + 3]);
    }

    #[test]
    fn outside_the_source_is_filled() {
        let src = gradient(4, 4);
        let out = warp_rgb8(
            &src,
            4,
            4,
            &Homography::translate(10.0, 0.0),
            4,
            4,
            [9, 8, 7],
        );
        assert_eq!(&out[0..3], &[9, 8, 7]);
    }

    /// A frame whose luma says where each pixel is, with chroma in two halves.
    fn frame(w: usize, h: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let y = (0..h)
            .flat_map(|r| (0..w).map(move |c| (16 + (c * 3 + r * 5) % 200) as u8))
            .collect();
        let u = (0..h / 2)
            .flat_map(|_| (0..w / 2).map(move |c| if c < w / 4 { 90 } else { 170 }))
            .collect();
        let v = vec![128; (w / 2) * (h / 2)];
        (y, u, v)
    }

    #[test]
    fn the_identity_copies_an_i420_frame() {
        let (y, u, v) = frame(32, 18);
        let src = I420 {
            width: 32,
            height: 18,
            y: &y,
            u: &u,
            v: &v,
        };
        let (wy, wu, wv) = warp_i420(src, &Homography::IDENTITY, 32, 18);
        assert_eq!((wy, wu, wv), (y, u, v));
    }

    #[test]
    fn a_shift_moves_luma_and_chroma_together_and_fills_with_black() {
        let (y, u, v) = frame(32, 16);
        let src = I420 {
            width: 32,
            height: 16,
            y: &y,
            u: &u,
            v: &v,
        };
        let (wy, wu, _) = warp_i420(src, &Homography::translate(8.0, 4.0), 32, 16);
        // Output (8, 4) is source (0, 0); what lies before it is black.
        assert_eq!(wy[4 * 32 + 8], y[0]);
        assert_eq!(wy[4 * 32 + 20], y[12]);
        assert_eq!(wy[0], 16);
        assert_eq!(wu[0], 128);
        // Chroma moved by half as many of its own pixels: its edge is at 8 + 4.
        assert_eq!(wu[2 * 16 + 4], u[0]);
        assert_eq!(wu[2 * 16 + 11], 90);
        assert_eq!(wu[2 * 16 + 12], 170);
    }

    /// Many threads give what one gives: a frame big enough to be shared out.
    #[test]
    fn a_large_frame_warps_the_same_in_bands_as_in_one_piece() {
        let (w, h) = (640, 360);
        let (y, u, v) = frame(w, h);
        let src = I420 {
            width: w,
            height: h,
            y: &y,
            u: &u,
            v: &v,
        };
        let tilt = Homography([
            [1.05, 0.08, -20.0],
            [-0.04, 0.97, 9.0],
            [0.0001, -0.00005, 1.0],
        ]);
        let (wy, _, _) = warp_i420(src, &tilt, w, h);
        let inverse = tilt.inverse().unwrap();
        for (ox, oy) in [
            (0usize, 0usize),
            (100, 50),
            (639, 359),
            (320, 180),
            (17, 301),
        ] {
            let (x, yy) = inverse.apply(ox as f64, oy as f64).unwrap();
            let got = wy[oy * w + ox];
            if x < -0.5 || yy < -0.5 || x > (w - 1) as f64 + 0.5 || yy > (h - 1) as f64 + 0.5 {
                assert_eq!(got, 16, "({ox}, {oy}) is outside the source");
                continue;
            }
            let (x, yy) = (x.clamp(0.0, (w - 1) as f64), yy.clamp(0.0, (h - 1) as f64));
            let (xi, yi) = (x as usize, yy as usize);
            let (fx, fy) = (x - xi as f64, yy - yi as f64);
            let at = |sx: usize, sy: usize| y[sy.min(h - 1) * w + sx.min(w - 1)] as f64;
            let want = (at(xi, yi) * (1.0 - fx) + at(xi + 1, yi) * fx) * (1.0 - fy)
                + (at(xi, yi + 1) * (1.0 - fx) + at(xi + 1, yi + 1) * fx) * fy;
            assert!(
                (got as f64 - want).abs() <= 1.0,
                "({ox}, {oy}): {got} vs {want}"
            );
        }
    }

    #[test]
    fn fitting_moves_the_frame_to_the_origin_and_caps_its_size() {
        let h = Homography::translate(-50.0, 20.0) * Homography::scale(2.0, 2.0);
        let (fitted, w, hh) = fit_output(&h, 100, 50, 100).unwrap();
        assert_eq!((w, hh), (100, 50));
        let (x, y) = fitted.apply(0.0, 0.0).unwrap();
        assert!(x.abs() < 1e-9 && y.abs() < 1e-9);
    }
}
