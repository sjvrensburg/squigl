//! The link over USB: putting a phone into accessory mode (the Android Open
//! Accessory handshake) and its two bulk endpoints as a [`LinkReader`] and
//! [`LinkWriter`], on `nusb`.
//!
//! The handshake is three vendor requests to the phone *in its everyday mode*: 51
//! (which AOA version, if any), 52 six times (the strings Android matches an app's
//! accessory filter against) and 53 (go). The phone then drops off the bus and
//! comes back as Google's `18d1:2d00` (or `2d01`, with ADB beside it), interface 0
//! being the accessory.
//!
//! What each system needs (spike S9, `spikes/s9-aoa`):
//! - Linux: nothing to send the requests (a phone is open to the logged-in user),
//!   and a `uaccess` udev rule for `18d1:2d0[0-5]` to open what comes back.
//! - Windows: a program reaches a device only through WinUSB, so the requests go
//!   through the phone's ADB interface, which Windows gives to WinUSB by itself
//!   when USB debugging is on; and the accessory interface needs a WinUSB driver
//!   package, which squigl's installer carries.

use super::{LinkReader, LinkWriter};
use crate::error::{Error, Result};
use nusb::descriptors::TransferType;
use nusb::transfer::{
    Bulk, ControlIn, ControlOut, ControlType, Direction, In, Out, Recipient, TransferError,
};
use nusb::{DeviceInfo, Endpoint, Interface, MaybeFuture};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Google's vendor id, which every phone takes in accessory mode.
pub const ACCESSORY_VENDOR: u16 = 0x18d1;
/// Accessory, and accessory with ADB (`2d02`..=`2d05` add the audio AOA 2 dropped).
pub const ACCESSORY_PRODUCTS: std::ops::RangeInclusive<u16> = 0x2d00..=0x2d05;

/// What the phone is told the accessory is: manufacturer, model, description,
/// version, URI, serial. Android starts the app whose `accessory_filter.xml` has
/// the first two and the fourth, and offers the URI when no app has.
pub const IDENTITY: [&str; 6] = [
    "squigl",
    "squigl",
    "squigl on the computer",
    "1",
    "https://github.com/sjvrensburg/squigl#the-phone-app",
    "squigl",
];

const GET_PROTOCOL: u8 = 51;
const SEND_STRING: u8 = 52;
const START: u8 = 53;

const CONTROL_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the phone has to come back as an accessory (it took 0.6 s in S9).
const SWITCH_TIMEOUT: Duration = Duration::from_secs(10);
/// A multiple of every bulk packet size, and of the 16 KiB Android's driver reads.
const READ_SIZE: usize = 64 * 1024;
/// Reads kept in flight.
const READS: usize = 4;
/// Messages to the phone are a few bytes and its app reads all the time.
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);

fn usb(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Usb(format!("{what}: {e}"))
}

fn is_accessory(d: &DeviceInfo) -> bool {
    d.vendor_id() == ACCESSORY_VENDOR && ACCESSORY_PRODUCTS.contains(&d.product_id())
}

/// A device that looks like a phone in its everyday mode: an MTP or PTP interface
/// (still image class, or Android's vendor-specific MTP) or an ADB one.
fn looks_like_a_phone(d: &DeviceInfo) -> bool {
    d.interfaces().any(|i| {
        matches!(
            (i.class(), i.subclass(), i.protocol()),
            (0x06, 0x01, _) | (0xff, 0xff, 0x00) | (0xff, 0x42, _)
        )
    })
}

fn name(d: &DeviceInfo) -> String {
    format!(
        "{:04x}:{:04x} {}",
        d.vendor_id(),
        d.product_id(),
        d.product_string().unwrap_or("?")
    )
}

fn devices() -> Result<Vec<DeviceInfo>> {
    Ok(nusb::list_devices()
        .wait()
        .map_err(|e| usb("listing USB devices", e))?
        .collect())
}

/// One way of getting control requests to the phone: the device itself, or an
/// interface of it (all Windows offers, and only where WinUSB is the driver).
enum Route {
    #[cfg(not(windows))]
    Device(nusb::Device),
    Interface(Interface),
}

impl Route {
    fn read(&self, request: u8, length: u16) -> std::result::Result<Vec<u8>, TransferError> {
        let data = ControlIn {
            control_type: ControlType::Vendor,
            recipient: Recipient::Device,
            request,
            value: 0,
            index: 0,
            length,
        };
        match self {
            #[cfg(not(windows))]
            Route::Device(d) => d.control_in(data, CONTROL_TIMEOUT).wait(),
            Route::Interface(i) => i.control_in(data, CONTROL_TIMEOUT).wait(),
        }
    }

