//! The phone over USB (the accessory link, `squigl_core::accessory`), the parts
//! that need no V4L2 and so run on every system: what cameras the phone has, and
//! the self-test of the link against a real phone.

use anyhow::{Context, Result};
use squigl_core::accessory::wire::{self, Camera, Lens, SizeWanted, Start};
use squigl_core::accessory::{AccessoryControl, AccessorySession};
use squigl_core::decode::{Backend, YuvFrame};
use squigl_core::{Error, Replay};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The camera a `--camera`/`--facing` pair means, of those the app listed.
pub fn camera<'a>(cameras: &'a [Camera], id: Option<&str>, lens: Lens) -> Result<&'a Camera> {
    if let Some(id) = id {
        anyhow::ensure!(
            cameras.iter().any(|c| c.id == id),
            "the phone has no camera \"{id}\" (it has {})",
            cameras
                .iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    wire::choose_camera(cameras, id, lens).context("the phone's app lists no camera")
}

/// The size to ask `camera` for.
pub fn size(camera: &Camera, wanted: SizeWanted, decoder: Backend) -> Result<(u32, u32)> {
    camera
        .size(wanted, |w, h| decoder.fits(w, h))
        .with_context(|| match wanted {
            SizeWanted::Exactly(w, h) => format!(
                "{w}x{h} exceeds what the {} decoder can handle (e.g. 3840x2160)",
                decoder.name()
            ),
            _ => format!(
                "camera {} offers no size the {} decoder can handle",
                camera.id,
                decoder.name()
            ),
        })
}

fn lens_name(lens: Lens) -> &'static str {
    match lens {
        Lens::Back => "back",
        Lens::Front => "front",
        Lens::External => "external",
    }
}

