//! Spike S9, the host side: switch an Android phone into accessory mode (AOA), then
//! read the H.264 the spike's app sends and say how well it arrived.
//!
//! ```text
//! s9-aoa-host list
//! s9-aoa-host switch [--device VID:PID]      every way to send the AOA requests, each reported
//! s9-aoa-host run [--device VID:PID] [--size 1920x1080] [--fps 30] [--bitrate 8]
//!                 [--seconds 20] [--out capture.sqrec]
//! ```
//!
//! Throwaway code: it answers the spike's questions and is not the shape of the
//! real source. The wire format is in the app's `MainActivity.kt`.

use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use nusb::descriptors::TransferType;
use nusb::transfer::{Bulk, ControlIn, ControlOut, ControlType, Direction, In, Out, Recipient};
use nusb::{DeviceInfo, MaybeFuture};

/// Google's vendor id, which every phone takes in accessory mode.
const ACCESSORY_VID: u16 = 0x18d1;
/// Accessory, accessory + ADB (0x2d02..=0x2d05 add audio, which AOA 2 dropped).
const ACCESSORY_PIDS: std::ops::RangeInclusive<u16> = 0x2d00..=0x2d05;

const GET_PROTOCOL: u8 = 51;
const SEND_STRING: u8 = 52;
const START: u8 = 53;

/// What the app's accessory filter matches (manufacturer, model, version), plus
/// what Android shows when no app does (description, URI).
const STRINGS: [&str; 6] = [
    "squigl",
    "squigl-spike",
    "Squigl AOA spike",
    "1",
    "https://github.com/sjvrensburg/squigl",
    "s9",
];

const CONTROL_TIMEOUT: Duration = Duration::from_secs(2);
/// A multiple of every bulk packet size, and of the 16 KiB Android's driver uses.
const READ_SIZE: usize = 64 * 1024;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("list") => list(),
        Some("switch") => switch(&Options::parse(&args[1..])?),
        Some("run") => run(&Options::parse(&args[1..])?),
        _ => bail!("usage: s9-aoa-host list | switch [--device VID:PID] | run [--device VID:PID] [--size WxH] [--fps N] [--bitrate MBIT] [--seconds N] [--out FILE]"),
    }
}

struct Options {
    device: Option<(u16, u16)>,
    size: (u32, u32),
    fps: u32,
    bitrate_mbit: u32,
    seconds: u64,
    out: Option<String>,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut o = Options {
            device: None,
            size: (1920, 1080),
            fps: 30,
            bitrate_mbit: 8,
            seconds: 20,
            out: None,
        };
        let mut it = args.iter();
        while let Some(flag) = it.next() {
            let value = it.next().with_context(|| format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--device" => {
                    let (v, p) = value.split_once(':').context("--device VID:PID")?;
                    o.device = Some((u16::from_str_radix(v, 16)?, u16::from_str_radix(p, 16)?));
                }
                "--size" => {
                    let (w, h) = value.split_once('x').context("--size WxH")?;
                    o.size = (w.parse()?, h.parse()?);
                }
                "--fps" => o.fps = value.parse()?,
                "--bitrate" => o.bitrate_mbit = value.parse()?,
                "--seconds" => o.seconds = value.parse()?,
                "--out" => o.out = Some(value.clone()),
                other => bail!("unknown option {other}"),
            }
        }
        Ok(o)
    }
}

fn is_accessory(d: &DeviceInfo) -> bool {
    d.vendor_id() == ACCESSORY_VID && ACCESSORY_PIDS.contains(&d.product_id())
}

/// A device that looks like a phone in its everyday mode: an MTP/PTP interface
/// (still image class, or Android's vendor-specific MTP) or an ADB one.
fn looks_like_a_phone(d: &DeviceInfo) -> bool {
    d.interfaces().any(|i| {
        matches!(
            (i.class(), i.subclass(), i.protocol()),
            (0x06, 0x01, _) | (0xff, 0xff, 0x00) | (0xff, 0x42, _)
        )
    })
}

fn describe(d: &DeviceInfo) -> String {
    let interfaces: Vec<String> = d
        .interfaces()
        .map(|i| {
            format!(
                "{}:{:02x}/{:02x}/{:02x}",
                i.interface_number(),
                i.class(),
                i.subclass(),
                i.protocol()
            )
        })
        .collect();
    format!(
        "{:04x}:{:04x} {} {} [{}]{}",
        d.vendor_id(),
        d.product_id(),
        d.manufacturer_string().unwrap_or("?"),
        d.product_string().unwrap_or("?"),
        interfaces.join(" "),
        driver(d)
    )
}

