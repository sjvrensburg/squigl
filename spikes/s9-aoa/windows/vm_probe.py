#!/usr/bin/env python3
"""Spike S9: run the Windows probe in the test VM from the Linux host, in one go.

    vm_probe.py DIR [--list-only] [--keep-running] [--no-remove]
    vm_probe.py DIR --selftest squigl-cli.exe      the CLI's --usb-selftest instead
    vm_probe.py DIR --installer setup.exe          the installer: in, self-test, out
                                                   (DIR holds installer_check.ps1)

DIR holds `s9-aoa-host.exe` (the host built for Windows, see the README) and
`probe.ps1`. The script starts the VM if it is off, copies both in through the QEMU
guest agent, hands the phone over, runs the probe, fetches its log to DIR, takes the
spike's driver out of Windows again, gives the phone back and shuts the VM down if it
started it.

The phone changes its USB id when it switches to accessory mode, which drops it out
of the VM, so a watcher re-attaches whatever id it has for as long as the probe runs.

Needs: membership of the `libvirt` group (no prompts), the guest agent in the VM.
"""

import argparse
import base64
import json
import pathlib
import re
import subprocess
import sys
import tempfile
import threading
import time

URI = "qemu:///system"
GUEST_DIR = "C:\\s9"
CHUNK = 48 * 1024
ACCESSORY = re.compile(r"^18d1:2d0[0-5]$")


def virsh(*args, check=True, timeout=120):
    return subprocess.run(
        ["virsh", "-c", URI, *args], capture_output=True, text=True, check=check, timeout=timeout
    )


class Guest:
    def __init__(self, name):
        self.name = name

    def agent(self, execute, timeout=30, **arguments):
        command = json.dumps({"execute": execute, "arguments": arguments})
        done = virsh("qemu-agent-command", self.name, command, "--timeout", str(timeout), check=False)
        if done.returncode != 0:
            raise RuntimeError(f"{execute}: {done.stderr.strip()}")
        return json.loads(done.stdout).get("return")

    def state(self):
        return virsh("domstate", self.name).stdout.strip()

    def wait_for_agent(self, seconds=300):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            try:
                self.agent("guest-ping", timeout=5)
                return
            except (RuntimeError, subprocess.TimeoutExpired):
                time.sleep(3)
        raise RuntimeError("the guest agent did not answer")

    def run(self, path, args, seconds=600):
        """Runs a program in the guest; returns (exit code, stdout, stderr)."""
        pid = self.agent("guest-exec", path=path, arg=args, **{"capture-output": True})["pid"]
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            status = self.agent("guest-exec-status", pid=pid)
            if status["exited"]:
                text = lambda key: base64.b64decode(status.get(key, "")).decode("utf-8", "replace")
                return status.get("exitcode"), text("out-data"), text("err-data")
            time.sleep(1)
        raise RuntimeError(f"{path} was still running after {seconds} s")

    def put(self, local, remote):
        handle = self.agent("guest-file-open", path=remote, mode="wb")
        try:
            data = pathlib.Path(local).read_bytes()
            for at in range(0, len(data), CHUNK):
                self.agent(
                    "guest-file-write",
                    handle=handle,
                    **{"buf-b64": base64.b64encode(data[at : at + CHUNK]).decode()},
                )
        finally:
            self.agent("guest-file-close", handle=handle)

    def get(self, remote):
        handle = self.agent("guest-file-open", path=remote, mode="rb")
        data = b""
        try:
            while True:
                part = self.agent("guest-file-read", handle=handle, count=CHUNK)
                data += base64.b64decode(part["buf-b64"])
                if part["eof"]:
                    return data
        finally:
            self.agent("guest-file-close", handle=handle)


def phone_id(vendor):
    """The phone's present `vendor:product`, in either of its modes, or None."""
    for line in subprocess.run(["lsusb"], capture_output=True, text=True).stdout.splitlines():
        found = re.search(r"ID ([0-9a-f]{4}:[0-9a-f]{4})", line)
        if found and (found[1].startswith(vendor + ":") or ACCESSORY.match(found[1])):
            return found[1]
    return None


