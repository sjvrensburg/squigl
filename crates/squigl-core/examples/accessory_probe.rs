//! The accessory link against a real phone: switch it, say what it has, stream a
//! few seconds, try its zoom and torch. `SIZE` is `WxH` or `max`.
//!
//! ```text
//! cargo run --release -p squigl-core --example accessory_probe -- [SIZE] [SECONDS] [RECORDING]
//! ```

use squigl_core::accessory::wire::Start;
use squigl_core::accessory::AccessorySession;
use squigl_core::decode::Backend;
use squigl_core::decode::YuvFrame;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut args = std::env::args().skip(1);
    let size = args.next().unwrap_or_else(|| "1920x1080".into());
    let seconds: u64 = args.next().map_or(Ok(6), |s| s.parse())?;
    let recording = args.next();

    let stop = Arc::new(AtomicBool::new(false));
    let began = Instant::now();
    let backend = Backend::default();
    let mut session = AccessorySession::connect_usb(backend, &stop)?.expect("not stopped");
    println!("hello after {} ms", began.elapsed().as_millis());
    let hello = session.hello().clone();
    println!(
        "{} (API {}), app {}",
        hello.device, hello.android, hello.app
    );
    for camera in &hello.cameras {
        println!(
            "  camera {} {:?} zoom {:?} torch {} sizes {:?}",
            camera.id, camera.lens, camera.zoom, camera.torch, camera.sizes
        );
    }
    let camera = hello.cameras.first().ok_or("the phone lists no camera")?;
    let (width, height) = if size == "max" {
        *camera
            .sizes
            .iter()
            .find(|&&(w, h)| backend.fits(w, h))
            .ok_or("no size the decoder takes")?
    } else {
        let (w, h) = size.split_once('x').ok_or("SIZE is WxH or max")?;
        (w.parse()?, h.parse()?)
    };
    let asked = Instant::now();
    let meta = session
        .start(
            &Start {
                camera: camera.id.clone(),
                width,
                height,
                fps: 30,
                bitrate: 8_000_000,
            },
            &stop,
        )?
        .expect("not stopped");
    println!(
        "started {}x{} after {} ms: {:?}",
        meta.width,
        meta.height,
        asked.elapsed().as_millis(),
        session.control().state()
    );
    if let Some(path) = recording {
        session.record_to(std::fs::File::create(path)?)?;
    }

    let control = session.control();
    let zoom = camera.zoom;
    let torch = camera.torch;
    let stopper = stop.clone();
    let driver = std::thread::spawn(move || {
        let step = Duration::from_secs(seconds) / 4;
        std::thread::sleep(step);
        if let Some((_, most)) = zoom {
            control.set_zoom(most.min(2.0)).expect("zoom");
        }
        if torch {
            control.set_torch(true).expect("torch");
        }
        std::thread::sleep(step);
        println!("after zoom and torch on: {:?}", control.state());
        control.set_zoom(0.0).expect("zoom");
        control.set_torch(false).expect("torch");
        std::thread::sleep(step);
        println!("after zoom out and torch off: {:?}", control.state());
        std::thread::sleep(step);
        stopper.store(true, Ordering::Relaxed);
    });

    let mut frames = 0u32;
    let mut first = None;
    let mut last = Instant::now();
    let mut longest = Duration::ZERO;
    let mut sink = |frame: &YuvFrame| -> squigl_core::Result<()> {
        if first.is_none() {
            first = Some(asked.elapsed());
            println!(
                "first frame {}x{} after {:?}",
                frame.width,
                frame.height,
                asked.elapsed()
            );
        } else {
            longest = longest.max(last.elapsed());
        }
        last = Instant::now();
        frames += 1;
        Ok(())
    };
    let running = Instant::now();
    let result = session.run(&mut sink, &stop);
    driver.join().expect("driver");
    println!(
        "{frames} frames in {:.1} s ({:.1} fps), longest gap {longest:?}: {result:?}",
        running.elapsed().as_secs_f32(),
        frames as f32 / running.elapsed().as_secs_f32()
    );
    result?;
    Ok(())
}
