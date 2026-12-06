//! How much a still scene's frames differ from one another in a recording: what
//! averaging them could remove. For each run of N frames, the luma's standard
//! deviation over time at every pixel, averaged over the picture, beside how much
//! the picture itself varies from pixel to pixel.
//!
//! ```text
//! cargo run --release -p squigl-core --example frame_noise -- RECORDING [N] [SKIP]
//! ```

use squigl_core::decode::{Backend, YuvFrame};
use squigl_core::replay::Replay;
use std::path::Path;
use std::sync::atomic::AtomicBool;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: frame_noise RECORDING [N] [SKIP]")?;
    let n: usize = args.next().map(|s| s.parse()).transpose()?.unwrap_or(20);
    let skip: usize = args.next().map(|s| s.parse()).transpose()?.unwrap_or(30);

    let mut replay = Replay::open(Path::new(&path), Backend::default())?;
    let stop = AtomicBool::new(false);
    let mut seen = 0usize;
    let mut run: Vec<Vec<u8>> = Vec::new();
    let mut size = (0, 0);
    let mut sink = |frame: &YuvFrame| -> squigl_core::Result<()> {
        seen += 1;
        if seen > skip {
            size = (frame.width, frame.height);
            run.push(frame.y.clone());
            if run.len() == n {
                report(&run, size);
                run.clear();
            }
        }
        Ok(())
    };
    replay.run(&mut sink, &stop)?;
    Ok(())
}

fn report(run: &[Vec<u8>], (w, h): (usize, usize)) {
    let n = run.len() as f64;
    let (mut noise, mut moved) = (0.0f64, 0usize);
    let mut mean = vec![0f32; w * h];
    for i in 0..w * h {
        let (mut sum, mut squares) = (0.0f64, 0.0f64);
        for frame in run {
            let v = frame[i] as f64;
            sum += v;
            squares += v * v;
        }
        let m = sum / n;
        let sd = (squares / n - m * m).max(0.0).sqrt();
        noise += sd;
        // More than this is something moving, not noise.
        if sd > 12.0 {
            moved += 1;
        }
        mean[i] = m as f32;
    }
    // The picture's own detail: the mean difference between horizontal neighbours.
    let mut detail = 0.0f64;
    for y in 0..h {
        for x in 1..w {
            detail += (mean[y * w + x] - mean[y * w + x - 1]).abs() as f64;
        }
    }
    println!(
        "{w}x{h}, {} frames: temporal sd {:.2} levels a pixel ({:.1}% of pixels moving); neighbouring pixels differ by {:.2}",
        run.len(),
        noise / (w * h) as f64,
        moved as f64 * 100.0 / (w * h) as f64,
        detail / (w * h) as f64
    );
}
