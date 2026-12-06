//! How long the I420 warp takes at camera sizes: `cargo run --release -p squigl-rectify --example warp_speed`.
use squigl_rectify::{fit_output, rectifying_homography, warp_i420, WarpParams, I420};
use std::time::Instant;

fn main() {
    let params = WarpParams {
        roll: 8.0,
        confidence: 0.98,
        shear: 3.0,
        kx: 0.2,
        ky: 0.05,
    };
    for (w, h) in [(1280usize, 720usize), (1920, 1080), (3840, 2160)] {
        let y = vec![100u8; w * h];
        let c = vec![128u8; w * h / 4];
        let m = rectifying_homography(w as u32, h as u32, &params).unwrap();
        let (m, ow, oh) = fit_output(&m, w as u32, h as u32, w as u32).unwrap();
        let (ow, oh) = ((ow & !1) as usize, (oh & !1) as usize);
        let src = I420 {
            width: w,
            height: h,
            y: &y,
            u: &c,
            v: &c,
        };
        let t = Instant::now();
        let n = 20;
        for _ in 0..n {
            std::hint::black_box(warp_i420(src, &m, ow, oh));
        }
        println!(
            "{w}x{h} -> {ow}x{oh}: {:.1} ms a frame",
            t.elapsed().as_secs_f64() * 1e3 / n as f64
        );
    }
}
