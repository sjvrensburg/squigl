//! The CLI itself: the phone (or a recording, a test pattern, a browser over
//! WebRTC) to a V4L2 device.

use anyhow::{Context, Result};
use clap::Parser;
use squigl_core::accessory::wire::{Lens, SizeWanted, Start};
use squigl_core::accessory::AccessorySession;
use squigl_core::adb::AdbDevice;
use squigl_core::cameras::{is_usable_size, largest_usable_size};
use squigl_core::decode::Backend;
use squigl_core::{ConnectOptions, Facing, Replay, TestPattern};
use squigl_v4l2::{loopback, V4l2Sink};
use std::fs::File;
use std::io::BufWriter;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::{usb, webrtc_server};

/// Stream an Android phone's camera to a Linux V4L2 device.
#[derive(Parser, Debug)]
#[command(name = "squigl-cli", version)]
struct Args {
    /// ADB serial of the device to use (autodetected if omitted and only one is attached).
    #[arg(long)]
    serial: Option<String>,

    /// Use the phone over Wi-Fi: `adb connect` to HOST[:PORT] (port 5555 by default)
    /// instead of USB. The phone must be in TCP/IP ADB mode first, see --tcpip.
    #[arg(long, value_name = "HOST[:PORT]", conflicts_with = "serial")]
    connect: Option<String>,

    /// Switch the USB-attached phone's ADB to TCP/IP mode on this port, print the
    /// address to pass to --connect, and exit. The cable can then be unplugged
    /// (`adb usb` switches back).
    #[arg(long, value_name = "PORT", num_args = 0..=1, default_missing_value = "5555")]
    tcpip: Option<u16>,

    /// Which camera to use.
    #[arg(long, value_enum, default_value = "back")]
    facing: FacingArg,

    /// Target V4L2 device, e.g. /dev/video10. Created via v4l2loopback if it doesn't exist.
    #[arg(long, default_value = "/dev/video10")]
    device: PathBuf,

    /// Requested capture resolution, e.g. 1280x720, or `max` for the largest size the
    /// camera offers that the decoder can handle. Defaults to the phone's choice.
    /// See --list-sizes.
    #[arg(long)]
    resolution: Option<String>,

    /// List the phone's cameras and their supported capture sizes, then exit.
    #[arg(long)]
    list_sizes: bool,

    /// H.264 decoder. `openh264` is always available but limited to level-5.2 frame
    /// sizes (~3840x2160); `ffmpeg` (if compiled in with the `ffmpeg` feature) has no
    /// such limit. Defaults to ffmpeg when available.
    #[arg(long, value_enum, default_value_t = DecoderArg::default())]
    decoder: DecoderArg,

    /// Requested max frame rate.
    #[arg(long)]
    fps: Option<u32>,

    /// H.264 bitrate in megabits per second. Higher is crisper (better for reading
    /// text/documents) at the cost of bandwidth.
    #[arg(long, default_value_t = 30)]
    bitrate: u32,

    /// Camera zoom ratio, e.g. 2.0 (optical/sensor zoom on the phone, not a crop of
    /// the stream). Clamped by the phone to the camera's range; see --list-sizes.
    /// Needs Android 11+.
    #[arg(long)]
    zoom: Option<f32>,

    /// Keep the flash on as a torch while streaming.
    #[arg(long)]
    torch: bool,

    /// Exit when the phone disconnects or the stream fails, instead of waiting for it
    /// to come back and reconnecting (the default, so the virtual camera survives a
    /// cable wiggle or a phone reboot).
    #[arg(long)]
    no_reconnect: bool,

    /// Skip ADB/phone entirely and feed the V4L2 sink a synthetic colour-bar pattern.
    /// Useful for testing the loopback/format/sink path without hardware attached.
    #[arg(long)]
    test_pattern: bool,

    /// Skip ADB entirely: serve a capture page over HTTPS for the phone's browser to
    /// open (getUserMedia + WebRTC) instead of pushing scrcpy-server. LAN only --
    /// there's no STUN/TURN, so the phone must be reachable directly. The phone's
    /// browser will show a self-signed certificate warning once per server restart;
    /// accepting it is expected. All other camera-control flags (--facing, --zoom,
    /// --torch, --resolution) don't apply here -- the browser's own camera picker and
    /// default resolution are in charge instead.
    #[arg(long, conflicts_with_all = ["serial", "connect", "facing", "zoom", "torch", "test_pattern", "resolution"])]
    webrtc: bool,