/// `--list-sizes` over USB: the app's hello, in words.
pub fn list_sizes(decoder: Backend) -> Result<()> {
    let stop = AtomicBool::new(false);
    let session = AccessorySession::connect_usb(decoder, &stop)
        .context("connecting to the phone over USB")?
        .expect("not stopped");
    let hello = session.hello();
    println!(
        "{} (Android API {}), Squigl camera {}",
        hello.device, hello.android, hello.app
    );
    for camera in &hello.cameras {
        let zoom = match camera.zoom {
            Some((lo, hi)) => format!(", zoom {lo}-{hi}x"),
            None => ", no zoom".to_string(),
        };
        let torch = if camera.torch { ", torch" } else { "" };
        println!(
            "camera {} ({}{zoom}{torch})",
            camera.id,
            lens_name(camera.lens)
        );
        for &(w, h) in &camera.sizes {
            let note = if decoder.fits(w, h) {
                ""
            } else {
                "   (exceeds decoder limit)"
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

/// What a few seconds of stream came to.
struct Stretch {
    frames: u32,
    seconds: f32,
    longest_gap: Duration,
    size: (usize, usize),
    result: squigl_core::Result<()>,
}

impl Stretch {
    fn fps(&self) -> f32 {
        self.frames as f32 / self.seconds.max(0.001)
    }

    fn says(&self) -> String {
        format!(
            "{} frames of {}x{} in {:.1} s ({:.1} a second), longest gap {} ms{}",
            self.frames,
            self.size.0,
            self.size.1,
            self.seconds,
            self.fps(),
            self.longest_gap.as_millis(),
            match &self.result {
                Ok(()) => String::new(),
                Err(e) => format!("; ended with: {e}"),
            }
        )
    }
}

/// Starts `camera` at `size` and runs it for `time`, or until `until` says so,
/// with `meanwhile` at the controls from another thread.
fn stretch(
    session: &mut AccessorySession,
    camera: &Camera,
    size: (u32, u32),
    time: Duration,
    meanwhile: impl FnOnce(AccessoryControl) + Send,
) -> Result<Stretch> {
    let stop = AtomicBool::new(false);
    session
        .start(
            &Start {
                camera: camera.id.clone(),
                width: size.0,
                height: size.1,
                fps: 30,
                bitrate: 8_000_000,
            },
            &stop,
        )?
        .expect("not stopped");
    let control = session.control();
    let began = Instant::now();
    let mut frames = 0u32;
    let mut last: Option<Instant> = None;
    let mut longest_gap = Duration::ZERO;
    let mut seen = (0, 0);
    let mut sink = |frame: &YuvFrame| -> squigl_core::Result<()> {
        if let Some(last) = last {
            longest_gap = longest_gap.max(last.elapsed());
        }
        last = Some(Instant::now());
        seen = (frame.width, frame.height);
        frames += 1;
        Ok(())
    };
    let result = std::thread::scope(|scope| {
        scope.spawn(|| meanwhile(control));
        scope.spawn(|| {
            std::thread::sleep(time);
            stop.store(true, Ordering::Relaxed);
        });
        session.run(&mut sink, &stop)
    });
    Ok(Stretch {
        frames,
        seconds: began.elapsed().as_secs_f32(),
        longest_gap,
        size: seen,
        result,
    })
}

/// Waits up to two seconds for the app to report what `seen` wants to see.
fn reported(control: &AccessoryControl, seen: impl Fn(wire::CameraState) -> bool) -> bool {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(2) {
        if seen(control.state()) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

struct Report {
    log: Option<std::fs::File>,
    failed: u32,
}

impl Report {
    fn say(&mut self, line: &str) {
        println!("{line}");
        if let Some(log) = &mut self.log {
            let _ = writeln!(log, "{line}");
            let _ = log.flush();
        }
    }

    fn check(&mut self, what: &str, ok: bool, detail: &str) {
        if !ok {
            self.failed += 1;
        }
        self.say(&format!(
            "{} {what}: {detail}",
            if ok { "PASS" } else { "FAIL" }
        ));
    }

    /// A step that could not be run at all counts as failed.
    fn step<T>(&mut self, what: &str, outcome: Result<T>) -> Option<T> {
        match outcome {
            Ok(value) => Some(value),
            Err(e) => {
                self.check(what, false, &format!("{e:#}"));
                None
            }
        }
    }
}

fn connect(decoder: Backend) -> Result<(AccessorySession, Duration)> {
    let stop = AtomicBool::new(false);
    let began = Instant::now();
    let session = AccessorySession::connect_usb(decoder, &stop)?.expect("not stopped");
    Ok((session, began.elapsed()))
}

/// `--usb-selftest`: everything about the link that can be checked against a real
/// phone, one PASS or FAIL line each, to the terminal and to `log`. With
/// `attended`, also the two checks that need hands (the cable out and in, the app
/// closed). `Ok(true)` when nothing failed.
pub fn selftest(decoder: Backend, log: Option<&Path>, attended: bool) -> Result<bool> {
    let log = match log {
        Some(path) => Some(
            std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?,
        ),
        None => None,
    };
    let mut report = Report { log, failed: 0 };
    report.say(&format!(
        "squigl-cli {} USB self-test on {} ({} decoder)",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        decoder.name()
    ));

    let Some((mut session, took)) = report.step("connect", connect(decoder)) else {
        report.say("nothing else can be checked without a link");
        return Ok(false);
    };
    let hello = session.hello().clone();
    report.check(
        "connect",
        true,
        &format!(
            "{} (Android API {}), app {}, {} camera(s), after {} ms",
            hello.device,
            hello.android,
            hello.app,
            hello.cameras.len(),
            took.as_millis()
        ),
    );
    for camera in &hello.cameras {
        report.say(&format!(
            "     camera {} {} zoom {:?} torch {} sizes {:?}",
            camera.id,
            lens_name(camera.lens),
            camera.zoom,
            camera.torch,
            camera.sizes
        ));
    }
    let Some(first) = report.step("a camera", camera(&hello.cameras, None, Lens::Back)) else {
        return Ok(false);
    };
    let usual = size(first, SizeWanted::Usual, decoder)?;

    // The usual size, with the controls worked meanwhile.
    let (mut zoomed, mut torched) = (None, None);
    let outcome = stretch(
        &mut session,
        first,
        usual,
        Duration::from_secs(6),
        |control| {
            std::thread::sleep(Duration::from_secs(1));
            if let Some((low, high)) = first.zoom {
                let to = (low * 2.0).min(high);
                let there = control.set_zoom(to).is_ok()
                    && reported(&control, |s| s.zoom.is_some_and(|z| (z - to).abs() < 0.01));
                let back = control.set_zoom(low).is_ok()
                    && reported(&control, |s| s.zoom.is_some_and(|z| (z - low).abs() < 0.01));
                zoomed = Some((to, there, back));
            }
            if first.torch {
                let on = control.set_torch(true).is_ok()
                    && reported(&control, |s| s.torch == Some(true));
                let off = control.set_torch(false).is_ok()
                    && reported(&control, |s| s.torch == Some(false));
                torched = Some((on, off));
            }
            let _ = control.request_key_frame();
        },
    );
    if let Some(s) = report.step("stream at the usual size", outcome) {
        report.check(
            "stream at the usual size",
            s.result.is_ok() && s.fps() >= 20.0 && s.size == (usual.0 as usize, usual.1 as usize),
            &s.says(),
        );
    }
    match zoomed {
        Some((to, there, back)) => report.check(
            "zoom",
            there && back,
            &format!("to {to}x reported: {there}; back reported: {back}"),
        ),
        None => report.say("SKIP zoom: this camera has none"),
    }
    match torched {
        Some((on, off)) => report.check(
            "torch",
            on && off,
            &format!("on reported: {on}; off reported: {off}"),
        ),
        None => report.say("SKIP torch: this camera has none"),
    }

    // The largest size the decoder takes.
    let largest = size(first, SizeWanted::Largest, decoder)?;
    if largest == usual {
        report.say("SKIP stream at the largest size: it is the usual one");
    } else {
        let outcome = stretch(&mut session, first, largest, Duration::from_secs(5), |_| {});
        if let Some(s) = report.step("stream at the largest size", outcome) {
            report.check(
                "stream at the largest size",
                s.result.is_ok() && s.frames > 30,
                &s.says(),
            );
        }
    }

    // Every other camera.
    for other in hello.cameras.iter().filter(|c| c.id != first.id) {
        let what = format!("camera {} ({})", other.id, lens_name(other.lens));
        let outcome = size(other, SizeWanted::Usual, decoder)
            .and_then(|size| stretch(&mut session, other, size, Duration::from_secs(3), |_| {}));
        if let Some(s) = report.step(&what, outcome) {
            report.check(&what, s.result.is_ok() && s.frames > 15, &s.says());
        }
    }

    // A recording, played back.
    let recording =
        std::env::temp_dir().join(format!("squigl-selftest-{}.sqrec", std::process::id()));
    let outcome = (|| -> Result<(Stretch, u64, (u32, u32))> {
        let stop = AtomicBool::new(false);
        session
            .start(
                &Start {
                    camera: first.id.clone(),
                    width: usual.0,
                    height: usual.1,
                    fps: 30,
                    bitrate: 4_000_000,
                },
                &stop,
            )?
            .expect("not stopped");
        session.record_to(std::io::BufWriter::new(std::fs::File::create(&recording)?))?;
        let began = Instant::now();
        let mut frames = 0u32;
        let mut sink = |_: &YuvFrame| -> squigl_core::Result<()> {
            frames += 1;
            if began.elapsed() > Duration::from_secs(3) {
                stop.store(true, Ordering::Relaxed);
            }
            Ok(())
        };
        let result = session.run(&mut sink, &stop);
        let recorded = Stretch {
            frames,
            seconds: began.elapsed().as_secs_f32(),
            longest_gap: Duration::ZERO,
            size: (usual.0 as usize, usual.1 as usize),
            result,
        };
        let never = AtomicBool::new(false);
        let mut replay = Replay::open(&recording, decoder)?;
        let size = (replay.meta.width, replay.meta.height);
        let began = Instant::now();
        replay.run(
            &mut |_: &YuvFrame| -> squigl_core::Result<()> { Ok(()) },
            &never,
        )?;
        log::debug!("played back in {:?}", began.elapsed());
        Ok((recorded, replay.frames_decoded(), size))
    })();
    let _ = std::fs::remove_file(&recording);
    if let Some((recorded, played, size)) = report.step("record and replay", outcome) {
        report.check(
            "record and replay",
            recorded.result.is_ok()
                && played > 0
                && played + 2 >= u64::from(recorded.frames)
                && size == usual,
            &format!(
                "recorded {} frames, played back {played} at {}x{}",
                recorded.frames, size.0, size.1
            ),
        );
    }

    // squigl quits and starts again with the cable left in.
    drop(session);
    let again = report.step("a second session on the same link", connect(decoder));
    let mut session = match again {
        Some((mut session, took)) => {
            let outcome = stretch(&mut session, first, usual, Duration::from_secs(2), |_| {});
            if let Some(s) = report.step("a second session on the same link", outcome) {
                report.check(
                    "a second session on the same link",
                    s.result.is_ok() && s.frames > 15,
                    &format!("hello after {} ms; {}", took.as_millis(), s.says()),
                );
            }
            Some(session)
        }
        None => None,
    };

    if attended {
        if let Some(live) = &mut session {
            report.say("");
            report.say(">>> Unplug the cable now, wait three seconds, and plug it in again.");
            let outcome = stretch(live, first, usual, Duration::from_secs(60), |_| {});
            match outcome {
                Ok(s) => report.check(
                    "the cable pulled is noticed",
                    matches!(
                        s.result,
                        Err(Error::AccessoryClosed | Error::Usb(_) | Error::StreamStalled(_))
                    ),
                    &s.says(),
                ),
                Err(e) => report.check("the cable pulled is noticed", true, &format!("{e:#}")),
            }
        }
        session = None;
        report.say("     waiting for the phone to come back...");
        let began = Instant::now();
        let mut back = None;
        while back.is_none() && began.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_secs(1));
            back = connect(decoder).ok();
        }
        match back {
            Some((mut live, _)) => {
                let outcome = stretch(&mut live, first, usual, Duration::from_secs(2), |_| {});
                if let Some(s) = report.step("streaming again after the cable is back", outcome) {
                    report.check(
                        "streaming again after the cable is back",
                        s.result.is_ok() && s.frames > 15,
                        &format!(
                            "{} s after it was pulled; {}",
                            began.elapsed().as_secs(),
                            s.says()
                        ),
                    );
                }
                session = Some(live);
            }
            None => report.check(
                "streaming again after the cable is back",
                false,
                "no link within a minute",
            ),
        }

        if let Some(live) = &mut session {
            report.say("");
            report.say(">>> Now close the Squigl camera app on the phone: swipe it away from the recent apps, or force stop it in Settings.");
            let outcome = stretch(live, first, usual, Duration::from_secs(90), |_| {});
            if let Some(s) = report.step("the app closed is noticed", outcome) {
                report.check("the app closed is noticed", s.result.is_err(), &s.says());
            }
            session = None;
            let began = Instant::now();
            match connect(decoder) {
                Ok((mut live, _)) => {
                    let outcome = stretch(&mut live, first, usual, Duration::from_secs(2), |_| {});
                    if let Some(s) =
                        report.step("streaming again after the app was closed", outcome)
                    {
                        report.check(
                            "streaming again after the app was closed",
                            s.result.is_ok() && s.frames > 15,
                            &format!("after {} ms; {}", began.elapsed().as_millis(), s.says()),
                        );
                    }
                }
                // Where a program cannot reset the phone, saying what to do is the
                // right answer.
                Err(e) if matches!(e.downcast_ref::<Error>(), Some(Error::AppNotAnswering)) => {
                    report.check(
                        "the app closed is reported as such",
                        true,
                        &format!("{e:#}"),
                    )
                }
                Err(e) => report.check(
                    "streaming again after the app was closed",
                    false,
                    &format!("{e:#}"),
                ),
            }
        }
    } else {
        report.say("SKIP the cable pulled, the app closed: they need hands (--attended)");
    }
    drop(session);

    let failed = report.failed;
    report.say("");
    report.say(&if failed == 0 {
        "RESULT: all passed".to_string()
    } else {
        format!("RESULT: {failed} failed")
    });
    Ok(failed == 0)
}
