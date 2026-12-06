# Spike S9: the phone over USB as an Android Open Accessory

**Question.** Can squigl get the phone's camera over USB with no Developer options, no
ADB and no network, by putting the phone into accessory mode (AOA) and talking to a
companion app, on Linux and on Windows?

**Status (2026-12-06).** Both halves are written and build. Nothing has run against a
phone yet. The desk research below is from documentation and other projects' reports,
not from hardware.

## What is here

- `android/`: a one-activity app (Kotlin, platform APIs only). Android starts it when
  an accessory with squigl's strings attaches; it opens the accessory, and on the
  host's word runs the back camera into an H.264 encoder and sends each access unit.
- `host/`: a Rust program on `nusb`. It sends the AOA requests (51, 52, 53), waits for
  the phone to come back as `18d1:2d00`/`2d01`, asks for a stream, and reports frame
  rate, bitrate, gaps between frames and ping round trips. `--out FILE.sqrec` writes a
  recording squigl can replay.

Neither is the shape of the real thing: no service, no reconnect, no camera choice.

## Running it (Linux)

```
(cd android && ./gradlew assembleDebug)          # needs an Android SDK; sdk.dir in local.properties
adb install android/app/build/outputs/apk/debug/app-debug.apk   # once; or copy the APK over
(cd host && cargo run --release -- list)         # the phone should be marked "phone?"
(cd host && cargo run --release -- run --seconds 20 --out /tmp/aoa.sqrec)
```

On the phone, a dialog asks whether to open the spike app for the accessory: accept it.
Open the app once beforehand to grant the camera.

Installing with `adb` is only how the spike's APK gets onto the phone; the link itself
uses neither ADB nor Developer options.

## Desk research: what to expect

Sources are the Android kernel and framework sources, Microsoft's WinUSB
documentation, the `nusb` and libusb documentation, and scrcpy's OTG issue thread.

**Linux.**
- The requests go to the phone under its *own* vendor id. A phone in MTP mode, or with
  ADB on, is already open to the logged-in user (systemd's `uaccess` on media players
  and debug interfaces; checked on Fedora 44, not on Ubuntu LTS).
- `18d1:2d00` has neither interface, so it needs a rule of ours:
  `SUBSYSTEM=="usb", ATTR{idVendor}=="18d1", ATTR{idProduct}=="2d0[0-5]", TAG+="uaccess"`.

**Windows: no driver-free path is known.**
- Before the switch, a user-space program needs a WinUSB handle to send the requests.
  A phone bound to the MTP driver gives none. What scrcpy's OTG mode tells people to do
  is replace the phone's driver with WinUSB (Zadig), per phone model, which breaks
  file transfer for it.
- Possible exception, untested: with USB debugging on and an ADB driver installed, the
  requests might pass through the ADB interface's WinUSB handle. Whether the composite
  parent forwards a device-recipient vendor request is the thing to test. It needs
  Developer options, which is what AOA was meant to avoid.
- After the switch, accessory mode carries no Microsoft OS descriptors, so `2d00`
  appears with no driver. An INF needs a signed catalog: Microsoft attestation (EV
  certificate), or a self-signed certificate installed with admin rights (what libwdi
  does).
- Google's USB driver has no accessory ids in its INF and may not be redistributed.
- `nusb` on Windows: WinUSB only, and control transfers go through a claimed
  interface, not the device.

**Android.**
- The accessory stream has no message boundaries (hence the length prefix), and reads
  should be of at least 16 KiB.
- After the app closes the accessory, the host has to do the handshake again.
- With the phone locked since boot, the switch happens but no app is started.

**In a VM.** Pass the phone through by bus and port, not by vendor and product id: the
id changes at the switch.

## To find out

1. Linux, one phone: does the handshake work from MTP mode and from "charging only"?
   Time to re-enumerate; frame rate, bitrate, gaps and round trip at 1080p and at the
   camera's largest size; what happens on unplug, and when the app is killed.
2. Windows (one VM run): what Device Manager shows before and after the switch, and
   which of the routes above gets a WinUSB handle.
