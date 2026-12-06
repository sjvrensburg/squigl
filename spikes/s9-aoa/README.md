# Spike S9: the phone over USB as an Android Open Accessory

**Question.** Can squigl get the phone's camera over USB with no Developer options, no
ADB and no network, by putting the phone into accessory mode (AOA) and talking to a
companion app, on Linux and on Windows?

**Status (2026-12-06).** It works on Linux with no driver, and on Windows 11 with
USB debugging on and one WinUSB driver package for the accessory ids. One phone, one
run on each. The desk research further down is from documentation and other projects'
reports; where the runs bear on it, they agree.

**Answer.** Go on Linux. On Windows a conditional go: squigl's installer has to carry a
signed driver package for `18D1:2D00`/`2D01`, and the phone needs USB debugging on (or
its own driver replaced, per model). That is a decision for the project, not the spike.

## Results on Linux

Galaxy A30s (SM-A307FN, Android 13) on Fedora 44, USB 2 (512-byte packets), USB
debugging on. The camera faced nothing in particular, so the bitrates are an idle
encoder's: they say nothing about how much the link carries.

| | |
|---|---|
| AOA protocol version | 2 |
| Switch to `18d1:2d01` (accessory + ADB) | 0.6 s after request 53 |
| First frame after asking for a stream | 0.6 to 1.1 s |
| 1920x1080, asked 30 fps and 8 Mbit/s | 30.2 fps, 8.1 Mbit/s; gap between frames median 33.4, 95% 39.9, max 42.8 ms |
| 2560x1440, asked 20 Mbit/s | 30.5 fps, 8.2 Mbit/s; gaps median 33.3, 95% 41.2, max 43.2 ms |
| 3840x2160, asked 20 Mbit/s | 32.5 fps, 8.7 Mbit/s; gaps median 33.2, 95% 40.1, max 83.9 ms |
| Ping there and back | median 0.4, 95% 0.8, max 0.9 ms |

- A 20 s recording (`--out`) plays through `squigl-cli --replay` and decodes with
  openh264: the stream is one squigl already reads.
- The requests also work sent through an interface handle (`S9_INTERFACES_ONLY=1`),
  the only way Windows allows.
- With USB debugging on, no udev rule was needed: `uaccess` comes with the debug
  interface, in both modes.
- **With USB debugging off** the phone is one MTP interface (`04e8:6860`, `ff/ff/00`),
  open to the logged-in user, and the switch works from it. It comes back as
  `18d1:2d00`, which the user may not open (`other::r--`): the udev rule below is
  needed, and with it nothing else is. (Streaming in that state was not seen, for want
  of root to add the rule.)
- The app came up by itself each time once "always open for this accessory" had been
  ticked.
- `adb shell svc usb setFunctions mtp` takes the phone out of accessory mode without
  unplugging it (handy for tests; not something the product can use).
- At 3840x2160 the camera's timestamps covered 49 s in 8 s of stream: a jump in the
  clock somewhere, to look at if 4K matters.

Still to do on Linux: a stream with debugging off once the rule is in, "charging
only", a busy picture at a high bitrate, unplugging, and the app killed mid-stream.

## What is here

- `android/`: a one-activity app (Kotlin, platform APIs only). Android starts it when
  an accessory with squigl's strings attaches; it opens the accessory, and on the
  host's word runs the back camera into an H.264 encoder and sends each access unit.
- `host/`: a Rust program on `nusb`. It sends the AOA requests (51, 52, 53; `switch`
  does only that, reporting every route it tries), waits for
  the phone to come back as `18d1:2d00`/`2d01`, asks for a stream, and reports frame
  rate, bitrate, gaps between frames and ping round trips. `--out FILE.sqrec` writes a
  recording squigl can replay.

- `windows/`: the probe for the test VM. `probe.ps1` runs in Windows; `vm_probe.py`
  runs it from the Linux host.

Neither half is the shape of the real thing: no service, no reconnect, no camera choice.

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

## The Windows run

One run in the test VM (`squigl-win11`), driven from the host through the QEMU guest
agent; nothing is typed in Windows.

```
# In host/, on Windows (or its CI): RUSTFLAGS="-C target-feature=+crt-static" cargo build --release
# then put s9-aoa-host.exe and windows/probe.ps1 in one directory, here /tmp/s9-probe.
python3 windows/vm_probe.py /tmp/s9-probe --list-only   # a rehearsal: no phone, changes nothing
python3 windows/vm_probe.py /tmp/s9-probe               # the run; the log lands in /tmp/s9-probe
```

