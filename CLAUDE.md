# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

**Squigl**: a Rust workspace built around using an Android phone as a document camera
and magnifier with live handwriting OCR (`crates/squigl-desktop`, the Tauri app, binary
`squigl` -- this is "the product"; the egui window it replaced went in December 2026,
with `squigl-math`, its Typst typesetting).
It also exposes the phone as a plain V4L2 (`/dev/videoN`) webcam (`crates/squigl-cli`,
a headless CLI) and provides the shared pipeline both are built on (`crates/squigl-core`,
formerly `phone-cam4linux` -- it's the plumbing: the accessory link, H.264 decode, pixel
conversion). `docs/roadmap.md` is the phased plan the workspace is being
restructured by; the restructure decided on 2026-12-06 (one GUI, the phone over USB
accessory mode with a companion app in place of ADB and WebRTC -- both gone since --,
lectern's rectified view folded in) is in its spike S9 findings. The phone's side
(camera, encoder) is squigl's own app, `android/`.

## Commands

```
cargo build --release
cargo build --release --features ffmpeg   # + system libavcodec decoder (needs full FFmpeg headers)
cargo test                             # unit tests (the default members: all but squigl-desktop and squigl-speech, which need system headers/web UI built first)
cargo test -p squigl-core accessory::wire::tests::the_layout_is_what_the_app_writes   # single test
(cd android && ./gradlew testDebugUnitTest lintDebug assembleDebug)   # the phone's app (JDK 21, Android SDK 36)
cargo test -p squigl-models --release glmocr_handwriting -- --ignored --nocapture   # GLM-OCR vs recorded readings; run after an ort bump
cargo test -p squigl-models --release geometry -- --include-ignored --nocapture   # the page geometry model on an off-axis frame (downloads 137 MB unless found)
cargo run --release -p squigl-models --example rectify -- FRAME... OUT.png   # square a still up (lectern's command)
cargo clippy --all-targets [--features ffmpeg]
cargo fmt --all -- --check             # CI enforces this and clippy -D warnings, both feature sets
(cd crates/squigl-desktop/ui && npm ci && npm run check && npm test && npm run build)   # the app's web UI, first
cargo build --release -p squigl-desktop [--features ffmpeg]   # the app, target/release/squigl (needs WebKitGTK 4.1 and libspeechd-dev headers on Linux)
cargo build --release -p squigl-desktop --no-default-features --features custom-protocol   # without the built-in ONNX models (no ort download) and reading aloud
cargo test -p squigl-speech --features kokoro [--release -- --ignored --nocapture listen]   # reading aloud; `listen` says a sentence and its maths (Kokoro if in $SQUIGL_MODEL_DIR/kokoro)
SQUIGL_MODEL_DIR=... cargo test -p squigl-misaki --release -- --include-ignored   # the Misaki port against Python Misaki's readings (needs the Kokoro download's misaki*/ files)
cargo build --release -p squigl-core --example synth_recording && node --test crates/squigl-desktop/e2e/app.test.mjs
    # the app end to end through tauri-driver (needs tauri-driver, and WebKitWebDriver / msedgedriver;
    # NATIVE_DRIVER=path if not on PATH); CI runs it on Linux under Xvfb and on Windows
# Windows: the Visual Studio 2026 C++ Build Tools -- with 2022's, the prebuilt ONNX Runtime fails to link (__std_rotate)
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --lib   # CI enforces this too (libraries only: the binaries' docs are --help text)
```

`squigl --test-pattern --dev-snapshot-after 8 --dev-snapshot-path /tmp/gui.png` writes
the canvas as a PNG and quits (`--dev-keys` presses keys first; see the hidden flags
under `squigl-desktop` below). Locally the end-to-end suite needs the desktop awake: with
the screen blanked WebKitGTK stops drawing and a WebDriver drag hangs (CI runs it
under Xvfb).

Run against a phone (the app installed, Android 11+; see "The accessory link"):
```
./target/release/squigl-cli --list-sizes
./target/release/squigl-cli --facing back --resolution max --bitrate 30 --device /dev/video10
./target/release/squigl-cli --usb-selftest
```

Testing tips (no `ffmpeg` CLI needed): grab a frame from the loopback with
`gst-launch-1.0 -q v4l2src device=/dev/video10 num-buffers=1 ! videoconvert ! jpegenc ! filesink location=f.jpg`;
`RUST_LOG=debug` prints the link's messages.

Exercise the whole V4L2 sink path with **no phone attached**:
```
./target/release/squigl-cli --test-pattern --device /dev/video10
```

Record the phone once, then run anything against the recording with **no phone**
(`--record` keeps the first connection; ~500 KB/s at `--bitrate 4`):
```
./target/release/squigl-cli --resolution 1920x1080 --bitrate 4 --record desk.sqrec   # Ctrl-C to stop
./target/release/squigl-cli --replay desk.sqrec --device /dev/video10                 # loops
./target/release/squigl --replay desk.sqrec --dev-keys "b" --dev-snapshot-after 20 --dev-snapshot-path /tmp/gui.png
```

## Releases

`.github/workflows/release.yml` runs on a `v*` tag (or by hand, Actions > Release >
Run workflow, which builds everything but the models archive as artifacts and
publishes nothing): three jobs and a `publish` that gathers them with
`SHA256SUMS.txt`. `linux` (ubuntu-24.04: the prebuilt ONNX Runtime needs glibc 2.38)
builds the web UI, the app and the CLI, the archive (with the dereferenced
`libwebgpu_dawn.so`, docs and `contrib/`), then the deb and rpm with Tauri's bundler
(`tauri bundle --config bundle/linux.conf.json`, the CLI from the UI's dev
dependencies; the config is an overlay in `crates/squigl-desktop/bundle/`, not
`tauri.conf.json`, so a plain `cargo build` needs none of the staged files) --
`squigl` and `squigl-cli` in `/usr/bin`, the dawn library in `/usr/lib/squigl/` (the
second rpath `build.rs` sets), `contrib/70-squigl.rules` in `/usr/lib/udev/rules.d/`
with a udev reload -- and the models archive with squigl-models' `fetch_models`
example (so it carries the in-binary checksums). `windows` builds the NSIS installer
(`bundle/windows.conf.json`, per machine): the app, `squigl-cli.exe`,
`webgpu_dawn.dll` and `dxcompiler.dll`, and `driver/` -- `squigl-accessory.inf`
(WinUSB for `18d1:2d00`/`2d01`/`2d04`/`2d05`) and `driver.ps1`, which
`bundle/windows/hooks.nsh` runs after install and before uninstall (through
`Sysnative`: the installer is 32-bit and pnputil is not): it makes a code-signing
certificate on the machine, trusts it there, signs the catalog, adds the package
with pnputil and deletes the private key; its log is
`%ProgramData%\Squigl\driver.log`. The job installs and uninstalls it on the runner.
`android` builds the APK, signed when the repository has the secrets
`ANDROID_KEYSTORE_BASE64`/`_PASSWORD`/`ANDROID_KEY_ALIAS`/`ANDROID_KEY_PASSWORD`
(`SQUIGL_KEYSTORE*` to Gradle), a debug one otherwise. The bundler marks the binary
it packages, so the archive is made first. `models.rs` still looks beside `$APPIMAGE`
(the AppImage went with egui). Cut one with
`git tag vX.Y.Z && git push --tags` after bumping `[workspace.package].version`.
`LICENSE` is Apache-2.0 and `NOTICE` lists third-party terms -- keep it current when a
component is added (a model, a runtime, ported code).

## Architecture

The pipeline, in data-flow order (1-5 in `crates/squigl-core/src/`, which has no
Linux-specific code; 6 in `crates/squigl-v4l2/src/`):

1. **`accessory/`** -- the phone on USB and the session with its app (see "The
   accessory link" below): `AccessorySession::connect_usb`, `start(Start, stop)`,
   then `run(sink, stop)`, the blocking decode→sink loop (stop flag checked per
   packet; `packet::STALL_TIMEOUT` of silence → `Error::StreamStalled`; a restart at
   another size → `Error::StreamResized`).
2. **`packet.rs`** -- `FramePacket` (an Annex-B access unit, or parameter sets),
   `CodecMeta`, `Facing`: what every source and a recording are made of.
3. **`decode.rs`** — Annex-B → I420 via `openh264` (statically linked via `source`
   feature) or, with the `ffmpeg` feature, system libavcodec (`Backend::Ffmpeg`).
4. **`convert.rs`** — I420 → packed YUYV422 (V4L2) and → RGBA8 (whole, cropped region, or
   decimated for a preview) for on-screen display.
5. **`sink.rs`** — the `FrameSink` trait `run()` feeds (implemented by `V4l2Sink` and by any
   `FnMut(&YuvFrame) -> Result<()>` closure, which is how a GUI gets frames).
6. **`squigl-v4l2`** — the Linux-only crate (empty on other targets): `V4l2Sink`, the
   `v4l` crate's mmap output stream to `/dev/videoN`, and `loopback.rs`, which
   auto-loads `v4l2loopback` via `pkexec modprobe` if the device node is missing. The
   GUI depends on it only on Linux (`--device` is cfg'd out elsewhere).

**`replay.rs`** records a session (`AccessorySession::record_to`, a tee of the packets
`run` reads) and plays it back (`Replay::run`, same shape as a session's `run`,
paced by the recorded pts, optionally looping). The format is squigl's own (`SQGLREC1`
magic, size, then pts/flags/length/Annex-B per packet), not the link's, so recordings
made over ADB still play. The engine's stream worker plays one in place of the
phone when `StreamConfig::source` is `SourceSpec::Replay` (`squigl --replay FILE`). Its
tests encode synthetic recordings with openh264, so no binary fixture is checked in.
**`test_pattern.rs`** is the third no-phone source (colour bars, `TestPattern::run`), and
`convert::rgba_to_i420` turns a still image into a frame.

`crates/squigl-cli` is a clap CLI over this library (`linux.rs`; on other OSes
`main.rs` has only `--list-sizes` and `--usb-selftest`, so the workspace builds
everywhere and the link can be checked on Windows); it owns the policy bits:
Ctrl-C/SIGTERM handling, the reconnect-with-backoff loop (keeping the V4L2 sink open
across sessions; a Stop on the phone ends it), `--list-sizes`, `--camera`,
`--resolution max` and the self-test (`usb.rs`). `contrib/` has boot-time loopback
config, the udev rule and a systemd user unit.

`crates/squigl-rectify` is the geometry of squaring a page up (see "The squared-up
view" below). `crates/squigl-engine` is the app's UI-independent half -- no UI toolkit and no ONNX
Runtime (`cargo tree -p squigl-engine` must show none: the built-in models implement
its traits from outside, so another front end could sit on it).
`engine.rs` is its API: `Engine::new(config, stream, EngineDeps { backends, detector },
EngineOptions { eager_models, config_file }, waker)`; `handle(Command)` (serde-tagged:
freeze/live, rotation, source, facing/zoom/torch/reconnect, `SetConfig` -- which
keeps unchanged backends, rebuilds the detector on a `[layout]` change and saves --
and `PrepareModel`/`CancelModelDownload`); `pump(now)` returns the `Event`s since the
last call: every versioned slice in `EngineState` (stream, capture, blocks, reading,
models, config) whose version moved since it was last sent (commands refresh slices
too, so `pump` tracks sent versions, not "changed this time"), `Frame { seq }`, and
`Notice`s, plus `ResultAppended`/`ResultsCleared`/`HistoryAppended` (the lists are
too long to resend as slices). `engine/reads.rs` is reading
(roadmap Phase 7): the selection (`SetSelection`, a hand edit, drops a block's
quad and role; `MoveCorner` keeps a quad's other corners), block mode
(`SetBlockMode`; `pump` re-runs the detector whenever the shown frame is new,
throttled to `LIVE_DETECT_INTERVAL` live, not while a read holds the GPU; a fresh
detection hands the selection to the new block with the highest IoU,
`follow_selection`), erasures (`SetErasures`, the whole list: the front end paints,
erasing a live picture captures it, they go with their capture; `render::erased_frame`
paints them into a copy of the capture once per change -- only the pixels a stroke
covers differ -- which `render_planes` and `displayed_pixel` show in its place, so the
picture is what a read sees), reads (`Read`,
`ReadAll` -- captures, waits for the capture's own detection, then a snapshot queue
one read at a time --, `SecondOpinion`, `CancelRead`) on threads that call the
waker, results (kept per capture and scope; `results_generation` changes when the
list empties) and the session's `History`. A read refused with "try again shortly"
(a lost GPU, the model reloading on the CPU) is sent again once the backend is ready,
up to `RELOAD_RETRIES`. Its tests drive it with a scripted fake reader and
detector, gated where a test needs something held. `render_planes`
answers a `view::ViewRequest` (from `view::Viewport::request`: the visible region and
the largest step keeping >= 1 sent pixel per device pixel) with raw planes
(`convert::i420_region_planes`, unrotated, chroma sampled where
`i420_region_to_rgba` would) and a `PlaneHeader`; `display.rs` turns `[display]`
into a 256-entry `Lut` (`Tone` per RGB channel, or `Luma` from the limited-range Y
byte to an ink-to-paper colour) with contrast/brightness/gamma/threshold baked in;
`model.rs`: `ModelPhase` (tagged, `describe()` for people), `ModelContext { eager,
notify }` the factories get, and `PhaseCell`, which coalesces notifications (every
change of kind, download progress per whole per cent or 250 ms); `config.rs`: the
`gui.toml` `Config` (moved from `transcribe.rs`; `[display]` and `[magnifier]` are
new, `every_section_round_trips` guards against one front end dropping another's
fields);
`stream.rs`: worker thread with the reconnect loop, publishing the latest `YuvFrame`
from the `SourceSpec` in `StreamConfig::source` -- `Usb` (the phone, per the
config's `options`, a `PhoneOptions`, and `resolution`, which are kept while another
source is in use), `Replay`, `Image` (EXIF-oriented, trimmed to even size, published
once) or `TestPattern`; `Shared::capabilities()` says which camera controls exist
(the phone's camera as its app listed it: zoom, torch, and "facing" when there is
another camera to switch to; `set_zoom` is a no-op without), zoom is any ratio in
range, sent at once (`step_zoom` multiplies by `ZOOM_STEP`), and `Shared::use_source`
switches through a restart;
`geometry.rs`: `Crop` and `Selection` in *view* (rotated) coordinates, mapped back to
the source frame by `Crop::to_source`, and `zoom_to_view`; `render.rs`:
`render_region`, and `render_selection`, which paints erasures before rectifying and
enhancing, so reads, saves and both views agree, while live block detection stays
raw; `erase.rs`: the fill -- everything within the radius of the path, one flat
colour per stroke from the 75th-percentile-bright pixel of a ring around it, no
inpainting; `transcribe.rs`: the `Transcriber` trait, the OpenAI-compatible and
halo-workbench `/hint/read` backends (`BackendConfig::build` builds only these; the
front end's `BackendFactory` adds the built-in model), and the backend entries of
the config (`LocalDevice` lives here so every build reads the same file) -- the
default prompts are verbatim from halo-workbench's `handwriting.py` and travel with
each read (`Transcriber::read` takes the prompt; the hint API ignores it),
readings are grouped and counted, never merged; `layout.rs`: the `BlockDetector`
trait, `Block`/`Quad` in view space, `Role` (the 25 classes folded into
text/formula/figure/other -- colour and prompt follow it, `Mode::Formula` for a
formula block) and the perspective `rectify` (imageproc) a
non-rectangular block goes through before it is shown or read; `history.rs`: every
finished read of the session (`Engine::history`, appended alongside the results,
so the last N history entries are the N results -- "copy all" relies on that),
Markdown export by capture;
`speech.rs`: the `Voice` trait (say an utterance by id, stop, `ended`, the
system's voices, `configure` voice and rate, `maths` -- MathML in words) and
`utterances`, a reading as sentences to say (split after `.`/`!`/`?` and a space,
at line breaks and around display maths; maths in words by the voice, from
`math::speakable`, else its source); `engine/aloud.rs` is reading aloud on it
(`Speak { result }`, `ReadAloud` -- block mode on, a "read all", each block said
as it lands --, `PauseSpeaking`/`ResumeSpeaking` -- the sentence again, no voice
pauses mid-word everywhere --, `StopSpeaking`, `SkipSpeech`, `[speech].speak_new`)
with the `SpeechSlice` (voices, what is being said: result and sentence in UTF-16
units, paused, following); each `ReadResult` carries its `selection`, which is how
a front end shows the block being said; `math.rs`: a reading as text and maths `Part`s (split at `$`, `$$`,
`\(`, `\[`; offsets in UTF-16 units, a web page's),
the maths as MathML Core by `math-core` (spike S7's choice, `spikes/s7-mathml`): an
unknown command is retried as `\operatorname{…}`, maths that still fails stays
source text, `for_webkit` moves an `<mo>` script base's spacing (`\log_2`) outside
the script element where WebKit wants it, and `speakable` is the MathML MathCAT
reads best (no variation selectors, the vector arrow as U+2192, no separator after
`cases`); `paths.rs`: the config, cache and pictures directories per OS via the
`directories` crate (the `~/.config/squigl`, `~/.cache/squigl` paths below are the
Linux ones, unchanged -- `linux_paths_are_unchanged` holds that).

`crates/squigl-desktop` is the app, a Tauri 2 window (binary `squigl`; roadmap Phase
4 on; a workspace member but not a default one, since Tauri embeds the built web UI
at compile time). Its options are few -- `--device` (Linux: the engine's V4L2 tee),
`--open`, `--replay` -- the rest is in the window. `host.rs`: one thread owns the `Engine` and serves
everything through one channel -- `dispatch`ed commands, `subscribe`d event
channels (every slice on subscribing; the stream slice held to 4 Hz), plane
requests, the display table, `Stop` on exit; `transport.rs`: the frame WebSocket
(spike S1's choice) on `127.0.0.1:0`, refusing any handshake without this launch's
128-bit `?token=` or an `Origin` from the app's own webview; the page sends a
`FrameRequest` (its `view::Viewport`, which frame, which planes) and gets `u32`
header length + JSON `FrameHeader` (the `PlaneHeader`, the view-space region, the
view size and the viewport's `Placement`) + Y, U, V. The web UI (`ui/`, Svelte 5 +
TypeScript, Vite, vitest; Node 22 in CI) pulls a frame whenever something changed
(a `Frame` event while live, the capture, the config, the viewport) with at most one
request in flight, and draws it with WebGL2 (`lib/renderer.ts`: R8 planes, the
convert.rs BT.601 coefficients, rotation as corner texture coordinates, the
`display::lut` table as a 256x1 texture). `lib/engine.ts` mirrors the engine's serde
types by hand -- keep it in step. The `custom-protocol` feature (default) serves the
embedded UI; without it the window loads Vite's dev server (`npm run dev`).
The window: the toolbar (freeze, rotate, magnification, colours, Open image…, Use
phone, Settings, full screen), a reading-line overlay, and `Settings.svelte`, a
native `<dialog>` (colour mode, ink/paper colours, contrast/brightness/mid-tones and a
two-colour cut-off -- sliders send `PreviewConfig` while dragged and `SetConfig` when
let go, so one drag is one save --, smoothing, reading line, start magnification,
the UI theme, and the keyboard). Themes are CSS custom properties on
`:root[data-theme]` from `[desktop].theme`; shortcuts (`lib/shortcuts.ts`) are the
default keys plus the `[desktop].shortcuts` overrides, with character keys dropped
when `single_key_shortcuts` is off (WCAG 2.1.4); a key moved to one action leaves the
one it had. Images open from the file input, paste (`open_image`: the bytes go to
the cache's `opened/`, only the newest kept) and Tauri's drag-and-drop (paths, so a
`.sqrec` plays). `lib/renderer2d.ts` is the Canvas2D fallback when WebGL2 is
missing at start (the same conversion and table on the CPU; it matched WebGL2 to
under 0.1/255 on average in a side-by-side snapshot); a lost WebGL context is
restored, not swapped (a canvas that gave a WebGL context cannot give a 2D one).
When the stream waits on a `stream::Problem` (worked out by `stream::classify` from
the error chain: core's USB errors, what the app refused with, a missing file),
`Connection.svelte` shows `lib/guidance.ts`'s plain-language steps for it (per
platform: the udev rule on Linux, USB debugging and the driver on Windows) with Try
now / Open an image instead / Hide, and takes focus when the problem changes.
Hidden flags `--dev-keys "r + m"`, `--dev-snapshot-after SECS --dev-snapshot-path
FILE` (the canvas as PNG, then quit), `--dev-stats` (frames drawn per second and the
request-to-drawn times, to the log), `--dev-canvas2d`, `--dev-config FILE` (start from
the defaults, save there), `--dev-text-scale F`, `--dev-window-size WxH`,
`--dev-fake-usb` (the phone played by core's `FakePhone`, a back camera with zoom
and a torch and a front one with neither; `dev_usb_phone` reads what it was asked:
the e2e test of the camera controls and the picker) and `--dev-probe` (`window.squiglProbe`:
the last frame's header, and drawn pixels beside `Engine::displayed_pixel`, the
engine's reference -- what `e2e/app.test.mjs` checks each display mode with) drive it
from a script; page errors and warnings go to the app's log (target `page`). The page
keeps up to two frame requests in flight (`frames.ts`'s `MAX_IN_FLIGHT`): with one,
the socket idled while WebKitGTK took in a reply. Windows' Text size setting zooms the
webview (`os_text_scale`); WebKitGTK follows GNOME's by itself. `SQUIGL_LOG_FILE=FILE`
sends the app's log (and panics) to a file -- a Windows release build has no console --
and on Windows an unknown argument is logged and skipped (msedgedriver passes Chromium's).
The main window is built in `setup` (`"create": false` in `tauri.conf.json`) so that,
on Windows, `WEBVIEW2_USER_DATA_FOLDER`/`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` (how
msedgedriver passes its DevTools port and folder) are applied over wry's own.
The camera's own zoom (a slider, 0-100 over the log of the range, `lib/camera.ts`, so
its ends are exact and an arrow key is a visible step; `[`/`]` move 4 grid steps) and
torch (`t`) appear in the toolbar when the stream slice's capabilities have them, and
the Camera picker when the phone lists more than one (`cameraLabels`).
After changing the UI, `npm run build` before `cargo build`: the binary embeds `ui/dist`.
Reading (roadmap Phase 8): the app is built with the built-in models
(`local-model`, default; `engine_deps` in `main.rs`, prepared only on
`PrepareModel`, so a download needs the person's yes). `Overlay.svelte` is an SVG over
the canvas that draws the blocks (outlined by kind in colour *and* dash pattern) and the
selection with corner handles, placed by the shown frame header's `placement`
(`lib/selection.ts`: view px -> canvas = (p - origin) * scale / dpr), and turns drags
into `SetSelection` / `MoveCorner` and clicks into `SelectBlock`. `Reading.svelte` is
the pane (`p`): backend choice, the download/ready prompt for the reader and -- once
Blocks was asked for -- the block finder, Read (Enter) / Read all (`a`) / Second
opinion (`o`) / Stop, and the results (kept by the page from `ResultAppended` /
`ResultsCleared`) as large text, unsure tokens underlined dotted (wavering) or wavy
(hesitant) as well as tinted (`lib/reading.ts`'s `spans`, only when the tokens rebuild
the text). Maths shows as MathML: the `math_parts` command is the engine's `math::parts`,
`lib/math.ts`'s `runs` lays the marks over it (a formula marked as a whole, by its least
sure token, with a dotted or dashed line under it) and `sanitize`
rebuilds the MathML from MathML elements and presentation attributes alone before it
goes into the page -- it comes from a model. `b` toggles blocks, `n`/`N` step through them, Escape clears the box (or first leaves
the brush or the readings-only view). The erase brush (`e`; its size in CSS pixels in
the pane) paints a stroke per drag; `x` erases the box (`lib/erase.ts`'s
`coverStrokes`: rows across the outline, spilling over by a fifth of a row at most --
with `n`/`N`, the keyboard's way to erase); `u` undoes a step (a box is many strokes,
so the page keeps where each step began). The pane also has the reading text size
(A−/A+, and Settings; `[ui].reading_size`), the session's history
(`HistoryAppended`, newest first, kept across Clear), and Readings only (`Shift+F`:
the toolbar hidden, the picture laid out but invisible so its canvas keeps a size,
the window full screen until it is left).
`--dev-backend URL` reads with one OpenAI-compatible server instead of the configured
backends (the e2e test runs a fake one that answers with the image's size).
Reading aloud (`squigl-speech`, the `speech` feature, default): `Voices` is the
engine's `Voice`, routing to Kokoro (`KokoroVoice`, the `kokoro` feature, which the
desktop's `local-model` turns on) once its model is ready and chosen -- `[speech].voice`
`None` or `kokoro:<id>` -- else the system's (`SystemVoice`: `tts`, speech-dispatcher /
WinRT / AVSpeechSynthesizer, on its own thread, an utterance's end noticed there -- the
end callback as a nudge, `is_speaking` as the truth -- and passed on through the
waker; only its English voices are listed, speech-dispatcher has 13,000); `Maths` is
MathCAT (ClearSpeak, rules zipped in) on its own thread (its state is per thread), for
either voice. `KokoroVoice` makes each sentence with squigl-models' `KokoroService` on
its thread (the next one while this plays: the engine's `Voice::prepare`), resamples
24 kHz to the output's rate (windowed sinc) and plays through cpal -- so it pauses
mid-word (`Voice::pause`/`resume`; the system voice says the sentence again). Not a
default member: on Linux it needs `libspeechd-dev` (and libclang) and, for Kokoro,
`libasound2-dev`. The voices are their own slice (`VoicesSlice`, sent once); a
voice's downloadable model (`Voice::model`) is listed with the reading models
(`ModelKind::Voice`) and the pane offers it ("a natural voice"), downloaded only on
the person's yes. The pane has Read aloud (`s`), Read the page
aloud (`A`), Pause/Go on (`.`), Stop (`S`), Previous/Next (`<`/`>`) and a per-reading
Read aloud; the sentence being said is boxed in the text (`runs`' `current`), its
reading edged and its block outlined on the picture; Settings has voice, speed and
"read each new reading aloud". `--dev-fake-voice` reads aloud with a voice that says
nothing, 0.4 s an utterance, and keeps what it was given (`dev_spoken`).
WebKitWebDriver's pointer lands off where it is aimed (about 100 px high, under
Xvfb): its click misses buttons on the toolbar's second row, so e2e tests focus and
press Enter instead, and a drag test reads back where its stroke went
(`squiglProbe.erasures`).
Toolbar icons are Lucide's (`@lucide/svelte`, ISC, in NOTICE), drawn in `currentColor`
so they follow the theme. In a small window (`max-width: 48rem` or `max-height: 28rem`:
a small screen or large text) the toolbar goes compact -- icons alone, no key hints --
with the labels visually hidden, not removed, so names stay whole. `<select>` and the
range slider are `appearance: none` and draw themselves (the track `--edge`, the thumb
`--text`): WebKitGTK paints native ones in GTK's colours (a white-on-light-grey select)
while reporting the CSS ones, which fooled the contrast test. Under WebKitGTK's page
zoom (`--dev-text-scale`) the icons' strokes render thick; GNOME's text scale arrives
as the device pixel ratio instead, so real use is unaffected. Without `nasm` on
PATH, `openh264-sys2` quietly builds without its assembly (~40% slower decoding). `ResizeObserver` alone does not size the canvas: WebKitGTK skips it
for a window that is not being drawn.

The toolbar's Save picture (`w`) is the engine's `Save` into the pictures folder;
Settings also edits the reading models (`lib/backends.ts`), the prompts
(`default_prompts` for "reset"), the block finder and the unsure-word thresholds; the
Reading pane's "What will be read" (`WhatIsRead.svelte`, `lib/crop.ts`) shows the box
as `render_selection` makes it (the `selection_image` command: header + RGBA, at most
1920 on its longer side) with the `[enhance]` controls live. What egui had and the app
does not, by decision: detachable panes, painting erasures on the crop, and the
phone's size, bitrate and decoder options.

`crates/squigl-misaki`: Misaki's English G2P (hexgrad/misaki `en.py` at fba1236,
Apache-2.0) ported -- `lexicon.rs` function for function (gold/silver dictionaries,
stress, special cases, -s/-ed/-ing, numbers with `numbers.rs` as num2words writes
them), `lib.rs` the token pipeline (subtokenize, retokenize, context, stress
resolution), `tag.rs` a tokenizer and part-of-speech guesser in place of spaCy
(function words from a list, the rest from their neighbours: 98.6% of words as
Python Misaki has them on `testdata/reference.tsv`, the rest mostly spaCy's own
slips), `fallback.rs` Misaki's BART fallback for other words in plain Rust from
its safetensors (greedy, transformers' 20-token cap; exact on `testdata/fallback.tsv`).
American English only. `crates/squigl-models` (the GUI's
`local-model` feature): the built-in models --
`glmocr.rs` drives the onnx-community three-graph GLM-OCR export through `ort`
(vision encoder, embeddings, merged decoder with an explicit KV cache and the
undocumented scalar `num_logits_to_keep` input; preprocessing and MRoPE position ids
ported from oar-ocr-vl's Candle implementation), `layout.rs` is PP-DocLayoutV3
(official ONNX export: 800x800 stretched input, `[N,7]` boxes with a reading-order
column plus `[N,200,200]` instance masks; mask → largest contour → approxPolyDP →
min-area rect gives the quad, as PaddleX does; `suppress_overlaps` is the
cross-class NMS PaddleX also runs, since the model reports the same lines twice at
times), `models.rs` finds or downloads
each model's files (pinned HF revision + sha256 manifest; `$SQUIGL_MODEL_DIR/<name>/`,
`models/<name>/` beside `$APPIMAGE`, exe-adjacent `models/<name>/`, then
`~/.cache/squigl/models/<name>/`; a download goes to `$SQUIGL_MODEL_DIR` when set, else
the cache; `SQUIGL_TEST_DEVICES=cpu` limits the `glmocr` tests to the CPU, as CI's
manual `models` job runs them on all three OSes), and
`kokoro.rs` is Kokoro-82M (onnx-community fp16 export, `models::KOKORO`, which also
fetches Misaki's dictionaries from GitHub and its fallback -- a `ModelFile` may name
its own `url`; `HF_TOKEN` goes only to huggingface.co): phonemes by squigl-misaki
(symbols said first: Misaki reads `=` as "x"), cut at MathCAT's pauses under Kokoro's
510, run on the CPU outside `RUNTIME` (spike S8: safe beside GLM-OCR on WebGPU); not in
`models::ALL`, which the `fetch_models` example takes. `lifecycle.rs` is the models' life (`Lifecycle<T>`: idle, preparing on a thread --
`ModelSpec::ensure` then the loader --, ready or failed, with the phase in a
`PhaseCell` and a cancel flag the download checks per file and per chunk; eager or
on `prepare()`, per the `ModelContext`), and
`lib.rs` holds the one process-wide `ort` environment (`ort` refuses a second)
and wraps GLM-OCR as a `Transcriber` (`phase`/`prepare`/`cancel_prepare` from the
lifecycle), plus `RUNTIME`, the
one lock every session load and run takes: the WebGPU EP segfaults on concurrent
`run` across sessions (microsoft/onnxruntime#32561, open) -- keep it until the
pinned runtime has the fix; and `GPU_LOST`, set by `note_gpu_loss` when a run fails
with a lost device (with IO binding the loss surfaces as an ORT error, not a
segfault), after which `attempts()` yields the CPU only (as it does for `auto` when
`gpu_present()` -- wgpu's adapter list on D3D12/Metal/Vulkan, asked once -- finds only
software rasterisers: WebGPU on WARP or llvmpipe read a crop ~10x slower than ONNX
Runtime's CPU kernels) and both services drop their
model and reload (`Lifecycle::reload`, phase `Reloading`). `ort` is pinned to a git commit (v2.0.0-rc.15) because the published rc.13 has a different
API and its prebuilt binaries are gone from pyke's CDN (the pin carries ONNX Runtime 1.31.0; after moving it, run `glmocr_handwriting`, which
reads `crates/squigl-models/testdata/handwriting/` on WebGPU and CPU against the readings
recorded there -- a near-tie can flip on a kernel change, so re-record with
`SQUIGL_BLESS=1` only after looking at the diff); its `download-binaries` fetches pyke's prebuilt ONNX Runtime at build time, and
the WebGPU provider is a separate `libwebgpu_dawn.so` that lands next to the binary
(as a symlink into `~/.cache/dfbin` -- copy the real file into a release tarball),
found via the `$ORIGIN` rpath from `build.rs`. Without `local-model` the app builds
without any of this. `XDG_CONFIG_HOME` (or `--dev-config FILE`) points it at a scratch
settings file.

### The squared-up view (lectern's rectified view)

`docs/rectified-view.md` is the description, `docs/rectify-findings.md` what lectern
measured. `crates/squigl-rectify` (no dependencies; lectern's `lectern-geometry`):
`WarpParams` (the model's roll, quarter-turn confidence, shear, kx, ky),
`rectifying_homography` and `plan`/`Gate`/`Correction` (ports of PaddleX's
`page_rectify.py`, pinned to its numbers by the tests), `Calibration` (the median of a
run of estimates), `fit_output`, `warp_rgb8`, `warp_i420` (bilinear per plane, the
chroma homography conjugated for its half-size grid, rows over up to eight scoped
threads) and `Homography::from_points`. The engine's `rectify.rs`: the
`GeometryEstimator` trait (in `EngineDeps::geometry`) and the `Rectifier` that
`stream::Shared` owns -- `deliver` keeps the raw frame and publishes
`Rectifier::apply(raw, still)` of it, so `latest`, a capture, the blocks, a read and
`displayed_pixel` are all of the squared-up frame and none of them knows; the V4L2
tee gets the raw one. Calibrating, `apply` offers the frame to the rectifier's own
thread (a mailbox of one) and passes it as it is; `SAMPLES` (20) estimates over
`MIN_TIME` (1 s) -- one for a still image -- lock their median, `State::resolve` plans
and fits it, and the model rests. Another frame size, `recalibrate` (another source or
camera, `Command::Recalibrate`) or turning it on start over. `generation()` moves
whenever `apply` would treat a frame differently: `Engine::follow_rectifier` then
calls `Shared::republish` (an image sends no second frame; raw and shown are swapped
under the raw frame's lock so a frame and a republish cannot overtake each other) and
drops the selection. Corners by hand (`Command::EditCorners` shows the raw picture,
`SetCorners` takes them in its view space; `corners_to_source` undoes the rotation
and reorders them so the turned view comes out upright) replace the estimate and
crop; as editing begins the rectifier guesses them with `find_bright_quad` (`find.rs`:
Otsu, the largest bright region, its hull, the tightest four-sided wrap; offered at a
fit of 0.9 or more as the slice's `suggested`, where the handles then start).
`[rectify]` has `enabled` and `gate`; `Command::SetRectify` saves it. The
model is squigl-models' `geometry.rs` (`GeometryService`, `models::PAGE_GEOMETRY`):
PaddlePaddle's official PP-DocLayoutV4 export, fed as V3 is, read at `fetch_name_5`,
on the CPU outside `RUNTIME` (lectern saw a wrong roll from WebGPU), about 180 ms an
estimate; `ModelKind::Geometry` in the models slice, prepared by the engine itself
when it is on disk and wanted, downloaded only on the person's yes. In the app:
`SquareUp.svelte` (the bar: status, download, Look again, corners), `Corners.svelte`
(four handles, pointer or arrow keys, which stop the event so the picture does not
pan), `lib/squareup.ts` (the wording, `usable`: clockwise without dents), keys `k`,
`K`, `c`; `--dev-fake-geometry` is a model that is ready at once and sees one tilt
(the e2e suite "squaring up"). `main` is a flex column now, since the bar comes and
goes, and `fetchFrame` sizes the canvas itself before asking: WebKitGTK does not run
the ResizeObserver for a window that is not being drawn.

### The accessory link (the phone over USB)

`crates/squigl-core/src/accessory/`: `wire.rs` is squigl's own protocol with its app
(kind u8, length u32 LE, payload; video binary, the rest JSON; the table is in its
module doc) -- `android/`'s `Wire.kt` is the other half and both are tested against
`crates/squigl-core/testdata/accessory/messages.txt` (`SQUIGL_BLESS=1` rewrites it;
change both sides together). A session begins with a reset (0x06: 16 bytes the app
echoes before its hello), since a link outlives a squigl: the app may be mid-message.
`usb.rs` is AOA on `nusb`: requests 51/52/53 to the phone in its everyday mode (through
the device on Linux; on Windows only through an interface WinUSB holds, which is the
ADB one, so USB debugging must be on there), the phone back as `18d1:2d00`/`2d01`,
interface 0's bulk pair as `LinkReader`/`LinkWriter`. A write that ends on a full
packet is followed by an empty one; a write nobody takes is cancelled after 1 s.
`AccessorySession::connect_usb` is the entry point: a phone already an accessory gets
2.5 s to answer, else `usb::reset_accessory` (a USB reset: Android starts the app only
when an accessory *appears*, a second handshake does nothing) and the switch again;
Windows cannot reset, hence `Error::AppNotAnswering`. `testing::FakePhone` (feature
`testing`) is the app over channels, with a second camera on request.
`android/` (Kotlin, platform APIs only, AGP 9, minSdk 30): `MainActivity` is started by
the accessory filter (`IDENTITY` in `usb.rs` must match `accessory_filter.xml`), gets
the camera allowed and starts `LinkService`, a camera foreground service: a read
thread, one worker thread for camera/encoder/answers (`CameraStream`: Camera2 into a
MediaCodec surface encoder, no B-frames, parameter sets with each key frame), and
`Sender`, the only writer -- a write blocks while the computer takes nothing, so video
is dropped to the next key frame past 8 MB queued and the camera is given back after
5 s of that. Sizes are the camera's, not filtered by the encoder's claims (the A30s
claims 1080p and encodes 4000x2250). `(cd android && ./gradlew testDebugUnitTest
lintDebug assembleDebug)`; CI's `android` job does the same.
Engine: `SourceSpec::Usb` (`stream.rs`, `run_accessory`), camera by id
(`Shared::use_camera`, `Command::UseCamera`, the slice's `cameras`/`camera`; the pick
is kept in `[phone].camera`) or
facing, zoom absolute, `Problem::{UsbNoPhone, UsbSwitch, UsbAccess, AppSilent,
StoppedOnPhone, CameraDenied}`; `StoppedOnPhone` is held until a restart or the cable
goes. `Shared::attach` (and the desktop's `--dev-fake-usb`, `dev_usb_phone`) puts a
link in the USB one's place; from then the worker touches no real USB. A new source
and its restart flag are set under the config lock, which the worker's loop takes to
clear the flag: do not split them. CLI: `--camera`,
`--usb-selftest [--attended] [--selftest-log FILE]` (the latter also off Linux;
`--usb` is accepted and means nothing now).
`contrib/70-squigl.rules` is the udev rule. Testing against the phone:
`cargo run --release -p squigl-core --example accessory_probe -- max 6`.

### Resolution ceiling

openh264 hard-codes H.264 level 5.2 (`GetLevelLimits(52)`, 36864 macroblocks) in its SPS
parser: 3840x2160 and 2992x2992 fit, 4000x3000 does not (`dsNoParamSets`, native
error 16). `decode::MAX_MACROBLOCKS` / `Backend::fits` encode this so the CLI rejects
oversized modes up front. The `ffmpeg` feature has no such limit (4000x3000 verified).

The app lists the camera's sizes unfiltered (even ones only): 4000x2250 streams.
The multiple-of-8 rule of the ADB days was scrcpy's rounding, not the camera's.

libavcodec gotchas in the ffmpeg backend: `avcodec_receive_frame` unrefs its destination
before returning EAGAIN (so drain into a scratch frame and swap), and an SPS/PPS-only
packet is "invalid data" (so it is prepended to the next packet).

## Camera controls

Zoom (Camera2 `CONTROL_ZOOM_RATIO`, any ratio in the range the app's hello lists per
camera) and torch, as messages on the link (`AccessoryControl`, usable from any
thread while `run()` blocks); the app answers each with the camera's state, so
nothing is guessed. A camera starts at 1x with the torch off: the engine brings it
to where it was left. No exposure, focus or white-balance control yet.

## Scope

The phone's camera to a window and to V4L2 (no audio yet, no display mirroring or
input control). One link: USB accessory mode with squigl's app. Cross-platform
virtual-camera sinks (Windows/macOS) are explicitly out of scope — V4L2 is Linux-only.
