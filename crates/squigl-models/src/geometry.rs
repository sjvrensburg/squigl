//! Page geometry: PP-DocLayoutV4's `warp_params` head (PaddlePaddle's official ONNX
//! export) on ONNX Runtime. One frame in, five numbers out -- roll, the confidence
//! in its quarter turn, shear and the two keystone terms -- which `squigl-rectify`
//! turns into the homography that squares the page up.
//!
//! The graph is the whole detector (the same inputs as PP-DocLayoutV3's, see
//! [`crate::layout`]); only its sixth output is read. The frame is *stretched* to
//! the square, values in `[0, 1]`, no mean or standard deviation: the model was
//! trained that way, and a letterboxed frame is out of distribution.
//!
//! On the CPU only, and outside [`crate::RUNTIME`] (as Kokoro is): ONNX Runtime's
//! WebGPU provider gave a wrong roll for this graph when lectern measured it
//! (`docs/rectify-findings.md`), and the model only runs for the second or two a
//! calibration takes.

use super::lifecycle::{Lifecycle, OnDevice, State};
use super::{models, Device};
use anyhow::{anyhow, bail, Result};
use image::RgbImage;
use ndarray::{Array, IxDyn};
use ort::session::Session;
use ort::value::Tensor;
use squigl_engine::model::{ModelContext, ModelPhase};
use squigl_engine::rectify::{GeometryEstimator, WarpParams};
use std::sync::Arc;

/// The network's input edge; the image is stretched to it, not letterboxed.
const INPUT: u32 = 800;
/// The geometry head's output in PaddlePaddle's export.
const OUTPUT: &str = "fetch_name_5";

/// The model: one session.
pub struct Geometry {
    session: Session,
}

impl OnDevice for Geometry {
    fn device(&self) -> Device {
        Device::Cpu
    }
}

impl Geometry {
    pub fn load(dir: &std::path::Path) -> Result<Self> {
        let session = super::open_session(&dir.join("inference.onnx"), Device::Cpu)?;
        Ok(Self { session })
    }

    /// The geometry of what `img` shows.
    pub fn estimate(&mut self, img: &RgbImage) -> Result<WarpParams> {
        if img.width() == 0 || img.height() == 0 {
            bail!("empty image");
        }
        let small =
            image::imageops::resize(img, INPUT, INPUT, image::imageops::FilterType::Triangle);
        let plane = (INPUT * INPUT) as usize;
        let mut chw = vec![0f32; 3 * plane];
        for (i, px) in small.pixels().enumerate() {
            for c in 0..3 {
                chw[c * plane + i] = px.0[c] as f32 / 255.0;
            }
        }
        let image_t = Array::from_shape_vec(IxDyn(&[1, 3, INPUT as usize, INPUT as usize]), chw)?;
        let im_shape = Array::from_shape_vec(IxDyn(&[1, 2]), vec![INPUT as f32, INPUT as f32])?;
        // Only the boxes use it, and they are not read.
        let scale = Array::from_shape_vec(IxDyn(&[1, 2]), vec![1f32, 1.0])?;
        let out = self.session.run(ort::inputs![
            "im_shape" => Tensor::from_array(im_shape)?,
            "image" => Tensor::from_array(image_t)?,
            "scale_factor" => Tensor::from_array(scale)?,
        ])?;
        let values: Vec<f32> = out[OUTPUT]
            .try_extract_array::<f32>()?
            .iter()
            .copied()
            .collect();
        parse(&values)
    }
}

/// Checks the head's output row and names its values.
fn parse(values: &[f32]) -> Result<WarpParams> {
    let v: &[f32; 5] = values
        .try_into()
        .map_err(|_| anyhow!("{OUTPUT} has {} values, expected 5", values.len()))?;
    if v.iter().any(|x| !x.is_finite()) {
        bail!("{OUTPUT} is not finite: {v:?}");
    }
    Ok(WarpParams::from_array(*v))
}

