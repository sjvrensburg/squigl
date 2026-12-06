# The squared-up view

A page on a desk or a screen at the front of a room is rarely seen square on. The
squared-up view works out how it lies in the picture and warps every frame so that it
comes out upright and rectangular, before anything else in squigl sees the frame: the
magnifier, a capture, the block finder and a read all work on the squared-up picture.

This was the lectern project's planned live view; lectern was folded into squigl in
December 2026. What was measured is in `docs/rectify-findings.md`.

## Using it

- **Square up** in the toolbar (`k`), or Settings. A bar under the toolbar says where
  it is: looking, squared up, left as it is, and why.
- The first time, it offers to download the model (PP-DocLayoutV4, 137 MB, from
  PaddlePaddle's repository on Hugging Face). Without it, the corners can still be set
  by hand.
- **Look again** (`K`) after the camera or the page was moved. Nothing is re-estimated
  by itself while the view is locked: a tripod or a stand does not drift, and a model
  that ran all the time would cost every frame.
- **Set the corners by hand** (`c`): the picture is shown as the camera has it with
  four handles, dragged or moved with the arrow keys (Shift for a pixel at a time).
  *Use these corners* crops to them and squares them up, whatever the model says. This
  is the remedy for a wrong or refused estimate, and the only way to crop. Where
  something bright and four-sided stands out of a darker picture -- a projected
  screen in a dim room, a page on a dark desk -- the handles start on its corners and
  the bar says they are a guess; otherwise they start just inside the picture.
- Settings has "Square up only when sure of the angle…": the gate, on by default.

## How it works

```
raw frame ──► Rectifier::apply ──► the frame shown (stream::Shared::latest)
                  │      ▲
        calibrating:     └── locked: warp_i420 by one homography
        newest frame ──► estimator thread ──► Calibration ──► plan ──► fit_output
```

- `crates/squigl-rectify` (no dependencies; lectern's `lectern-geometry`): the
  homography from the model's five numbers and the gate, both ports of PaddleX's
  `page_rectify.py`; `Calibration`, the median of a run of estimates; `fit_output`;
  the warp for RGB8 and for I420; the four-point solver.
- `squigl-engine`'s `rectify.rs`: the `Rectifier` every stream worker has. Off, it
  passes frames untouched. On, it **calibrates**: each raw frame is offered to the
  estimator thread, which keeps only the newest, and after 20 estimates over at least
  a second (one estimate for a still image) their median is **locked**. From then on
  the model rests and each frame is warped by the one homography, fitted so the output
  is no larger than the frame's longer side. A frame of another size, another camera
  or source, and *Look again* start over.
- The gate (PaddleX's defaults: confidence at least 0.9; a residual roll, shear or
  keystone of at least 2°) decides between the full correction, a quarter turn alone,
  and nothing. "Nothing" shows the frame as it is and says why; that is the direction
  to fail in, since an uncorrected frame can always be read.
- The model is `squigl-models`' `GeometryService`, implementing the engine's
  `GeometryEstimator`: PaddlePaddle's official PP-DocLayoutV4 ONNX export, its
  geometry output only, on the CPU (see the findings for why not the GPU), outside the
  runtime lock the other two models share.
- The engine (`Command::SetRectify`, `Recalibrate`, `EditCorners`, `SetCorners`; the
  `rectify` slice; `[rectify]` in `gui.toml`) shows the newest frame again whenever the
  rectifier changes what it does, so a still image follows too, and drops the
  selection, which was drawn on the picture as it was.
- The guess at the corners is `squigl_rectify::find_bright_quad`, with no model:
  Otsu's threshold on the luma averaged down to 320 pixels, the largest bright
  region, its convex hull, and the four-sided shape that wraps the hull most tightly
  (edges dropped one by one, each time the one whose neighbours meet closest). It
  reports how much of that shape the hull fills; the engine offers it at 0.9 or more.
  `cargo run --release -p squigl-models --example find_page -- IMAGE OUT.png` runs it
  on a still.
- The V4L2 copy of the stream (`--device`) stays the camera's own picture: its size
  must not change under a program reading it.

A still can be squared up without the app:
`cargo run --release -p squigl-models --example rectify -- FRAME... OUT.png`.

## What it cannot do

- **A small screen in a wide shot.** The model answers for the picture as a whole; on
  the two wide recordings lectern tried it gave nothing useful, once a false
  correction at confidence 1.00. Zoom in until the screen fills most of the picture,
  or set the corners (which is where the guess helps most: a lit screen in a dim room
  is the easy case for it).
- **The guess** needs contrast. A page on a pale desk, a whiteboard on a white wall
  or a screen showing a dark slide gives none, or a wrong one; it has been tried on
  two synthetic scenes and two stills, not in a room.
- **A confidently wrong estimate** is not detected by anything. The bar's buttons are
  the defence: *Look again*, the corners, or Square up off.
- **Keystone on a page that fills the frame** on a white surround is not recovered
  (roll and shear are); the corners are.
- **Something in front of the page while it is looking** costs a few outliers, which
  the median absorbs; a hand held there throughout does not.
- It does not crop to the page by itself, and it does not flatten a curved page.

## Not built

- Re-checking the lock for drift while it is held.
- A warp on the GPU. On the CPU a 1080p frame takes about 4 ms and a 4K one about
  16 ms on one core, which the decode thread has to spare.
- Squaring up by the guess without asking. It would need the evidence of real rooms
  that the guess does not have.
- Frame stacking and captions: the restructure's Phase 6, each behind its own spike
  (`docs/roadmap.md`).
