use std::io;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Nothing on USB looks like a phone.
    #[error("no phone found on USB: plug it in with a cable that carries data, and unlock it")]
    NoUsbPhone,

    /// A phone is plugged in, but the requests that put it into accessory mode
    /// could not be sent to it. On Windows that is USB debugging being off.
    #[error("the phone ({0}) could not be switched to accessory mode")]
    UsbSwitchRefused(String),

    /// The phone is in accessory mode and may not be opened: on Linux the udev rule
    /// is missing, on Windows the accessory's driver.
    #[error("the phone is ready but this computer may not open it: {0}")]
    UsbAccess(String),

    /// The phone is in accessory mode and its app is not there to answer, and this
    /// system cannot reset the phone to have Android start it again (Windows).
    #[error("the phone is connected but the Squigl camera app is not answering: open it on the phone, or unplug the cable and plug it in again")]
    AppNotAnswering,

    /// Any other USB failure.
    #[error("USB: {0}")]
    Usb(String),

    /// The accessory link ([`crate::accessory`]) carried something that is not its
    /// protocol.
    #[error("unexpected data from the phone's app: {0}")]
    AccessoryProtocol(String),

    /// The phone's app answered a request with a refusal; `code` is the protocol's
    /// (`camera-in-use`, `no-such-camera`, `permission`, ...).
    #[error("the phone's app could not do that: {message}")]
    PhoneRefused { code: String, message: String },

    /// The phone's app did not answer in time (not open, or waiting on a prompt).
    #[error("the phone's app did not answer within {0:?}")]
    AccessoryTimeout(std::time::Duration),

    /// The accessory link went away (unplugged, or the app closed it).
    #[error("the phone's app closed the link")]
    AccessoryClosed,

    #[error("video stream stalled: no data from the phone for {0:?}")]
    StreamStalled(std::time::Duration),

    #[error("the phone restarted the video stream at {width}x{height}; reconnect to pick up the new size")]
    StreamResized { width: u32, height: u32 },

    #[error("H.264 decode error: {0}")]
    Decode(String),

    /// A [`crate::sink::FrameSink`] failed; the message names the sink.
    #[error("{0}")]
    Sink(String),

    /// A [`crate::replay`] recording could not be read or written; the message says
    /// what.
    #[error("{0}")]
    Recording(String),

    #[error(transparent)]
    Io(#[from] io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