    /// Also save the phone's stream to FILE, for --replay (and `squigl --replay`) to
    /// play back with no phone. Records the first connection only: a reconnect ends
    /// the recording. A static scene at a modest --bitrate keeps the file small (a few
    /// hundred KB a second at 2 Mbit/s).
    #[arg(long, value_name = "FILE", conflicts_with_all = ["webrtc", "test_pattern"])]
    record: Option<PathBuf>,

    /// Skip ADB/phone entirely and play a recording made with --record into the V4L2
    /// device, looping until Ctrl-C.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["serial", "connect", "facing", "zoom", "torch", "test_pattern", "resolution", "webrtc", "record"])]
    replay: Option<PathBuf>,

    /// Reach the phone over USB as an accessory, with the Squigl camera app on it,
    /// in place of ADB: no USB debugging needed (see the README for the udev rule).
    /// --facing, --camera, --resolution, --fps, --bitrate, --zoom, --torch,
    /// --record and --list-sizes apply.
    #[arg(long, conflicts_with_all = ["serial", "connect", "tcpip", "webrtc", "test_pattern", "replay"])]
    usb: bool,

    /// With --usb: the camera by the id --list-sizes shows, where --facing is not
    /// enough (a phone with several back cameras, or one plugged into it).
    #[arg(long, value_name = "ID", requires = "usb")]
    camera: Option<String>,

    /// Check the USB link against the phone plugged in, one PASS or FAIL line a
    /// check, and exit (non-zero when any failed). Needs no V4L2 device.
    #[arg(long, conflicts_with_all = ["serial", "connect", "tcpip", "webrtc", "test_pattern", "replay", "record"])]
    usb_selftest: bool,

    /// With --usb-selftest: also the checks that need hands (the cable pulled, the
    /// app closed).
    #[arg(long, requires = "usb_selftest")]
    attended: bool,

    /// With --usb-selftest: write the lines to FILE as well.
    #[arg(long, value_name = "FILE", requires = "usb_selftest")]
    selftest_log: Option<PathBuf>,

    /// Address to bind the WebRTC capture server to. Defaults to every LAN and
    /// overlay-network (Tailscale, ZeroTier, Nebula) address this machine has.
    #[arg(long, requires = "webrtc")]
    webrtc_bind: Option<IpAddr>,

    /// Port for the WebRTC capture server (another where it is taken).
    #[arg(long, requires = "webrtc", default_value_t = 8443)]
    webrtc_port: u16,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum FacingArg {
    Front,
    Back,
}

#[derive(clap::ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
enum DecoderArg {
    Openh264,
    #[cfg(feature = "ffmpeg")]
    Ffmpeg,
}

impl Default for DecoderArg {
    fn default() -> Self {
        Self::from(Backend::default())
    }
}

impl From<Backend> for DecoderArg {
    fn from(b: Backend) -> Self {
        match b {
            Backend::Openh264 => DecoderArg::Openh264,
            #[cfg(feature = "ffmpeg")]
            Backend::Ffmpeg => DecoderArg::Ffmpeg,
        }
    }
}

impl From<DecoderArg> for Backend {
    fn from(d: DecoderArg) -> Self {
        match d {
            DecoderArg::Openh264 => Backend::Openh264,
            #[cfg(feature = "ffmpeg")]
            DecoderArg::Ffmpeg => Backend::Ffmpeg,
        }
    }
}

pub fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = Args::parse();

    if let Some(port) = args.tcpip {
        return enable_tcpip(args.serial.as_deref(), port);
    }

    let decoder = Backend::from(args.decoder);
    if args.usb_selftest {
        let passed = usb::selftest(decoder, args.selftest_log.as_deref(), args.attended)?;
        std::process::exit(if passed { 0 } else { 1 });
    }
    if args.list_sizes && args.usb {
        return usb::list_sizes(decoder);
    }
    if args.list_sizes {
        return list_sizes(&select_device(&args)?, decoder);
    }

    let video_nr = video_nr_from_path(&args.device)?;
    loopback::ensure_device(video_nr, "Android Cam")
        .context("could not prepare the v4l2loopback device")?;

    let stop = install_ctrlc_handler()?;

    if args.test_pattern {
        return run_test_pattern(&args.device, &stop);
    }

    if let Some(path) = &args.replay {
        return run_replay(path, &args.device, decoder, &stop);
    }

    if args.webrtc {
        return webrtc_server::run(
            &args.device,
            args.webrtc_bind,
            args.webrtc_port,
            decoder,
            &stop,
        );
    }

