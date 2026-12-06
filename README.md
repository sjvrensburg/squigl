# Squigl

[![CI](https://github.com/sjvrensburg/squigl/actions/workflows/ci.yml/badge.svg)](https://github.com/sjvrensburg/squigl/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)

Use an Android phone as a document camera and magnifier, without the full `scrcpy`
client:

- **`squigl`** -- the desktop app: the phone's picture magnified, in colours that suit
  your eyes, with a reading line; a box to read handwriting from, with a built-in model
  (GLM-OCR on your GPU) or any OpenAI-compatible vision endpoint; the reading shown
  large, maths typeset, and read aloud.
- **`squigl-cli`** -- a headless CLI that streams the phone's camera into a V4L2
  (`/dev/videoN`) device, so browsers, OBS and any webcam app can use it too.
- **`squigl-core`** (`crates/squigl-core`) -- the Rust library both are built on, and
  **`squigl-v4l2`** -- its Linux-only V4L2 output.

The app runs on Linux, Windows and macOS; the CLI is Linux only (V4L2). Android 12+ on
the phone.

> **In transition.** `main` is being restructured (see `docs/roadmap.md`, spike S9):
> the egui window of 0.10 is gone and the Tauri app is now `squigl`; the phone link is
> moving from ADB and Wi-Fi pairing to USB accessory mode with a companion Android app;
> installers come after that. Until then the last release, 0.10, is the one to install,
> and what follows describes `main` built from source. The USB link works today (see
> "The phone over USB" below) and is what `squigl` uses; ADB and pairing are still
> there and go next.

## How it works

The risky part of this problem -- driving Android's Camera2 API and H.264-encoding
the frames -- is not reimplemented. Instead, this crate embeds the real, upstream
[`scrcpy-server.jar`](https://github.com/Genymobile/scrcpy) (Apache-2.0) at build
time and pushes/runs it on the phone over ADB, exactly as `scrcpy` itself does. What
this crate implements natively in Rust is:

- the ADB plumbing to push and launch that server (via the system `adb` binary),
- scrcpy's client-side video-socket wire protocol (`crates/squigl-core/src/protocol.rs`),
- H.264 decoding via `openh264` (statically linked, no system FFmpeg) or,
  optionally, the system FFmpeg (`--features ffmpeg`, no frame-size ceiling),
- I420 -> YUYV422 conversion, and
- a V4L2 sink that writes frames into a `v4l2loopback` device.

This is a from-scratch reimplementation of scrcpy's *camera -> V4L2* feature scoped
down to just that (see `doc/camera.md` and `doc/v4l2.md` in the scrcpy repo for the
equivalent `scrcpy --video-source=camera --v4l2-sink=...` invocation) -- no display
mirroring, audio, or input control.

## Requirements

- `adb` on `PATH` (`android-tools` / `platform-tools`), with the phone's USB
  debugging authorized (accept the RSA key prompt that appears on the phone the first
  time you connect).
- Android 12+ on the phone (camera-as-video-source requires it).
- `v4l2loopback` kernel module installed (`v4l2loopback-dkms` on most distros).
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
  speech-dispatcher and ALSA. Windows uses WebView2 (part of Windows 11), macOS its own
  web view.

**On a machine you don't fully control** (a managed/corporate laptop), two things can
block setup before you even reach the app, and are worth checking first:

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

**Release archive** (x86_64 Linux with glibc 2.38 or newer -- Ubuntu 24.04, Fedora 39,
Debian 13 and later -- and a CPU with AVX2, both requirements of the built-in models'
prebuilt ONNX Runtime): `squigl-<version>-x86_64-linux.tar.gz` from the
[releases page](https://github.com/sjvrensburg/squigl/releases) contains `squigl`,
`squigl-cli`, the `libwebgpu_dawn.so` the GPU path needs (found next to the binary),
and `contrib/`. The built-in models (~780 MB) are fetched when you first ask for them,
into `~/.cache/squigl/models/`; or extract `squigl-models-<version>.tar.gz` into the
same directory to have them offline (`models/` beside the binaries). `SHA256SUMS.txt`
covers everything.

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
Studio 2026 C++ Build Tools. The first build downloads the pinned `scrcpy-server` jar
and prebuilt ONNX Runtime binaries; `cargo build --release -p squigl-desktop
--no-default-features --features custom-protocol` builds the app without the built-in
models and without reading aloud.
`cargo run --release -p squigl-models --example fetch_models -- DIR` downloads the
models into `DIR/` with checksum verification, for machines that will be offline (set
`HF_TOKEN` to a Hugging Face token if anonymous downloads are being rate-limited; the
files are public).

## Usage

```
./target/release/squigl-cli --list-sizes         # see what the phone offers
./target/release/squigl-cli --facing back --resolution max --bitrate 30 --device /dev/video10
```

Then point any V4L2-consuming app (browser, `ffplay`, OBS, etc.) at `/dev/video10`.
`squigl-cli` keeps running until Ctrl-C: if the phone disconnects, the server dies, or the
stream stalls, it reconnects with backoff while keeping the V4L2 device open, so
consumers don't lose the camera (`--no-reconnect` to exit instead).

Options:

- `--list-sizes` -- print each camera's supported capture sizes and exit, marking the
  ones the current decoder can't handle.
- `--facing front|back` -- which camera (default `back`).
- `--resolution WxH|max` -- capture size; must be one of the sizes from `--list-sizes`
  (and a multiple of 8 in both dimensions, see below). `max` picks the largest usable
  one. Defaults to the phone's choice.
- `--bitrate MBPS` -- H.264 bitrate in Mbit/s (default `30`). Higher is crisper for
  reading text/documents.
- `--fps N` -- cap the frame rate.
- `--zoom RATIO` -- the phone's own camera zoom (optical/sensor, not a crop of the
  stream), e.g. `2.5`; `--list-sizes` shows each camera's range. Android 11+.
- `--torch` -- keep the flash on while streaming.
- `--decoder openh264|ffmpeg` -- H.264 decoder (`ffmpeg` only with the feature; it's
  then the default).
- `--serial SERIAL` -- pick a device when more than one is attached.
- `--no-reconnect` -- exit on the first failure instead of retrying.

### Document-camera use / resolution ceiling

The bundled `openh264` decoder is hard-limited to H.264 level 5.2 frame sizes
(36864 macroblocks: 3840x2160 fits, and so does 2992x2992; 4000x3000 does not).
Build with `--features ffmpeg` to decode with the system libavcodec instead, which has
no such limit -- 4000x3000 (12 MP) at 25 fps has been verified that way.

Sizes that aren't a multiple of 8 in both dimensions (e.g. 4000x2250) are listed by the
phone but unusable: scrcpy rounds them for the encoder and the camera then refuses the
rounded size. `--list-sizes` marks these; `--resolution max` skips them.

### The phone over USB

The new way to reach the phone needs no Developer options on Linux and no network: the
phone goes into Android's accessory mode and talks to squigl's own app on it.

1. Put the **Squigl camera** app on the phone. It is built from `android/`
   (`cd android && ./gradlew assembleDebug`, then
   `adb install app/build/outputs/apk/debug/app-debug.apk`; CI attaches the APK to each
   run as `squigl-camera-debug-apk`). A release will carry a signed one.
2. Linux: let your user open a phone in accessory mode, once:
   `sudo cp contrib/70-squigl.rules /etc/udev/rules.d/ && sudo udevadm control --reload`.
   (With USB debugging on, the phone is open to you already and this is not needed.)
   Windows: USB debugging has to be on, and the accessory needs a WinUSB driver, which
   the installer will carry; until then see `spikes/s9-aoa/windows`.
3. Plug the phone in and start `squigl` (or `squigl-cli --usb`). The first time, the
   phone asks whether to open Squigl camera for the accessory: tick **Always open** and
   say yes, and allow the camera. After that it starts by itself, screen off included.

```
./target/release/squigl-cli --usb --list-sizes
./target/release/squigl-cli --usb --resolution max --device /dev/video10
./target/release/squigl-cli --usb --camera 1 --zoom 2 --torch
./target/release/squigl-cli --usb-selftest          # checks the link, a PASS or FAIL line each
```

Over USB a size need not be a multiple of 8, zoom is any ratio in the camera's range,
and **Stop** in the app is respected: nothing reconnects until you ask. It has been
run on one phone so far (a Galaxy A30s on Android 13); reports from others are welcome.

### The app (`squigl`)

`squigl` shows the phone's picture in a window, with no V4L2 device needed.

```
./target/release/squigl                        # the phone on USB
./target/release/squigl --device /dev/video10  # also feed the loopback device (Linux)
./target/release/squigl --open scan.jpg        # a scanned or photographed page, no phone
./target/release/squigl --replay desk.sqrec    # a recording (see below)
```

`squigl` reaches the phone over USB as above; `--serial` or `--connect` still gets the
ADB phone. With several cameras the toolbar has a **Camera** picker.

When no phone can be reached the window says why in plain words -- no phone, the app
not answering, the camera in use or not allowed, stopped on the phone -- with what to do about it, and
offers to open an image instead. **Open image…**, pasting a picture, or dropping a
file on the window (PNG, JPEG, TIFF or WebP; a phone photo is turned upright by its
EXIF orientation) shows that instead of the phone; dropping a `.sqrec` plays it. **Use
phone** goes back to the camera. **Pair phone** shows a QR code for a phone on the
same network to stream from its browser, with no cable and no app (`docs/pairing.md`).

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

`--connect` and `--serial` are as for `squigl-cli`; the app asks the phone for its
largest usable size and reconnects with backoff like the CLI.

### Wireless (TCP/IP ADB)

Once, with the phone on USB and Wi-Fi:

```
squigl-cli --tcpip            # switches adbd to TCP mode, prints e.g. 192.168.1.53:5555
```

Then unplug and stream over Wi-Fi (the `adb connect` is re-issued on every reconnect,
so a Wi-Fi hiccup is recovered like a cable wiggle):

```
squigl-cli --connect 192.168.1.53 --resolution 1920x1080
```

TCP mode persists until the phone reboots; `adb usb` switches back. 1080p at 30 Mbit/s
streams fine over a decent Wi-Fi link; drop `--bitrate` if you see stalls.

### Running as a service

`contrib/systemd/squigl.service` is a systemd *user* unit that keeps the camera exposed
whenever the phone is reachable (see the comments in the file for install steps). It
relies on the boot-time device from `contrib/install-system-config.sh` and on `squigl-cli`
being installed (`cargo install --path crates/squigl-cli [--features ffmpeg]`).

### Testing the V4L2 sink without a phone

```
./target/release/squigl-cli --test-pattern --device /dev/video10
```

Writes a synthetic cycling color-bar pattern instead of a real camera stream --
exercises the loopback/format-negotiation/write path independently of ADB/hardware.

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

- **`CAMERA_IN_USE`** (server fails immediately): the phone's own camera app is open
  and holding the camera. Close it (`adb shell input keyevent KEYCODE_HOME` sends the
  phone home) and retry.
- **`adb devices` shows nothing, or `unauthorized`**: check the USB cable actually
  carries data (some are charge-only), that USB debugging is on
  (Settings -> About phone -> tap Build number 7x -> Developer options -> USB
  debugging), and accept the RSA key prompt on the phone's screen -- it only appears
  once per host and is easy to miss.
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

- Verified end-to-end against a real device (Samsung SM-A307FN running Android 13
  via crDroid) at 1920x1080, 2992x2992 (openh264) and 4000x3000 (ffmpeg), including
  the app, live zoom/torch, and the built-in models on a Radeon 8060S (RADV) via WebGPU.
- The app's built-in models run on WebGPU (Vulkan on Linux), an execution provider ONNX
  Runtime still calls experimental; they fall back to the CPU if the provider cannot be
  set up, and if the GPU is lost mid-inference (a driver reset, `VK_ERROR_DEVICE_LOST`
  -- a whole page at too large an image budget provokes one) the read fails with a
  message and both models reload on the CPU for the rest of the session; a restart gets
  the GPU back. Images are capped at 2048 image tokens by default for that reason.
- **Protocol pinning**: `crates/squigl-core/src/protocol.rs` implements scrcpy's undocumented
  video-socket wire format, reverse-engineered against the pinned server version in
  `build.rs` (`SCRCPY_VERSION`). Re-verify this module if you bump `SCRCPY_VERSION`.
- Wi-Fi works via TCP/IP ADB (`--tcpip` / `--connect`); the initial switch to TCP
  mode still needs the USB cable once per phone boot.
- No audio, display mirroring, or input control -- camera-to-V4L2 only.
- Decode ceiling is openh264's unless built with `--features ffmpeg`; see
  "resolution ceiling" above.

## License

Apache-2.0 (see `LICENSE`). `NOTICE` lists the third-party components this project
embeds, downloads or links -- notably the upstream `scrcpy-server` (Apache-2.0),
OpenH264 built from source (BSD-2-Clause; Cisco's H.264 royalty coverage applies only to
Cisco's own binaries), ONNX Runtime and Dawn (MIT / BSD-3-Clause), the GLM-OCR model
(MIT), the PP-DocLayoutV3 model and the post-processing ported from PaddleX (Apache-2.0),
preprocessing code ported from oar-ocr (Apache-2.0), Tauri (MIT or Apache-2.0), and for
reading aloud Kokoro and Misaki (Apache-2.0) and MathCAT (MIT).
