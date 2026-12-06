# Page geometry and upscaling: what was measured

These are the lectern project's findings (2026-12-05), brought in when lectern was
folded into squigl (December 2026). They are the evidence behind the squared-up view
(`docs/rectified-view.md`) and behind what has *not* been built (section 5). The
scripts they name (`isolate.py`, `eval_geom.py`, …) were throwaway probes and stayed in
the lectern repository; "lectern" below is that project's Rust port, now
`crates/squigl-rectify` and `squigl-models`' `geometry.rs`.

## In squigl (2026-12-06)

- Squigl does not use the cut graph of section 1. PaddlePaddle's own export,
  `PaddlePaddle/PP-DocLayoutV4_onnx` (Apache-2.0), carries the geometry head as its
  sixth output (`fetch_name_5`, `[N, 5]`); fed as PP-DocLayoutV3 is (the frame
  stretched to 800 x 800, values in `[0, 1]`), it gives the cut graph's numbers. So the
  model is downloaded from its publisher at a pinned revision, checked against a
  SHA-256 like the others, and nothing has to be hosted. The cost is the size (137 MB
  against 93) and the time: about 180 ms an estimate on the CPU against the cut graph's
  148, which a calibration of 20 estimates pays once (about 4 s).
- The frame warp (`squigl_rectify::warp_i420`, bilinear in each plane, rows shared
  over up to eight threads) took 2.0 ms at 1280 x 720, 4.0 ms at 1920 x 1080 and 16 ms
  at 3840 x 2160 on one core of the machine below.
- On the off-axis frame of section 4's last paragraph the model in squigl reads roll
  10.39°, shear 8.43°, keystone 0.396 (`the_off_axis_frame_is_read_as_lectern_read_it`).

## Lectern's findings

Measured on 2026-12-05 on one machine (Ryzen AI Max+ 395, Radeon 8060S integrated GPU).
Timings are medians on that machine, not quiet-box paired runs: trust the ratios. The
scripts are in `scripts/`; they were written as throwaway probes and carry hard-coded
relative paths (`out/`, `sr/`), so read them as a record of what was run.

### 1. The geometry head can be cut out of PP-DocLayoutV4

`warp_params` (roll °, quadrant confidence, shear °, kx, ky) comes from four convolutions
on the stride-16 encoder feature map. Cutting the ONNX export at that output
(`onnx.utils.extract_model`) keeps the backbone and nearly all of the hybrid encoder and
drops the decoder. Output is bit-identical to the full model (`isolate.py`).

| | Full V4 FP32 | Geometry only FP32 |
|---|---|---|
| Size | 136 MB | 93 MB |
| Parameters | 33.6 M | 23.3 M |
| ONNX Runtime CPU, 4 threads | 217 ms | 160 ms |

The graph is almost pure convolution (114 Conv, 8 MatMul), so it quantizes (29 MB INT8,
head convolutions kept FP32, `quant_geom.py`) and accepts smaller square inputs whose side
is a multiple of 32 (`export_geom.py`).

### 2. Accuracy on synthetic distortions (`eval_geom.py`, `scene.py`)

16 pages from 52 academic PDFs, known homographies applied.

- Quarter turns: recovered at 800 down to 416; unreliable at 320.
- Roll and shear: 75 to 85 % removed; residual tilt after rectifying an 8° roll is about
  1.1° at 800 and 1.9° at 480.
- Keystone: **not** recovered when the page fills the frame on a white surround.
  **Recovered** when the page is a quad inside a darker scene: a 6 to 15° distortion comes
  back to about 1.2° (12 pages, FP32 at 800).
- Confidence stayed near 1.0 throughout, including on wrong answers.

### 3. Real footage (`frames.py`)

Stills from eight 2008 to 2010 user-group recordings found on YouTube, judged by eye (no
ground truth).

- Screen filling most of the frame, shot off-axis (5 frames, 4 videos): visibly squared up,
  despite projector glare and a presenter in front of the screen.
- Small screen in a wide room (2 videos): no useful result; one frame was distorted by a
  false correction at confidence 1.00.
- An already-square slide capture: correctly left alone.
- Over a 10 s handheld burst (20 frames): roll ±0.8 to 0.9°, shear ±1.2 to 1.4°. Hence the
  calibrate-and-lock design.
- INT8 at 480 disagreed with FP32 at 800 more than on synthetic pages (roll 1 to 3° lower,
  keystone up to 2x different, one 180° flip on a dim frame). Resolution and quantization
  effects were not separated.