With the phone plugged in, in its everyday mode, USB debugging on, the spike app
installed. `probe.ps1` then, logging what Windows shows for the phone at each step:

1. sends the AOA requests through every interface WinUSB already holds (the hope: the
   ADB interface, which adbd's own Microsoft OS descriptor gives to WinUSB);
2. waits for `18D1:2D01` and tries to stream with whatever driver Windows found;
3. if that fails, installs a WinUSB package for the accessory ids, signed with a
   certificate made on the spot and trusted on that machine only (what Zadig does,
   with inbox tools: `New-SelfSignedCertificate`, `New-FileCatalog`, `pnputil`), and
   tries again;
4. is run once more with `-Remove` to take the package and certificate out.

What it does not try: a phone with USB debugging off. There the phone's own MTP driver
would have to be replaced, per model, and scrcpy's users already show that this works
and what it costs.

## Results on Windows

Windows 11 Enterprise (build 26300, Secure Boot on) in a KVM guest, the same phone
passed through, USB debugging on. The whole log is `windows/s9-probe.log`.

- **Before the switch** Windows binds the phone by itself: MTP to interface 0, a serial
  port to 1 and 2, and **WinUSB to the ADB interface** (Android's own Microsoft OS
  descriptor asks for it). No driver was installed by anyone.
- **The switch works with those drivers**: requests 51, 52 and 53 sent through the ADB
  interface's WinUSB handle reach the device (AOA version 2), and Windows sees
  `18D1:2D01` a second later.
- **After the switch** the accessory interface (`USB\VID_18D1&PID_2D01&MI_00`) has no
  driver ("failed install"); the ADB interface beside it has WinUSB again. No stream.
- **With a WinUSB package for the accessory ids** (an INF that includes the inbox
  `winusb.inf`, a catalog from `New-FileCatalog`, signed with a certificate made on the
  spot and put in the machine's Root and TrustedPublisher stores; `pnputil /add-driver
  /install`, as admin) the interface binds at once and the stream runs: 30.2 fps, gaps
  median 33.5, 95% 39.4, max 43.8 ms, ping median 0.6 ms. Secure Boot does not mind: no
  new kernel code is involved.
- The package and certificate came out again cleanly (`probe.ps1 -Remove`).

**With USB debugging off** (a second run, `windows/s9-probe-debugging-off.log`; the
phone's setting was changed over adb, and the run's order is untidy because the phone
began it in accessory mode): Windows gives the whole phone, now not a composite
device, to its MTP driver (`WUDFWpdMtp`, `wpdmtp.inf`), and nothing can be claimed
("incompatible driver is installed for this device"): the requests cannot be sent. The
accessory without ADB, `USB\VID_18D1&PID_2D00`, also has no driver until the package
is installed, which then binds to it.

Is there another way in with debugging off? Not one worth shipping, as far as could be
found (2026-12-06):

- Google's own Android Auto head unit emulator uses AOA on Windows and says it "might
  require installation of the WinUSB driver against your mobile device"
  (developer.android.com/training/cars/testing/dhu). scrcpy's OTG mode, made for
  debugging-off phones, is got working on Windows by replacing the phone's driver with
  Zadig (Genymobile/scrcpy#3654, #5745).
- The hub's `IOCTL_USB_GET_DESCRIPTOR_FROM_NODE_CONNECTION` overwrites the request type
  and number (Microsoft's `USB_DESCRIPTOR_REQUEST` page): only descriptor reads.
- UsbDk has had no release since 2020, libusb proposes dropping it (libusb#1804), and
  it is reported to hang Windows 11 24H2 at boot (daynix/UsbDk#134). libusb's wiki
  calls libusb-win32's filter mode "not good".
- Replacing the phone's own driver with WinUSB works, per phone model, as admin, and
  takes file transfer away from that phone on that PC. A package that matched every
  MTP interface instead would take it from every phone and camera.

What this leaves for a product on Windows:

1. A driver package for the accessory ids in the installer. The ids are Google's and
   the same for every phone, so it is one package. Signed properly (an EV certificate
   and Microsoft's attestation) it installs without a trust question; signed with our
   own certificate the installer must add that certificate to the machine's trust
   stores, as admin, which is what Zadig does and what some people will rightly refuse.
2. USB debugging on the phone, for the switch. Without it nothing on the phone has
   WinUSB, and the MTP driver would have to be replaced per phone model. So on Windows
   AOA removes the `adb` program and the network path, but not Developer options.
3. Not tested: `18D1:2D00` (debugging off after the switch, which cannot happen by
   route 2 anyway), other phones, Windows 10, a real machine instead of a guest.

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
