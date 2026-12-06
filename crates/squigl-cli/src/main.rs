//! squigl-cli: an Android phone's camera as a V4L2 webcam (`/dev/videoN`). V4L2 is
//! Linux's, so the CLI is too; elsewhere it builds (a workspace build works on every
//! OS) and does only what needs no V4L2: listing the cameras of the phone on USB and
//! the self-test of that link (`--usb-selftest`). The window, `squigl`, runs
//! everywhere.

#[cfg(target_os = "linux")]
mod linux;
mod usb;
#[cfg(target_os = "linux")]
mod webrtc_server;

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    linux::main()
}

/// The phone over USB, as far as it goes without a V4L2 device to stream to.
#[cfg(not(target_os = "linux"))]
#[derive(clap::Parser, Debug)]
#[command(name = "squigl-cli", version)]
struct Args {
    /// List the cameras and sizes of the phone on USB.
    #[arg(long)]
    list_sizes: bool,

    /// Check the USB link against the phone plugged in: one PASS or FAIL line a
    /// check.
    #[arg(long)]
    usb_selftest: bool,

    /// With --usb-selftest: also the checks that need hands (the cable pulled, the
    /// app closed).
    #[arg(long, requires = "usb_selftest")]
    attended: bool,

    /// With --usb-selftest: write the lines to FILE as well.
    #[arg(long, value_name = "FILE", requires = "usb_selftest")]
    selftest_log: Option<std::path::PathBuf>,
}

#[cfg(not(target_os = "linux"))]
fn main() -> anyhow::Result<()> {
    use clap::Parser;
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args = Args::parse();
    let decoder = squigl_core::decode::Backend::default();
    if args.usb_selftest {
        let passed = usb::selftest(decoder, args.selftest_log.as_deref(), args.attended)?;
        std::process::exit(if passed { 0 } else { 1 });
    }
    if args.list_sizes {
        return usb::list_sizes(decoder);
    }
    eprintln!(
        "squigl-cli exposes the phone as a V4L2 webcam, which only Linux has; here it \
         has --list-sizes and --usb-selftest. Use the window, squigl, on this system."
    );
    std::process::exit(2);
}
