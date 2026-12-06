#!/bin/sh
# The udev rule that lets the person at the computer open a phone in accessory mode
# takes effect for phones plugged in from now on; one already plugged in is looked
# at again. No udev (a container, a chroot): nothing to do.
if command -v udevadm >/dev/null 2>&1; then
    udevadm control --reload-rules >/dev/null 2>&1 || true
    udevadm trigger --subsystem-match=usb --action=change >/dev/null 2>&1 || true
fi
exit 0