### 4. Speed (`bench_ort.py`, `bench_torch2.py`, `et.py`)

One real frame, geometry-only graph.

| Engine | Device | 800 px | 480 px | Output |
|---|---|---|---|---|
| ONNX Runtime FP32, 4 threads | CPU | 148 ms | 50 ms | reference |
| ONNX Runtime FP32, best thread count | CPU | 71 ms | 28 ms | same |
| ONNX Runtime INT8, best thread count | CPU | 62 ms | 19 ms | shear differs (11.8° vs 8.5°) |
| ExecuTorch 1.6, XNNPACK | CPU | 89 ms | 38 ms | identical |
| OpenVINO 2026.5 FP32 | CPU | 27 ms | 11 ms | within 0.07° |
| PyTorch ROCm FP32 | iGPU | 47 ms | 20 ms | identical |
| PyTorch ROCm FP16 | iGPU | 16 ms | 9 ms | within 0.06° |
| ONNX Runtime WebGPU 1.27 (Python wheel) | iGPU | 43 ms | 18 ms | **wrong** (−90° roll for 10°) |

- OpenVINO ran at its default thread count (not pinned).
- The WebGPU failure was not diagnosed, and that wheel is older than the runtime lectern
  pins. Check the graph on the pinned runtime before offering a GPU path.
- ExecuTorch's Vulkan backend exported but the pip runtime does not include it.
- No NVIDIA hardware was available.

The Rust port (`lectern rectify`) reads roll 10.39°, shear 8.43°, kx 0.396 on the frame
where the Python pipeline reads 10.31°, 8.55°, 0.364. The difference is in decoding and
resizing, and is inside the frame-to-frame spread above.

### 5. Super-resolution for slide text (`sr_*.py`)

Ground truth: text from 8 PDF pages at two sizes, degraded with blur, x2 downscale, noise,
JPEG quality 60, and 20 frames with sub-pixel shifts. Scored by OCR (RapidOCR): the share
of the original's words read back ("recall") and the share of words read that are not in
the original ("wrong"). Small text is about 5 px x-height in the camera frame (713 words);
large is about 8 px (264 words, so differences there are mostly noise).

| Method | Small: recall | Small: wrong | Large: recall |
|---|---|---|---|
| Bicubic | 0.42 | 0.54 | 0.72 |
| Bicubic + sharpen | 0.44 | 0.54 | 0.82 |
| Swin2SR x2 (8 MB) | 0.30 | 0.67 | 0.88 |
| Real-ESRGAN general x4 (5 MB) | 0.16 | 0.87 | 0.79 |
| Real-ESRGAN x2 (67 MB) | 0.10 | 0.89 | 0.86 |
| Kandinsky ImageSR 2.0 x2, creativity 4 | 0.12 | 0.85 | 0.71 |
| Kandinsky ImageSR 2.0 x2, creativity 0 | 0.11 | 0.86 | 0.67 |
| Stack 5 frames + sharpen | 0.72 | 0.33 | 0.79 |
| Stack 20 frames + sharpen | 0.80 | 0.23 | 0.77 |

FlashVSR v1.1 (ONNX INT8 port, x4, needs at least 21 frames) was scored on a smaller
central crop of the small-text clips (144 words), so compare within this table only:

| Method | Recall | Wrong |
|---|---|---|
| Bicubic | 0.24 | 0.74 |
| FlashVSR, first frame | 0.22 | 0.75 |
| FlashVSR, middle frame | 0.22 | 0.72 |
| Kandinsky x2 | 0.06 | 0.92 |
| Real-ESRGAN x2 | 0.06 | 0.94 |
| Stack 20 frames + sharpen | 0.52 | 0.50 |

- The learned upscalers raise pixel similarity on small text while making it less
  readable: they draw sharp, plausible, wrong letters. FlashVSR's letters also change
  from frame to frame.
- Stacking needs motion. With frames that do not shift at all, the 20-frame stack reaches
  only 0.54 recall on small text. The gain is from sub-pixel shifts between frames.
- The stacking test is an upper bound: pure translation, static content, JPEG rather than
  video compression.
- Cost on this machine: stacking is a few warps per frame; Swin2SR 2.1 s and Real-ESRGAN
  0.4 to 1.1 s per 384 x 384 tile on CPU; Kandinsky about 35 s per 384 x 384 image on the
  iGPU (14.3 GiB); FlashVSR 10 to 15 s per 768 x 768 output frame on CPU.
- Not tried: a model trained on text.
