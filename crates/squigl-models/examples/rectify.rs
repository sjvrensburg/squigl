//! Squares up a still: estimates the geometry of one or more frames of the same
//! scene (their median, as the live view locks it) and writes the first one
//! rectified. What lectern's `rectify` command was.
//!
//! ```text
//! cargo run --release -p squigl-models --example rectify -- [--ungated] [--max-side N] FRAME... OUT.png
//! ```
//!
//! The model (PP-DocLayoutV4, ~137 MB) is downloaded on first use unless it is found
//! (see `SQUIGL_MODEL_DIR`).

use std::path::PathBuf;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use squigl_models::geometry::Geometry;
use squigl_models::models::PAGE_GEOMETRY;
use squigl_rectify::{
    fit_output, plan, rectifying_homography, warp_rgb8, Calibration, Correction, Gate, WarpParams,
};

fn main() -> Result<()> {
    let mut ungated = false;
    let mut max_side = 1600u32;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--ungated") => ungated = true,
            Some("--max-side") => {
                max_side = args
                    .next()
                    .and_then(|v| v.to_str()?.parse().ok())
                    .context("--max-side takes a number of pixels")?;
            }
            _ => paths.push(arg.into()),
        }
    }
    let Some(output) = paths.pop().filter(|_| !paths.is_empty()) else {
        bail!("usage: rectify [--ungated] [--max-side N] FRAME... OUT.png");
    };

    let dir = PAGE_GEOMETRY.ensure(&|p| eprintln!("{}", p.describe()), &Default::default())?;
    let mut model = Geometry::load(&dir)?;
    let mut calibration = Calibration::new(paths.len());
    let mut first = None;
    for path in &paths {
        let img = image::open(path)
            .with_context(|| format!("reading {}", path.display()))?
            .to_rgb8();
        let t = Instant::now();
        let p = model.estimate(&img)?;
        println!(
            "{}: {}  ({:.0} ms)",
            path.display(),
            describe(&p),
            t.elapsed().as_secs_f64() * 1000.0
        );
        calibration.push(p);
        first.get_or_insert(img);
    }
    let img = first.expect("at least one frame");
    let locked = calibration.locked().expect("one estimate per frame");
    if paths.len() > 1 {
        println!("locked: {}", describe(&locked));
    }
    let (w, h) = (img.width(), img.height());
    let homography = if ungated {
        rectifying_homography(w, h, &locked)
    } else {
        let correction = plan(w, h, &locked, &Gate::default());
        println!(
            "correction: {}",
            match correction {
                Correction::Full(_) => "full (roll, shear and keystone)",
                Correction::QuarterTurn(_) => "quarter turn only",
                Correction::None => "none needed",
                Correction::LowConfidence => "none: the model was not confident",
            }
        );
        correction.homography()
    };
    let Some(homography) = homography else {
        img.save(&output)
            .with_context(|| format!("writing {}", output.display()))?;
        println!("wrote {} unchanged", output.display());
        return Ok(());
    };
    let Some((fitted, ow, oh)) = fit_output(&homography, w, h, max_side) else {
        bail!("the estimated geometry sends part of the frame to infinity; not rectifying");
    };
    let pixels = warp_rgb8(img.as_raw(), w, h, &fitted, ow, oh, [0, 0, 0]);
    image::RgbImage::from_raw(ow, oh, pixels)
        .expect("warp_rgb8 returns ow x oh RGB8")
        .save(&output)
        .with_context(|| format!("writing {}", output.display()))?;
    println!("wrote {} ({ow} x {oh})", output.display());
    Ok(())
}

fn describe(p: &WarpParams) -> String {
    format!(
        "roll {:.2}°, shear {:.2}°, keystone ({:.3}, {:.3}), confidence {:.2}",
        p.roll, p.shear, p.kx, p.ky, p.confidence
    )
}