    fn write(
        &self,
        request: u8,
        index: u16,
        data: &[u8],
    ) -> std::result::Result<(), TransferError> {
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
            Route::Device(d) => d.control_out(data, CONTROL_TIMEOUT).wait(),
            Route::Interface(i) => i.control_out(data, CONTROL_TIMEOUT).wait(),
        }
    }

    /// Requests 51, 52 x6, 53. `Ok(false)`: it answered, and does not do AOA.
    fn switch(&self) -> std::result::Result<bool, TransferError> {
        let version = self.read(GET_PROTOCOL, 2)?;
        if version.first().copied().unwrap_or(0) == 0 {
            return Ok(false);
        }
        for (index, text) in IDENTITY.iter().enumerate() {
            let mut data = text.as_bytes().to_vec();
            data.push(0);
            self.write(SEND_STRING, index as u16, &data)?;
        }
        self.write(START, 0, &[])?;
        Ok(true)
    }
}

/// An open link.
pub struct Link {
    pub reader: Box<dyn LinkReader>,
    pub writer: Box<dyn LinkWriter>,
    /// Whether this call put the phone into accessory mode, so that Android has
    /// just started the app. When the phone was an accessory already, the app is
    /// whatever state the last session left it in, or gone.
    pub fresh: bool,
}

/// Sends the handshake to `phone` by every route there is. `Ok(false)` when none
/// took it.
fn switch_to_accessory(phone: &DeviceInfo) -> Result<bool> {
    let device = match phone.open().wait() {
        Ok(d) => d,
        Err(e) => {
            log::debug!("{}: not opened: {e}", name(phone));
            return Ok(false);
        }
    };
    #[cfg(not(windows))]
    match Route::Device(device.clone()).switch() {
        Ok(true) => return Ok(true),
        Ok(false) => {
            log::debug!("{}: no accessory mode", name(phone));
            return Ok(false);
        }
        Err(e) => log::debug!("{}: through the device: {e}", name(phone)),
    }
    for number in phone.interfaces().map(|i| i.interface_number()) {
        let interface = match device.claim_interface(number).wait() {
            Ok(i) => i,
            Err(e) => {
                log::debug!("{} interface {number}: not claimed: {e}", name(phone));
                continue;
            }
        };
        match Route::Interface(interface).switch() {
            Ok(true) => return Ok(true),
            Ok(false) => return Ok(false),
            Err(e) => log::debug!("{} interface {number}: {e}", name(phone)),
        }
    }
    Ok(false)
}

/// Whether a phone in accessory mode is plugged in.
pub fn accessory_present() -> bool {
    devices().is_ok_and(|all| all.iter().any(is_accessory))
}