    let facing = match args.facing {
        FacingArg::Front => Facing::Front,
        FacingArg::Back => Facing::Back,
    };
    let resolution = match args.resolution.as_deref() {
        None => Resolution::PhoneDefault,
        // Resolved per connection inside stream_loop: the phone may not be there yet,
        // or a different one may show up after a reconnect.
        Some("max") => Resolution::Max,
        Some(s) => {
            let (w, h) = parse_resolution(s)?;
            anyhow::ensure!(
                decoder.fits(w, h),
                "{w}x{h} exceeds what the {} decoder can handle (e.g. 3840x2160); \
                 pick a smaller size from --list-sizes{}",
                decoder.name(),
                if cfg!(feature = "ffmpeg") {
                    " or use --decoder ffmpeg"
                } else {
                    ", or rebuild with `--features ffmpeg`"
                }
            );
            anyhow::ensure!(
                args.usb || is_usable_size(w, h, decoder),
                "{w}x{h} is not a multiple of 8 in both dimensions; scrcpy would round it \
                 and the camera then rejects the size. Pick another from --list-sizes"
            );
            Resolution::Fixed(w, h)
        }
    };

    if args.usb {
        return usb_loop(&args, decoder, resolution, &stop);
    }

    let opts = ConnectOptions {
        serial: args.serial.clone(),
        tcp_address: args.connect.clone(),
        facing,
        resolution: None,
        max_fps: args.fps,
        bitrate_bps: Some(args.bitrate.saturating_mul(1_000_000)),
        decoder,
        zoom: args.zoom,
        torch: args.torch,
        control: false,
    };

    stream_loop(&args, opts, resolution, &stop)
}

#[derive(Debug, Clone, Copy)]
enum Resolution {
    PhoneDefault,
    Max,
    Fixed(u32, u32),
}

/// First Ctrl-C (or SIGTERM, e.g. from systemd) asks the pipeline to wind down cleanly (server stopped, adb forward
/// removed); a second one exits immediately in case the first is stuck.
fn install_ctrlc_handler() -> Result<Arc<AtomicBool>> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    ctrlc::set_handler(move || {
        if flag.swap(true, Ordering::Relaxed) {
            eprintln!("second interrupt, exiting immediately");
            std::process::exit(130);
        }
        log::info!("interrupted, shutting down");
    })
    .context("installing Ctrl-C handler")?;
    Ok(stop)
}

