# Squigl

[![CI](https://github.com/sjvrensburg/squigl/actions/workflows/ci.yml/badge.svg)](https://github.com/sjvrensburg/squigl/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

Use an Android phone as a document camera and magnifier, over a USB cable:

- **`squigl`** -- the desktop app: the phone's picture magnified, in colours that suit
  your eyes, with a reading line; a box to read handwriting from, with a built-in model
  (GLM-OCR on your GPU) or any OpenAI-compatible vision endpoint; the reading shown
  large, maths typeset, and read aloud.
- **`squigl-cli`** -- a headless CLI that streams the phone's camera into a V4L2
  (`/dev/videoN`) device, so browsers, OBS and any webcam app can use it too.
- **`squigl-core`** (`crates/squigl-core`) -- the Rust library both are built on, and
  **`squigl-v4l2`** -- its Linux-only V4L2 output.

The app runs on Linux and Windows (it builds on macOS, where it has not been tried
with a phone); the CLI is Linux only (V4L2). The phone needs
Android 11 or newer and the **Squigl camera** app (`android/`).

> **In transition.** `main` is being restructured (see `docs/roadmap.md`, spike S9):
> the egui window of 0.10 is gone and the Tauri app is now `squigl`; the phone is
> reached over USB accessory mode with a companion Android app, in place of ADB and
> Wi-Fi pairing, which are gone; installers come next. Until then the last release,
> 0.10, is the one to install, and what follows describes `main` built from source.

## How it works

The phone goes into Android's accessory mode (Android Open Accessory) and its USB
link is handed to squigl's own small app on it, which drives the camera (Camera2) and
encodes H.264 (MediaCodec). No Developer options on Linux, no network, no certificate
to accept. On the computer, in Rust:

- the USB side of the link (`nusb`) and the protocol the two speak
  (`crates/squigl-core/src/accessory`),
- H.264 decoding via `openh264` (statically linked, no system FFmpeg) or,
  optionally, the system FFmpeg (`--features ffmpeg`, no frame-size ceiling),
- I420 -> YUYV422 conversion, and
- a V4L2 sink that writes frames into a `v4l2loopback` device.

Camera only: no display mirroring, audio or input control.

## Requirements

- The Squigl camera app on the phone (Android 11+), and on the computer what "The
  phone" below lists: a udev rule on Linux, USB debugging and a driver on Windows.
- For `squigl-cli` only: the `v4l2loopback` kernel module (`v4l2loopback-dkms` on
  most distros).
  If the target `/dev/videoN` is missing, `squigl-cli` creates it via `pkexec` (which
  prompts for your password each time). To avoid that permanently, create the device
  at boot instead:
  ```
  sudo contrib/install-system-config.sh    # modprobe.d + modules-load.d for /dev/video10
  ```
- Optional, for the `ffmpeg` feature: libavcodec/libavutil development headers from a
  *full* FFmpeg (on Fedora that's RPM Fusion's `ffmpeg-devel`; `ffmpeg-free` lacks the
  native `h264` decoder).
- Optional, for GPU acceleration of the app's built-in models: Vulkan drivers (e.g.
  `mesa-vulkan-drivers`, or your GPU vendor's package). Not required -- without them
  the models still work, just on the CPU (see Status/caveats).
- For the app on Linux: WebKitGTK 4.1 (`libwebkit2gtk-4.1`), and for reading aloud
  speech-dispatcher and ALSA. Windows uses WebView2 (part of Windows 11).

**On a machine you don't fully control** (a managed/corporate laptop), two things can
block the CLI's V4L2 device, and are worth checking first (the app needs neither):

- **Secure Boot** rejects an unsigned, DKMS-built `v4l2loopback.ko` on most distros.
  The package's install hook usually offers to enroll a MOK (`mokutil --import ...`,
  confirmed with a password at the next boot); if that's locked down by policy, you'll
  need IT to enroll it, install a distro that ships it pre-signed, or (if policy
  allows) disable Secure Boot.
- **No `sudo`/`pkexec`** blocks both the on-demand `pkexec` prompt and
  `install-system-config.sh`. If you don't have either, ask an admin to run
  `install-system-config.sh` once (it just drops two config files and reloads the
  module) rather than trying to work around it.

## Install

From the [releases page](https://github.com/sjvrensburg/squigl/releases) (the next
release is the first to carry these; `SHA256SUMS.txt` covers everything):

- **Debian, Ubuntu** (24.04 or newer): `sudo apt install ./squigl_<version>_amd64.deb`.
  **Fedora** (39 or newer): `sudo dnf install ./squigl-<version>-1.x86_64.rpm`. Both
  put `squigl` and `squigl-cli` in `/usr/bin` and install the udev rule that lets you
  open the phone. x86_64, glibc 2.38 or newer and a CPU with AVX2 (requirements of the
  built-in models' prebuilt ONNX Runtime).
- **Windows 10 or 11** (x64): `squigl-<version>-x64-setup.exe`. It asks for
  administrator rights because it installs the driver for the phone: a WinUSB package
  for Android's accessory mode, which Windows has none for. Windows only takes a
  signed driver package, and this one is signed on your computer during the install,
  with a certificate made for it there and then, trusted by that computer alone, whose
  private key is deleted once the package is signed (what Zadig does). Uninstalling
  removes the driver and the certificate. The installer is not code-signed, so
  SmartScreen will warn about it.
- **The phone**: `squigl-camera-<version>.apk`, opened on the phone (Android asks
  once whether to allow installing from that source).
- **Any x86_64 Linux**: `squigl-<version>-x86_64-linux.tar.gz` holds `squigl`,
  `squigl-cli`, the `libwebgpu_dawn.so` the GPU path needs (found next to the binary)
  and `contrib/`, whose `70-squigl.rules` you install yourself (see "The phone app").

The built-in models (~780 MB) are fetched when you first ask for them, into
`~/.cache/squigl/models/`; or extract `squigl-models-<version>.tar.gz` into the
directory of the binaries to have them offline (`models/` beside them).

**From source**:

```
(cd crates/squigl-desktop/ui && npm ci && npm run build)   # the app's web UI, embedded in the binary
cargo build --release -p squigl-desktop                   # the app: target/release/squigl
cargo build --release                                     # the CLI and the libraries (add --features ffmpeg)
```

needs a Rust toolchain, `nasm` (OpenH264 assembly; without it decoding is slower) and
`libclang` (bindgen for the V4L2 bindings); for the app also Node 22 and, on Linux, the
development files of WebKitGTK 4.1, libsoup 3, librsvg, libxdo, speech-dispatcher and
ALSA (`libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev librsvg2-dev
libxdo-dev libspeechd-dev libasound2-dev` on Debian and Ubuntu); on Windows the Visual
Studio 2026 C++ Build Tools. The app's first build downloads prebuilt ONNX Runtime
binaries; `cargo build --release -p squigl-desktop
--no-default-features --features custom-protocol` builds the app without the built-in
models and without reading aloud.
`cargo run --release -p squigl-models --example fetch_models -- DIR` downloads the
models into `DIR/` with checksum verification, for machines that will be offline (set
`HF_TOKEN` to a Hugging Face token if anonymous downloads are being rate-limited; the
files are public).

## Usage

### The phone app

1. Put the **Squigl camera** app on the phone: the APK of a release, or built from
   `android/` (`cd android && ./gradlew assembleDebug`, then
   `adb install app/build/outputs/apk/debug/app-debug.apk`; CI attaches that APK to
   each run as `squigl-camera-debug-apk`).
2. Linux: your user must be allowed to open a phone in accessory mode. The deb and
   the rpm see to it; from the archive or from source, once:
   `sudo cp contrib/70-squigl.rules /etc/udev/rules.d/ && sudo udevadm control --reload`.
   Windows: the installer puts the driver in, and USB debugging has to be on on the
   phone (Windows gives the phone to its file-transfer driver otherwise, and squigl
   cannot ask it to switch): Settings, About phone, tap Build number seven times,
   then Developer options, USB debugging.
3. Plug the phone in and start `squigl` (or `squigl-cli`). The first time, the phone
   asks whether to open Squigl camera for the accessory: tick **Always open** and say
   yes, and allow the camera. After that it starts by itself, screen off included.

**Stop** in the app is respected: nothing reconnects until you ask. The link has been
run on one phone so far (a Galaxy A30s on Android 13); reports from others are welcome.

### The CLI (`squigl-cli`)

```
./target/release/squigl-cli --list-sizes         # see what the phone offers
./target/release/squigl-cli --facing back --resolution max --bitrate 30 --device /dev/video10
./target/release/squigl-cli --camera 1 --zoom 2 --torch
./target/release/squigl-cli --usb-selftest       # checks the link, a PASS or FAIL line each
```

Then point any V4L2-consuming app (browser, `ffplay`, OBS, etc.) at `/dev/video10`.
`squigl-cli` keeps running until Ctrl-C: if the phone is unplugged, its app goes, or
the stream stalls, it reconnects with backoff while keeping the V4L2 device open, so
consumers don't lose the camera (`--no-reconnect` to exit instead).

Options:

- `--list-sizes` -- print each camera's sizes and exit, marking the ones the current
  decoder can't handle.
- `--facing front|back` -- which camera (default `back`); `--camera ID` picks one by
  the id `--list-sizes` shows, for a phone with several facing the same way.
- `--resolution WxH|max` -- capture size, one of the sizes from `--list-sizes`. `max`
  picks the largest the decoder takes. Defaults to 1080p or the nearest below.
- `--bitrate MBPS` -- H.264 bitrate in Mbit/s (default `30`). Higher is crisper for
  reading text/documents.
- `--fps N` -- cap the frame rate.
- `--zoom RATIO` -- the phone's own camera zoom (optical/sensor, not a crop of the
  stream), e.g. `2.5`; `--list-sizes` shows each camera's range.
- `--torch` -- keep the flash on while streaming.
- `--decoder openh264|ffmpeg` -- H.264 decoder (`ffmpeg` only with the feature; it's
  then the default).
- `--no-reconnect` -- exit on the first failure instead of retrying.

On Windows `squigl-cli` has `--list-sizes` and `--usb-selftest` only: there is no V4L2.

### Document-camera use / resolution ceiling

The bundled `openh264` decoder is hard-limited to H.264 level 5.2 frame sizes
(36864 macroblocks: 3840x2160 fits, and so does 2992x2992; 4000x3000 does not).
Build with `--features ffmpeg` to decode with the system libavcodec instead, which has
no such limit.

### The app (`squigl`)

`squigl` shows the phone's picture in a window, with no V4L2 device needed.

```
./target/release/squigl                        # the phone on USB
./target/release/squigl --device /dev/video10  # also feed the loopback device (Linux)
./target/release/squigl --open scan.jpg        # a scanned or photographed page, no phone
./target/release/squigl --replay desk.sqrec    # a recording (see below)
```

With several cameras on the phone the toolbar has a **Camera** picker, and the choice
is kept.

When no phone can be reached the window says why in plain words -- no phone, the app
not answering, the camera in use or not allowed, stopped on the phone -- with what to do about it, and
offers to open an image instead. **Open image…**, pasting a picture, or dropping a
file on the window (PNG, JPEG, TIFF or WebP; a phone photo is turned upright by its
EXIF orientation) shows that instead of the phone; dropping a `.sqrec` plays it. **Use
phone** goes back to the camera.

**Looking.** Freeze the picture (`Space`), rotate it (`R`, `Shift+R`), magnify (`+`,
`-`, `0` for the whole picture; the arrows move), and change the colours (`M`): as the
camera has it, grey, or ink and paper in two colours of your choosing -- black on
yellow, white on black -- with contrast, brightness and a hard two-colour cut-off in
**Settings** (`,`). A reading line (`L`) can be laid across the picture. When the
camera reports them, its own zoom (`[`, `]`) and torch (`T`) are in the toolbar. **Save
picture** (`W`) writes the box, or the whole picture when there is none, at the
camera's own pixels to `~/Pictures/squigl/`.

**Reading.** Open the Reading pane (`P`), drag a box on the picture -- or leave it
out for the whole page -- and **Read** (`Enter`). The pane lists every distinct answer
with how many samples gave it: several readings are shown as several readings, never
merged, and an empty answer is reported, not hidden. Words the model was unsure of are
underlined (dotted for wavering, wavy for hesitant) as well as tinted. The LaTeX the
models write for maths (`$\hat{y}_i \neq y_i$`) is shown as typeset maths. **Second
opinion** (`O`) reads the same thing again with the next model in the list and lists
it alongside. The pane shows the box as it will be read, and how it is cleaned up
first (off, automatic, or the ink alone from one colour channel) can be changed there.
Each reading can be copied; the session's readings are kept in a history and can be
saved as Markdown to `~/Pictures/squigl/`, a section per capture. `Shift+F` shows the
readings alone, full screen.

**Blocks** (`B`) keeps the built-in layout model,
[PP-DocLayoutV3](https://huggingface.co/PaddlePaddle/PP-DocLayoutV3), running over
the page as you aim: every text block, formula, figure and so on, outlined by kind in
colour and dash pattern. Click a block, or step through them with `N` and `Shift+N`,
to make it the box, then drag its corners if the model's box is not quite what you
want. A formula block is read with its own prompt, asking for LaTeX. **Read all** (`A`)
reads them one after the other, in the reading order the model predicts. On a curved
or tilted page a block is a quadrilateral, not a rectangle; it is squared up before it
is shown and read.

**Square up** (`K`) is for a page or a screen seen at an angle: it works out how it
lies in the picture (with [PP-DocLayoutV4](https://huggingface.co/PaddlePaddle/PP-DocLayoutV4),
137 MB, downloaded when you first ask) and from then on shows every frame turned and
straightened, so the magnifier, the blocks and a read all get the upright picture. It
looks once and holds what it found: **Look again** (`Shift+K`) after moving the camera
or the page. When it gets it wrong, or says it cannot tell, or you want only the page
itself, **Set the corners by hand** (`C`) puts four handles on the picture as the
camera has it -- dragged, or moved with the arrow keys -- and squares up exactly what
they enclose. It answers for the picture as a whole, so a small screen in a wide shot
needs the camera's zoom or the corners; `docs/rectified-view.md` has what it can and
cannot do.

**Erasing.** The brush (`E`) paints over what a model should not read -- a lightly
struck-out word it would otherwise read through -- with the paper around it; `X`
erases the box, `U` takes a step back. Erasing a live picture freezes it; what is
erased goes with that capture.

**Reading aloud.** **Read aloud** (`S`) says the newest reading, maths in words
(MathCAT's ClearSpeak); **Read the page aloud** (`Shift+A`) finds the blocks, reads
each and says it as it lands. `.` pauses and goes on, `Shift+S` stops, `<` and `>`
move a block back or on. The sentence being said is boxed in the text and its block
outlined on the picture. The voice is the system's, or Kokoro, a natural voice squigl
can download (about 160 MB) when you say yes.

**Models.** What reads is chosen in the pane and set up in Settings, under Reading
models (the file is `~/.config/squigl/gui.toml`, written with defaults on first run):

- the built-in model, [GLM-OCR](https://huggingface.co/zai-org/GLM-OCR) (0.9B,
  handwriting and maths) as the `onnx-community` q4f16 ONNX export, run through ONNX
  Runtime on the GPU via WebGPU, falling back to the CPU (`device = "auto" | "webgpu" |
  "cpu"`). About 1 s per crop on a Radeon 8060S, 2 s on its CPU. Greedy, so one reading
  per request;
- any OpenAI-compatible chat endpoint with image input (llama-server, Ollama, vLLM,
  OpenAI): its URL, model and API key; `samples > 1` asks several times at
  `temperature` and shows the spread;
- halo-workbench's `/hint/read`.

Settings also holds the prompts the models are sent (the defaults are the ones every
model comparison was made with), the block finder's device and score threshold (0.4:
handwriting scores lower than the printed pages it was trained on), the thresholds for
"unsure", the reading text size, the theme and every keyboard shortcut (single-key
shortcuts can be turned off).

The built-in models' files (~658 MB for GLM-OCR, 130 MB for the layout model) are not
inside the binary, and nothing is downloaded until you agree in the pane. Each is
looked for in `$SQUIGL_MODEL_DIR/<name>/`, then `models/<name>/` next to the executable
(how a release can ship them), then `~/.cache/squigl/models/<name>/`
(`glm-ocr-onnx-q4f16`, `pp-doclayoutv3-onnx`); if none has it, it is downloaded there
(or into `$SQUIGL_MODEL_DIR`, when set) from a pinned Hugging Face revision, each file
verified against a sha256 compiled into the app, with progress shown in the pane.

The app asks the phone for the largest size the decoder takes and reconnects with
backoff like the CLI.

### Running as a service

`contrib/systemd/squigl.service` is a systemd *user* unit that keeps the camera exposed
whenever the phone is plugged in (see the comments in the file for install steps). It
relies on the boot-time device from `contrib/install-system-config.sh` and on `squigl-cli`
being installed (`cargo install --path crates/squigl-cli [--features ffmpeg]`).

### Testing the V4L2 sink without a phone

```
./target/release/squigl-cli --test-pattern --device /dev/video10
```

Writes a synthetic cycling color-bar pattern instead of a real camera stream --
exercises the loopback/format-negotiation/write path independently of the phone.

### Recording the phone and playing it back

```
./target/release/squigl-cli --resolution 1920x1080 --bitrate 4 --record desk.sqrec
./target/release/squigl-cli --replay desk.sqrec --device /dev/video10
./target/release/squigl --replay desk.sqrec
```

`--record` saves the stream while it runs (stop with Ctrl-C). `--replay` plays it back
in a loop, to the V4L2 device or in the window, with no phone attached -- for demos,
and for testing on a machine with no phone.

## Troubleshooting

- **The window says another app is using the camera**: the phone's own camera app (or
  a video call) is holding it. Close it and press Try now.
- **No phone found**: check the USB cable actually carries data (some are
  charge-only) and unlock the phone. On Linux, `lsusb` should list it; if squigl may
  not open it, the udev rule from "The phone app" is missing.
- **The phone is found and its app does not answer**: Android is asking whether to
  open Squigl camera (unlock the phone and look), or the app is not installed.
- **`/dev/videoN` never appears** even after `install-system-config.sh` and a reboot:
  `v4l2loopback` likely failed to load. `journalctl -k | grep -i v4l2loopback` (or
  `dmesg`) usually shows why -- a Secure Boot signature rejection is the most common
  cause (see Requirements above).
- **The app's built-in models are slow / a message about the GPU being lost appears**:
  this is the WebGPU (Vulkan) execution provider, still experimental in ONNX Runtime;
  it falls back to the CPU automatically (both on missing Vulkan drivers and mid-run
  device loss) -- expected, not a bug, see Status/caveats below for the specifics.
- **"no transcription backends configured"**: `~/.config/squigl/gui.toml` is missing
  or has no working `[[backends]]` entry; delete it to regenerate the defaults, or
  check Settings (`,`), under Reading models.

## Status / caveats

- Verified end-to-end against one real device (Samsung SM-A307FN on Android 13) at
  1920x1080 and 4000x2250, both cameras, with zoom and torch, on Linux and on
  Windows 11 (in a virtual machine, with a self-signed driver package); and the
  built-in models on a Radeon 8060S (RADV) via WebGPU.
- The app's built-in models run on WebGPU (Vulkan on Linux), an execution provider ONNX
  Runtime still calls experimental; they fall back to the CPU if the provider cannot be
  set up, and if the GPU is lost mid-inference (a driver reset, `VK_ERROR_DEVICE_LOST`
  -- a whole page at too large an image budget provokes one) the read fails with a
  message and both models reload on the CPU for the rest of the session; a restart gets
  the GPU back. Images are capped at 2048 image tokens by default for that reason.
- No audio, display mirroring, or input control -- camera-to-V4L2 only.
- Decode ceiling is openh264's unless built with `--features ffmpeg`; see
  "resolution ceiling" above.

## License

Apache-2.0 (see `LICENSE`). `NOTICE` lists the third-party components this project
embeds, downloads or links -- notably
OpenH264 built from source (BSD-2-Clause; Cisco's H.264 royalty coverage applies only to
Cisco's own binaries), ONNX Runtime and Dawn (MIT / BSD-3-Clause), the GLM-OCR model
(MIT), the PP-DocLayoutV3 and PP-DocLayoutV4 models and the post-processing and page
geometry ported from PaddleX (Apache-2.0),
preprocessing code ported from oar-ocr (Apache-2.0), Tauri (MIT or Apache-2.0), and for
reading aloud Kokoro and Misaki (Apache-2.0) and MathCAT (MIT).