/// The driver Windows bound to the device (`usbccgp` for a composite one, whose
/// interfaces have their own; `WUDFWpdMtp`/`WinUSB`/none otherwise).
#[cfg(windows)]
fn driver(d: &DeviceInfo) -> String {
    format!(
        " driver={} id={}",
        d.driver().unwrap_or("none"),
        d.instance_id().to_string_lossy()
    )
}

#[cfg(not(windows))]
fn driver(_: &DeviceInfo) -> String {
    String::new()
}

fn list() -> Result<()> {
    for d in nusb::list_devices().wait()? {
        let mark = if is_accessory(&d) {
            "accessory"
        } else if looks_like_a_phone(&d) {
            "phone?"
        } else {
            ""
        };
        println!("{} {mark}", describe(&d));
    }
    Ok(())
}

fn find(pick: impl Fn(&DeviceInfo) -> bool) -> Result<Option<DeviceInfo>> {
    Ok(nusb::list_devices().wait()?.find(|d| pick(d)))
}

/// One way of getting control requests to the phone: the device itself, or an
/// interface of it (all Windows offers, and only where WinUSB is the driver).
enum Route {
    #[cfg(not(windows))]
    Device(nusb::Device),
    Interface(nusb::Interface),
}

impl Route {
    fn read(&self, request: u8, length: u16) -> Result<Vec<u8>> {
        let data = ControlIn {
            control_type: ControlType::Vendor,
            recipient: Recipient::Device,
            request,
            value: 0,
            index: 0,
            length,
        };
        Ok(match self {
            #[cfg(not(windows))]
            Route::Device(d) => d.control_in(data, CONTROL_TIMEOUT).wait()?,
            Route::Interface(i) => i.control_in(data, CONTROL_TIMEOUT).wait()?,
        })
    }

    fn write(&self, request: u8, index: u16, data: &[u8]) -> Result<()> {
        let data = ControlOut {
            control_type: ControlType::Vendor,
            recipient: Recipient::Device,
            request,
            value: 0,
            index,
            data,
        };
        match self {
            #[cfg(not(windows))]
            Route::Device(d) => d.control_out(data, CONTROL_TIMEOUT).wait()?,
            Route::Interface(i) => i.control_out(data, CONTROL_TIMEOUT).wait()?,
        }
        Ok(())
    }

    /// Requests 51, 52 x6, 53.
    fn switch(&self) -> Result<()> {
        let version = self
            .read(GET_PROTOCOL, 2)
            .context("request 51 (get protocol): not an Android device, or it refused")?;
        let version = u16::from_le_bytes([
            *version.first().context("empty protocol reply")?,
            *version.get(1).unwrap_or(&0),
        ]);
        println!("AOA protocol version {version}");
        if version == 0 {
            bail!("the device does not support accessory mode");
        }
        for (index, text) in STRINGS.iter().enumerate() {
            let mut data = text.as_bytes().to_vec();
            data.push(0);
            self.write(SEND_STRING, index as u16, &data)
                .with_context(|| format!("request 52 (string {index})"))?;
        }
        self.write(START, 0, &[]).context("request 53 (start)")
    }
}

/// Tries every route to the phone in its everyday mode, saying how each went, until
/// one switches it.
fn switch_to_accessory(phone: &DeviceInfo) -> Result<()> {
    println!("switching {}", describe(phone));
    let device = phone
        .open()
        .wait()
        .context("opening the phone (permissions? see the README's udev note)")?;
    println!("opened the device");
    // S9_INTERFACES_ONLY=1 takes the way Windows has to, on any system.
    #[cfg(not(windows))]
    if std::env::var_os("S9_INTERFACES_ONLY").is_none() {
        match Route::Device(device.clone()).switch() {
            Ok(()) => {
                println!("switched through the device itself");
                return Ok(());
            }
            Err(e) => println!("through the device itself: {e:#}"),
        }
    }
    for number in phone.interfaces().map(|i| i.interface_number()) {
        let interface = match device.claim_interface(number).wait() {
            Ok(i) => i,
            Err(e) => {
                println!("interface {number}: not claimed: {e}");
                continue;
            }
        };
        match Route::Interface(interface).switch() {
            Ok(()) => {
                println!("switched through interface {number}");
                return Ok(());
            }
            Err(e) => println!("interface {number}: claimed, but: {e:#}"),
        }
    }
    bail!("no route to the phone took the accessory requests")
}

