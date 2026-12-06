//! Finds the bright page or screen in a darker scene without a model, and writes it
//! squared up by its corners: `squigl_rectify::find_bright_quad` on a still.
//!
//! ```text
//! cargo run --release -p squigl-models --example find_page -- IMAGE OUT.png
//! ```

use anyhow::{bail, Context, Result};
use squigl_rectify::{find_bright_quad, warp_rgb8, Homography};

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [input, output] = args.as_slice() else {
        bail!("usage: find_page IMAGE OUT.png");
    };
    let img = image::open(input).context("reading the image")?.to_rgb8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    let luma = image::imageops::grayscale(&img);
    let Some(found) = find_bright_quad(luma.as_raw(), w, h) else {
        bail!("nothing bright and four-sided stands out");
    };
    let c = found.corners;
    println!(
        "corners {:?}; covers {:.0}% of the picture; fit {:.2}",
        c.map(|(x, y)| (x.round() as i64, y.round() as i64)),
        found.coverage * 100.0,
        found.fit
    );
    let len = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    let ow = len(c[0], c[1]).max(len(c[3], c[2])).round().max(2.0);
    let oh = len(c[0], c[3]).max(len(c[1], c[2])).round().max(2.0);
    let m = Homography::from_points(c, [(0.0, 0.0), (ow, 0.0), (ow, oh), (0.0, oh)])
        .context("the corners do not make a shape")?;
    let pixels = warp_rgb8(
        img.as_raw(),
        w as u32,
        h as u32,
        &m,
        ow as u32,
        oh as u32,
        [0, 0, 0],
    );
    image::RgbImage::from_raw(ow as u32, oh as u32, pixels)
        .expect("ow x oh RGB8")
        .save(output)
        .context("writing the result")?;
    Ok(())
}