/// Connects and streams, reconnecting after failures (with backoff) when `reconnect`
/// is set, until `stop` is raised. The V4L2 sink is kept open across reconnects so
/// consumers (a browser, OBS) don't see the device disappear.
fn stream_loop(
    args: &Args,
    opts: ConnectOptions,
    resolution: Resolution,
    stop: &AtomicBool,
) -> Result<()> {
    const MIN_BACKOFF: Duration = Duration::from_secs(1);
    const MAX_BACKOFF: Duration = Duration::from_secs(10);

    let device = args.device.as_path();
    let reconnect = !args.no_reconnect;
    let mut record = args.record.clone();
    let mut sink: Option<V4l2Sink> = None;
    let mut backoff = MIN_BACKOFF;
    while !stop.load(Ordering::Relaxed) {
        let outcome = resolve_resolution(args, resolution, opts.facing, opts.decoder)
            .and_then(|res| {
                let opts = ConnectOptions {
                    resolution: res,
                    ..opts.clone()
                };
                squigl_core::CameraSession::connect_with_stop(opts, stop)
                    .context("connecting to phone camera")
            })
            .and_then(|mut session| {
                let (w, h) = (session.meta.width, session.meta.height);
                if sink.as_ref().is_some_and(|s| s.size() != (w, h)) {
                    log::info!("stream size changed, reopening {}", device.display());
                    sink = None;
                }
                let sink = match &mut sink {
                    Some(s) => s,
                    None => {
                        log::info!("streaming {w}x{h} to {}", device.display());
                        sink.insert(V4l2Sink::open(device, w, h).context("opening V4L2 sink")?)
                    }
                };
                if let Some(path) = record.take() {
                    let file = File::create(&path)
                        .with_context(|| format!("creating {}", path.display()))?;
                    session.record_to(BufWriter::new(file))?;
                    log::info!("recording to {}", path.display());
                } else if args.record.is_some() {
                    log::warn!("not recording this connection: --record keeps the first");
                }
                let result = session
                    .run(sink, stop)
                    .context("streaming camera to V4L2 device");
                // Only a session that actually delivered frames resets the backoff;
                // one that fails right after the handshake (undecodable mode, camera
                // that never configures) must keep backing off.
                if session.frames_decoded() > 0 {
                    backoff = MIN_BACKOFF;
                }
                result
            });

        match outcome {
            Ok(()) if stop.load(Ordering::Relaxed) => return Ok(()),
            Ok(()) => log::warn!("stream ended"),
            Err(e) if !reconnect => return Err(e),
            Err(e) => log::warn!("{e:#}"),
        }
        if !reconnect {
            return Ok(());
        }

        log::info!("reconnecting in {backoff:?} (Ctrl-C to quit)");
        sleep_unless_stopped(backoff, stop);
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
    Ok(())
}

/// [`stream_loop`] for the phone over USB (`--usb`).
fn usb_loop(
    args: &Args,
    decoder: Backend,
    resolution: Resolution,
    stop: &AtomicBool,
) -> Result<()> {
    const MIN_BACKOFF: Duration = Duration::from_secs(1);
    // A phone being plugged in should be noticed soon, and looking is cheap.
    const MAX_BACKOFF: Duration = Duration::from_secs(2);

    let device = args.device.as_path();
    let lens = match args.facing {
        FacingArg::Front => Lens::Front,
        FacingArg::Back => Lens::Back,
    };
    let wanted = match resolution {
        Resolution::PhoneDefault => SizeWanted::Usual,
        Resolution::Max => SizeWanted::Largest,
        Resolution::Fixed(w, h) => SizeWanted::Exactly(w, h),
    };
    let mut record = args.record.clone();
    let mut sink: Option<V4l2Sink> = None;
    let mut backoff = MIN_BACKOFF;
    while !stop.load(Ordering::Relaxed) {
        let mut session_once = || -> Result<()> {
            let Some(mut session) = AccessorySession::connect_usb(decoder, stop)
                .context("connecting to the phone over USB")?
            else {
                return Ok(());
            };
            let camera =
                usb::camera(&session.hello().cameras, args.camera.as_deref(), lens)?.clone();
            let (width, height) = usb::size(&camera, wanted, decoder)?;
            let start = Start {
                camera: camera.id.clone(),
                width,
                height,
                fps: args.fps.unwrap_or(30),
                bitrate: args.bitrate.saturating_mul(1_000_000),
            };
            let Some(meta) = session
                .start(&start, stop)
                .context("starting the phone's camera")?
            else {
                return Ok(());
            };
            let control = session.control();
            if let (Some(zoom), Some(_)) = (args.zoom, camera.zoom) {
                control.set_zoom(zoom)?;
            }
            if args.torch && camera.torch {
                control.set_torch(true)?;
            }
            let (w, h) = (meta.width, meta.height);
            if sink.as_ref().is_some_and(|s| s.size() != (w, h)) {
                log::info!("stream size changed, reopening {}", device.display());
                sink = None;
            }
            let sink = match &mut sink {
                Some(s) => s,
                None => {
                    log::info!(
                        "streaming {w}x{h} from camera {} to {}",
                        camera.id,
                        device.display()
                    );
                    sink.insert(V4l2Sink::open(device, w, h).context("opening V4L2 sink")?)
                }
            };
            if let Some(path) = record.take() {
                let file =
                    File::create(&path).with_context(|| format!("creating {}", path.display()))?;
                session.record_to(BufWriter::new(file))?;
                log::info!("recording to {}", path.display());
            } else if args.record.is_some() {
                log::warn!("not recording this connection: --record keeps the first");
            }
            let result = session
                .run(sink, stop)
                .context("streaming camera to V4L2 device");
            if session.frames_decoded() > 0 {
                backoff = MIN_BACKOFF;
            }
            result
        };
        match session_once() {
            Ok(()) if stop.load(Ordering::Relaxed) => return Ok(()),
            Ok(()) => log::warn!("stream ended"),
            // Their word stands: nothing is retried behind their back.
            Err(e)
                if matches!(
                    e.downcast_ref::<squigl_core::Error>(),
                    Some(squigl_core::Error::PhoneRefused { code, .. }) if code == "stopped"
                ) =>
            {
                log::info!("stopped on the phone");
                return Ok(());
            }
            Err(e) if args.no_reconnect => return Err(e),
            Err(e) => log::warn!("{e:#}"),
        }
        if args.no_reconnect {
            return Ok(());
        }
        log::info!("reconnecting in {backoff:?} (Ctrl-C to quit)");
        sleep_unless_stopped(backoff, stop);
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
    Ok(())
}

fn resolve_resolution(
    args: &Args,
    resolution: Resolution,
    facing: Facing,
    decoder: Backend,
) -> Result<Option<(u32, u32)>> {
    Ok(match resolution {
        Resolution::PhoneDefault => None,
        Resolution::Fixed(w, h) => Some((w, h)),
        Resolution::Max => Some(
            largest_usable_size(&select_device(args)?, facing, decoder)
                .context("resolving --resolution max")?,
        ),
    })
}

fn sleep_unless_stopped(total: Duration, stop: &AtomicBool) {
    let deadline = std::time::Instant::now() + total;
    while !stop.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn video_nr_from_path(path: &std::path::Path) -> Result<u32> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("--device must look like /dev/videoN")?;
    name.strip_prefix("video")
        .and_then(|n| n.parse::<u32>().ok())
        .with_context(|| format!("--device {:?} must look like /dev/videoN", path))
}

fn select_device(args: &Args) -> Result<AdbDevice> {
    Ok(match (&args.connect, &args.serial) {
        (Some(addr), _) => AdbDevice::connect_tcp(addr).context("connecting over Wi-Fi")?,
        (None, Some(s)) => AdbDevice::with_serial(s),
        (None, None) => AdbDevice::autodetect()?,
    })
}

fn enable_tcpip(serial: Option<&str>, port: u16) -> Result<()> {
    let device = match serial {
        Some(s) => AdbDevice::with_serial(s),
        None => AdbDevice::autodetect()?,
    };
    let address = device
        .enable_tcpip(port)
        .context("switching the phone to TCP/IP ADB")?;
    println!("{address}");
    log::info!(
        "phone is now in TCP/IP ADB mode; unplug USB if you like and run: squigl-cli --connect {address}"
    );
    Ok(())
}

fn list_sizes(device: &AdbDevice, decoder: Backend) -> Result<()> {
    let cameras = squigl_core::list_cameras(device).context("listing cameras")?;
    for cam in &cameras {
        let facing = match cam.facing {
            Some(Facing::Back) => "back",
            Some(Facing::Front) => "front",
            None => "unknown facing",
        };
        let fps: Vec<String> = cam.fps.iter().map(u32::to_string).collect();
        let zoom = match cam.zoom_range {
            Some((lo, hi)) if hi > lo => format!(", zoom {lo}-{hi}x"),
            Some(_) => ", no zoom".to_string(),
            None => String::new(),
        };
        println!("camera {} ({facing}, fps: {}{zoom})", cam.id, fps.join("/"));
        for &(w, h) in &cam.sizes {
            let note = if !decoder.fits(w, h) {
                "   (exceeds decoder limit)"
            } else if !is_usable_size(w, h, decoder) {
                "   (not 8-aligned; rejected by the camera after encoder rounding)"
            } else {
                ""
            };
            println!("  {w}x{h}{note}");
        }
    }
    println!(
        "\nMarked sizes cannot be used with the {} decoder; \
         `--resolution max` picks the largest usable one.",
        decoder.name()
    );
    Ok(())
}

fn parse_resolution(s: &str) -> Result<(u32, u32)> {
    let (w, h) = s
        .split_once('x')
        .with_context(|| format!("--resolution {s:?} must look like WIDTHxHEIGHT"))?;
    Ok((w.parse()?, h.parse()?))
}

/// Plays a `--record` recording into the V4L2 sink, looping until `stop`.
fn run_replay(
    path: &std::path::Path,
    device: &std::path::Path,
    decoder: Backend,
    stop: &AtomicBool,
) -> Result<()> {
    let mut replay = Replay::open(path, decoder)?.looping(true);
    let (w, h) = (replay.meta.width, replay.meta.height);
    let mut sink = V4l2Sink::open(device, w, h).context("opening V4L2 sink")?;
    log::info!(
        "replaying {} ({w}x{h}) to {} (Ctrl-C to stop)",
        path.display(),
        device.display()
    );
    replay
        .run(&mut sink, stop)
        .context("replaying to V4L2 device")
}

/// Drives the V4L2 sink with synthetic, cycling colour bars -- exercises the
/// loopback/format-negotiation/write path independently of ADB or a real phone.
fn run_test_pattern(device: &std::path::Path, stop: &AtomicBool) -> Result<()> {
    let mut pattern = TestPattern::new(640, 480);
    let (w, h) = pattern.size();
    let mut sink = V4l2Sink::open(device, w as u32, h as u32).context("opening V4L2 sink")?;
    log::info!(
        "writing {w}x{h} test pattern to {} (Ctrl-C to stop)",
        device.display()
    );
    pattern.run(&mut sink, stop).context("writing test frames")
}