/// Takes a phone out of accessory mode with a USB reset, for when the link is up
/// and nobody answers on it: the app was closed or replaced while the phone stayed
/// an accessory, and Android starts the app only when an accessory *appears*
/// (sending the handshake a second time does nothing). The phone comes back in its
/// everyday mode, and [`connect`] starts over. `Ok(false)` when there was no
/// accessory to reset, or where a program cannot reset a device (Windows: there
/// the person opens the app, or unplugs the cable and plugs it in again).
pub fn reset_accessory() -> Result<bool> {
    #[cfg(windows)]
    {
        Ok(false)
    }
    #[cfg(not(windows))]
    {
        let Some(accessory) = devices()?.into_iter().find(is_accessory) else {
            return Ok(false);
        };
        let device = accessory
            .open()
            .wait()
            .map_err(|e| Error::UsbAccess(e.to_string()))?;
        // The reset succeeds by the device going away, which is reported as an error.
        if let Err(e) = device.reset().wait() {
            log::debug!("resetting {}: {e}", name(&accessory));
        }
        let began = Instant::now();
        while began.elapsed() < SWITCH_TIMEOUT {
            if !devices()?.iter().any(is_accessory) {
                // Give the phone a moment to settle into its everyday mode.
                std::thread::sleep(Duration::from_millis(500));
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(false)
    }
}

/// Finds a phone on USB, puts it into accessory mode if it is not in it already,
/// and opens the link. `Ok(None)` when `stop` was set while waiting.
///
/// [`Error::NoUsbPhone`] when nothing that looks like a phone is plugged in,
/// [`Error::UsbSwitchRefused`] when one is but would not switch (on Windows: USB
/// debugging is off), [`Error::UsbAccess`] when the accessory is there and cannot
/// be opened (Linux: the udev rule; Windows: the driver).
pub fn connect(stop: &AtomicBool) -> Result<Option<Link>> {
    let all = devices()?;
    let already = all.iter().find(|d| is_accessory(d));
    let fresh = already.is_none();
    let accessory = match already {
        Some(d) => {
            log::debug!("{}: already an accessory", name(d));
            d.clone()
        }
        None => {
            let phones: Vec<&DeviceInfo> = all.iter().filter(|d| looks_like_a_phone(d)).collect();
            if phones.is_empty() {
                return Err(Error::NoUsbPhone);
            }
            let asked = Instant::now();
            let mut switched = None;
            for phone in &phones {
                if switch_to_accessory(phone)? {
                    switched = Some(name(phone));
                    break;
                }
            }
            let Some(switched) = switched else {
                return Err(Error::UsbSwitchRefused(
                    phones
                        .iter()
                        .map(|p| name(p))
                        .collect::<Vec<_>>()
                        .join(", "),
                ));
            };
            loop {
                if stop.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                if let Some(d) = devices()?.into_iter().find(is_accessory) {
                    log::info!(
                        "{switched} is an accessory after {} ms",
                        asked.elapsed().as_millis()
                    );
                    break d;
                }
                if asked.elapsed() > SWITCH_TIMEOUT {
                    return Err(Error::Usb(format!(
                        "{switched} took the accessory requests but did not come back \
                         within {SWITCH_TIMEOUT:?}"
                    )));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };

    // The device appears before the system has set its permissions (udev) or bound
    // its driver (Windows): give it a moment.
    let opening = Instant::now();
    let interface = loop {
        let attempt = accessory
            .open()
            .wait()
            .and_then(|device| device.claim_interface(0).wait().map(|i| (device, i)));
        match attempt {
            Ok((_, interface)) => break interface,
            Err(e) if opening.elapsed() < Duration::from_secs(3) => {
                log::debug!("opening the accessory: {e}; trying again");
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(Error::UsbAccess(e.to_string())),
        }
    };

    let (mut address_in, mut address_out, mut packet) = (None, None, 512usize);
    for alt in interface.descriptors() {
        for ep in alt
            .endpoints()
            .filter(|e| e.transfer_type() == TransferType::Bulk)
        {
            match ep.direction() {
                Direction::In => address_in = Some(ep.address()),
                Direction::Out => {
                    address_out = Some(ep.address());
                    packet = ep.max_packet_size();
                }
            }
        }
    }
    let (Some(address_in), Some(address_out)) = (address_in, address_out) else {
        return Err(Error::Usb(
            "the accessory interface has no pair of bulk endpoints".into(),
        ));
    };
    let reader = interface
        .endpoint::<Bulk, In>(address_in)
        .map_err(|e| usb("the accessory's IN endpoint", e))?;
    let writer = interface
        .endpoint::<Bulk, Out>(address_out)
        .map_err(|e| usb("the accessory's OUT endpoint", e))?;
    Ok(Some(Link {
        reader: Box::new(UsbReader { endpoint: reader }),
        writer: Box::new(UsbWriter {
            endpoint: writer,
            packet,
        }),
        fresh,
    }))
}

fn transfer_error(e: TransferError) -> Error {
    match e {
        TransferError::Disconnected => Error::AccessoryClosed,
        other => Error::Usb(other.to_string()),
    }
}

struct UsbReader {
    endpoint: Endpoint<Bulk, In>,
}

impl LinkReader for UsbReader {
    fn read(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        while self.endpoint.pending() < READS {
            let buffer = self.endpoint.allocate(READ_SIZE);
            self.endpoint.submit(buffer);
        }
        let Some(done) = self.endpoint.wait_next_complete(timeout) else {
            return Ok(None);
        };
        done.status.map_err(transfer_error)?;
        let bytes = done.buffer[..done.actual_len].to_vec();
        self.endpoint.submit(done.buffer);
        Ok(Some(bytes))
    }
}

struct UsbWriter {
    endpoint: Endpoint<Bulk, Out>,
    /// The endpoint's packet size.
    packet: usize,
}

impl UsbWriter {
    fn transfer(&mut self, bytes: Vec<u8>) -> Result<()> {
        self.endpoint.submit(bytes.into());
        match self.endpoint.wait_next_complete(WRITE_TIMEOUT) {
            Some(done) => done.status.map_err(transfer_error),
            None => {
                // Nobody is reading at the other end (the app is not up yet): take
                // it back, or it would go out ahead of the next write.
                self.endpoint.cancel_all();
                let _ = self.endpoint.wait_next_complete(WRITE_TIMEOUT);
                Err(Error::AccessoryTimeout(WRITE_TIMEOUT))
            }
        }
    }
}

impl LinkWriter for UsbWriter {
    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.transfer(bytes.to_vec())?;
        // A transfer that ends on a full packet is not over as far as the phone's
        // read is concerned: an empty packet ends it.
        if !bytes.is_empty() && bytes.len().is_multiple_of(self.packet) {
            self.transfer(Vec::new())?;
        }
        Ok(())
    }
}