fn pick_phone(options: &Options) -> Result<DeviceInfo> {
    find(|d| match options.device {
        Some((v, p)) => d.vendor_id() == v && d.product_id() == p,
        None => looks_like_a_phone(d),
    })?
    .context("no phone found (try `list`, then --device VID:PID)")
}

/// Only the switch, for a probe that looks at the system in between.
fn switch(options: &Options) -> Result<()> {
    if let Some(d) = find(is_accessory)? {
        println!("already in accessory mode: {}", describe(&d));
        return Ok(());
    }
    switch_to_accessory(&pick_phone(options)?)
}

fn run(options: &Options) -> Result<()> {
    let accessory = match find(is_accessory)? {
        Some(d) => {
            println!("already in accessory mode");
            d
        }
        None => {
            let phone = pick_phone(options)?;
            let asked = Instant::now();
            switch_to_accessory(&phone)?;
            let found = loop {
                if let Some(d) = find(is_accessory)? {
                    break d;
                }
                if asked.elapsed() > Duration::from_secs(10) {
                    bail!("the phone did not come back as an accessory within 10 s");
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            println!("re-enumerated after {} ms", asked.elapsed().as_millis());
            found
        }
    };
    println!("accessory: {}", describe(&accessory));

    // The node appears before udev has set its permissions: retry briefly.
    let opening = Instant::now();
    let device = loop {
        match accessory.open().wait() {
            Ok(d) => break d,
            Err(e) if opening.elapsed() < Duration::from_secs(3) => {
                let _ = e;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                return Err(anyhow!(e)
                    .context("opening the accessory (permissions? see the README's udev note)"))
            }
        }
    };
    let interface = device
        .claim_interface(0)
        .wait()
        .context("claiming interface 0")?;
    let (mut address_in, mut address_out) = (None, None);
    let config = device
        .active_configuration()
        .context("no active configuration")?;
    for group in config.interfaces().filter(|i| i.interface_number() == 0) {
        for alt in group.alt_settings() {
            for ep in alt
                .endpoints()
                .filter(|e| e.transfer_type() == TransferType::Bulk)
            {
                println!(
                    "endpoint {:#04x}, {} bytes a packet",
                    ep.address(),
                    ep.max_packet_size()
                );
                match ep.direction() {
                    Direction::In => address_in = Some(ep.address()),
                    Direction::Out => address_out = Some(ep.address()),
                }
            }
        }
    }
    let mut ep_in = interface.endpoint::<Bulk, In>(address_in.context("no bulk IN endpoint")?)?;
    let mut ep_out =
        interface.endpoint::<Bulk, Out>(address_out.context("no bulk OUT endpoint")?)?;

    let mut send = |kind: u8, payload: &[u8]| -> Result<()> {
        let mut message = Vec::with_capacity(5 + payload.len());
        message.push(kind);
        message.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        message.extend_from_slice(payload);
        ep_out.submit(message.into());
        ep_out
            .wait_next_complete(Duration::from_secs(2))
            .context("the phone took no data for 2 s (is the app open?)")?
            .status
            .context("writing to the phone")
    };

    let mut start = Vec::new();
    for v in [
        options.size.0,
        options.size.1,
        options.fps,
        options.bitrate_mbit * 1_000_000,
    ] {
        start.extend_from_slice(&v.to_le_bytes());
    }

    let mut out = match &options.out {
        Some(path) => {
            let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
            file.write_all(b"SQGLREC1")?;
            file.write_all(&options.size.0.to_le_bytes())?;
            file.write_all(&options.size.1.to_le_bytes())?;
            Some(file)
        }
        None => None,
    };

    while ep_in.pending() < 4 {
        ep_in.submit(ep_in.allocate(READ_SIZE));
    }
    let began = Instant::now();
    let mut pending: Vec<u8> = Vec::new();
    let mut stats = Stats::default();
    let mut started = None;
    let mut last_ping = Instant::now();
    let mut said_waiting = false;
    while began.elapsed() < Duration::from_secs(options.seconds) {
        if started.is_some() && last_ping.elapsed() >= Duration::from_millis(500) {
            last_ping = Instant::now();
            send(b'P', &(began.elapsed().as_micros() as u64).to_le_bytes())?;
        }
        let Some(done) = ep_in.wait_next_complete(Duration::from_millis(100)) else {
            if started.is_none() && !said_waiting && began.elapsed() > Duration::from_secs(2) {
                said_waiting = true;
                println!("waiting for the app (accept the dialog on the phone)…");
            }
            continue;
        };
        done.status.context("reading from the phone")?;
        pending.extend_from_slice(&done.buffer[..done.actual_len]);
        ep_in.submit(done.buffer);

        let mut at = 0;
        while pending.len() - at >= 5 {
            let length = u32::from_le_bytes(pending[at + 1..at + 5].try_into().unwrap()) as usize;
            if pending.len() - at - 5 < length {
                break;
            }
            let payload = &pending[at + 5..at + 5 + length];
            match pending[at] {
                b'H' => {
                    println!("hello: {}", String::from_utf8_lossy(payload));
                    send(b'S', &start)?;
                    started = Some(Instant::now());
                }
                b'Q' if payload.len() == 8 => {
                    let sent = u64::from_le_bytes(payload.try_into().unwrap());
                    stats
                        .round_trips_us
                        .push(began.elapsed().as_micros() as u64 - sent);
                }
                b'V' if payload.len() >= 9 => {
                    let pts = u64::from_le_bytes(payload[..8].try_into().unwrap());
                    let flags = payload[8];
                    let data = &payload[9..];
                    stats.video(pts, flags, data.len(), started);
                    if let Some(file) = &mut out {
                        file.write_all(&pts.to_le_bytes())?;
                        file.write_all(&[flags & 3])?;
                        file.write_all(&(data.len() as u32).to_le_bytes())?;
                        file.write_all(data)?;
                    }
                }
                other => println!("unknown message {:?} ({length} bytes)", other as char),
            }
            at += 5 + length;
        }
        pending.drain(..at);
    }
    if let Some(mut file) = out {
        file.flush()?;
    }
    stats.report();
    Ok(())
}

#[derive(Default)]
struct Stats {
    frames: u64,
    key_frames: u64,
    bytes: u64,
    first: Option<Instant>,
    first_after_start: Option<Duration>,
    last: Option<Instant>,
    first_pts: Option<u64>,
    last_pts: u64,
    /// Gaps between arrivals, in microseconds.
    gaps_us: Vec<u64>,
    round_trips_us: Vec<u64>,
}

impl Stats {
    fn video(&mut self, pts: u64, flags: u8, len: usize, started: Option<Instant>) {
        let now = Instant::now();
        self.bytes += len as u64;
        if flags & 1 != 0 {
            // Parameter sets, not a picture.
            return;
        }
        self.frames += 1;
        if flags & 2 != 0 {
            self.key_frames += 1;
        }
        if self.first.is_none() {
            self.first = Some(now);
            self.first_after_start = started.map(|s| now - s);
            self.first_pts = Some(pts);
        }
        if let Some(last) = self.last {
            self.gaps_us.push((now - last).as_micros() as u64);
        }
        self.last = Some(now);
        self.last_pts = pts;
    }

    fn report(mut self) {
        let (Some(first), Some(last)) = (self.first, self.last) else {
            println!("no video arrived");
            return;
        };
        let wall = (last - first).as_secs_f64().max(1e-9);
        let media = (self.last_pts - self.first_pts.unwrap_or(0)) as f64 / 1e6;
        println!(
            "{} frames ({} key) in {wall:.2} s: {:.1} fps, {:.2} Mbit/s; the camera's clock covers {media:.2} s",
            self.frames,
            self.key_frames,
            (self.frames - 1) as f64 / wall,
            self.bytes as f64 * 8.0 / wall / 1e6,
        );
        if let Some(d) = self.first_after_start {
            println!("first frame {} ms after asking", d.as_millis());
        }
        println!("gap between frames, ms: {}", spread(&mut self.gaps_us));
        if self.round_trips_us.is_empty() {
            println!("no pings answered");
        } else {
            println!("ping round trip, ms: {}", spread(&mut self.round_trips_us));
        }
    }
}

/// Median, 95th percentile and maximum of microsecond samples, in milliseconds.
fn spread(samples: &mut [u64]) -> String {
    if samples.is_empty() {
        return "no samples".into();
    }
    samples.sort_unstable();
    let at = |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize] as f64 / 1000.0;
    format!(
        "median {:.1}, 95% {:.1}, max {:.1}",
        at(0.5),
        at(0.95),
        at(1.0)
    )
}