/// The model as the rectified view uses it: prepared (found, downloaded if need be,
/// loaded) on a thread, at once when built eagerly, else on
/// [`GeometryEstimator::prepare`]; `estimate` refuses until it is ready.
pub struct GeometryService {
    life: Arc<Lifecycle<Geometry>>,
}

impl GeometryService {
    pub fn new(ctx: &ModelContext) -> Self {
        Self {
            life: Lifecycle::new(
                &models::PAGE_GEOMETRY,
                "PP-DocLayoutV4",
                ctx,
                |dir, report| {
                    report(ModelPhase::Loading {
                        device: Device::Cpu.name().to_string(),
                    });
                    Geometry::load(dir)
                },
            ),
        }
    }
}

impl GeometryEstimator for GeometryService {
    fn name(&self) -> &str {
        "page geometry (PP-DocLayoutV4)"
    }

    fn phase(&self) -> Option<ModelPhase> {
        Some(self.life.phase.get())
    }

    fn ready(&self) -> bool {
        // By the phase, not the model's own lock: an estimate holds that for as
        // long as it runs, and this is asked from the engine's thread.
        matches!(self.life.phase.get(), ModelPhase::Ready { .. })
    }

    fn prepare(&self) {
        self.life.prepare();
    }

    fn cancel_prepare(&self) {
        self.life.cancel();
    }

    fn estimate(&self, img: &RgbImage) -> Result<WarpParams> {
        let mut state = self.life.state.lock().unwrap();
        match &mut *state {
            State::Ready(g) => g.estimate(img),
            _ => Err(anyhow!(
                "the page geometry model is not ready: {}",
                self.life.not_ready()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_reads_the_five_values_in_order() {
        // All exact in binary, so the f32 -> f64 widening is lossless.
        let p = parse(&[10.5, 0.75, -4.25, 0.25, -0.125]).unwrap();
        assert_eq!(
            p,
            WarpParams {
                roll: 10.5,
                confidence: 0.75,
                shear: -4.25,
                kx: 0.25,
                ky: -0.125,
            }
        );
    }

    #[test]
    fn parse_refuses_another_count_and_values_that_are_not_numbers() {
        for n in [0, 4, 6] {
            let err = parse(&vec![1.0; n]).unwrap_err().to_string();
            assert!(err.contains(&format!("has {n} values")), "{err}");
        }
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let err = parse(&[0.0, 1.0, 0.0, bad, 0.0]).unwrap_err().to_string();
            assert!(err.contains("is not finite"), "{err}");
        }
    }

    /// A screen filmed off its axis, against what lectern's cut of the same model
    /// and PaddlePaddle's own runtime gave for it.
    #[test]
    #[ignore = "needs the page geometry model (~137 MB): downloads it unless found"]
    fn the_off_axis_frame_is_read_as_lectern_read_it() {
        let dir = models::PAGE_GEOMETRY
            .ensure(&|p| println!("{}", p.describe()), &Default::default())
            .unwrap();
        let mut model = Geometry::load(&dir).unwrap();
        let img = image::open(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("testdata/geometry/offaxis-frame.jpg"),
        )
        .unwrap()
        .to_rgb8();
        let t = std::time::Instant::now();
        let p = model.estimate(&img).unwrap();
        println!("{p:?} in {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
        let t = std::time::Instant::now();
        for _ in 0..5 {
            model.estimate(&img).unwrap();
        }
        println!("then {:.0} ms each", t.elapsed().as_secs_f64() * 1e3 / 5.0);
        // Lectern's numbers were 10.31, 0.957, 8.55, 0.364, 0.066 through OpenCV's
        // resize; `image`'s differs by less than one frame differs from the next.
        assert!((p.roll - 10.3).abs() < 0.3, "{p:?}");
        assert!((p.confidence - 0.957).abs() < 0.02, "{p:?}");
        assert!((p.shear - 8.5).abs() < 0.3, "{p:?}");
        assert!((p.kx - 0.38).abs() < 0.05, "{p:?}");
        assert!((p.ky - 0.066).abs() < 0.02, "{p:?}");
    }
}