class PhoneHandover(threading.Thread):
    """Keeps the phone attached to the VM across its changes of id."""

    def __init__(self, name, vendor):
        super().__init__(daemon=True)
        self.name_, self.vendor = name, vendor
        self.attached = None
        self.stop = threading.Event()

    def hostdev(self, usb_id, action):
        vendor, product = usb_id.split(":")
        with tempfile.NamedTemporaryFile("w", suffix=".xml") as xml:
            xml.write(
                "<hostdev mode='subsystem' type='usb' managed='yes'><source>"
                f"<vendor id='0x{vendor}'/><product id='0x{product}'/></source></hostdev>"
            )
            xml.flush()
            done = virsh(f"{action}-device", self.name_, xml.name, "--live", check=False)
        print(f"[usb] {action} {usb_id}: {(done.stdout + done.stderr).strip()}", flush=True)
        return done.returncode == 0

    def step(self):
        present = phone_id(self.vendor)
        if present == self.attached:
            return
        if self.attached:
            self.hostdev(self.attached, "detach")
            self.attached = None
        if present and self.hostdev(present, "attach"):
            self.attached = present

    def run(self):
        while not self.stop.is_set():
            self.step()
            time.sleep(0.3)

    def release(self):
        self.stop.set()
        self.join()
        if self.attached:
            self.hostdev(self.attached, "detach")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("dir", type=pathlib.Path)
    parser.add_argument("--name", default="squigl-win11")
    parser.add_argument("--vendor", default="04e8", help="the phone's USB vendor id (Samsung's)")
    parser.add_argument("--list-only", action="store_true", help="no phone, no changes: a rehearsal")
    parser.add_argument("--keep-running", action="store_true", help="leave the VM up afterwards")
    parser.add_argument("--no-remove", action="store_true", help="leave the spike's driver in")
    parser.add_argument(
        "--selftest",
        type=pathlib.Path,
        metavar="EXE",
        help="run this squigl-cli.exe's --usb-selftest (with the driver in) instead of the probe",
    )
    parser.add_argument(
        "--installer",
        type=pathlib.Path,
        metavar="SETUP",
        help="install this, run the installed squigl-cli's self-test, uninstall",
    )
    options = parser.parse_args()

    exe, script = options.dir / "s9-aoa-host.exe", options.dir / "probe.ps1"
    if options.selftest:
        exe = options.selftest
    if options.installer:
        exe, script = options.installer, options.dir / "installer_check.ps1"
    for needed in (exe, script):
        if not needed.exists():
            sys.exit(f"{needed} is missing")
    if not options.list_only and not phone_id(options.vendor):
        sys.exit("no phone on USB (see lsusb, and --vendor)")

    guest = Guest(options.name)
    started_here = guest.state() != "running"
    if started_here:
        print("starting the VM…", flush=True)
        virsh("start", options.name)
    guest.wait_for_agent()
    print("the guest agent answers", flush=True)

    powershell = "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"
    probe = [
        "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
        "-File", f"{GUEST_DIR}\\{script.name}",
    ]  # fmt: skip
    handover = None
    try:
        guest.run("C:\\Windows\\System32\\cmd.exe", ["/c", "mkdir", GUEST_DIR])
        guest.put(exe, f"{GUEST_DIR}\\{exe.name}")
        guest.put(script, f"{GUEST_DIR}\\{script.name}")
        print("files copied in", flush=True)

        if not options.list_only:
            # The host's adb server would hold the phone.
            subprocess.run(["adb", "kill-server"], capture_output=True)
            handover = PhoneHandover(options.name, options.vendor)
            handover.step()
            handover.start()
            time.sleep(15)  # Windows meets the phone

        if options.installer:
            mode = ["-Setup", f"{GUEST_DIR}\\{exe.name}"]
        elif options.selftest:
            mode = ["-SelfTest", f"{GUEST_DIR}\\{exe.name}"]
        else:
            mode = ["-ListOnly"] if options.list_only else []
        code, out, err = guest.run(powershell, probe + mode)
        print(f"probe exit code {code}\n{out}{err}", flush=True)
        made = "installer-check.log" if options.installer else "s9-probe.log"
        log = guest.get(f"{GUEST_DIR}\\{made}")
        name = "selftest-windows.log" if options.selftest else made
        target = options.dir / ("s9-rehearsal.log" if options.list_only else name)
        target.write_bytes(log)
        print(f"log: {target}", flush=True)

        if not options.list_only and not options.no_remove and not options.installer:
            code, out, err = guest.run(powershell, probe + ["-Remove"])
            print(f"removal exit code {code}\n{out}{err}", flush=True)
            (options.dir / "s9-remove.log").write_bytes(guest.get(f"{GUEST_DIR}\\s9-probe.log"))
    finally:
        if handover:
            handover.release()
        if started_here and not options.keep_running:
            print("shutting the VM down…", flush=True)
            virsh("shutdown", options.name, check=False)


if __name__ == "__main__":
    main()
