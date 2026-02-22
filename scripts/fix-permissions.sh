#!/usr/bin/env bash
# Grant read access to all connected USB Billboard devices (class 0x11).
#
# Useful when udev rules (dist/99-billboard.rules) can't be installed
# easily, e.g. on NixOS where /etc/udev/rules.d is declaratively managed.
# Running billboardd as root breaks desktop notifications (D-Bus session
# bus rejects UID mismatch), so this script chmods the device nodes so
# billboardd can run as a regular user.
#
# Must be re-run each time a new Billboard device is plugged in.
#
# Usage: sudo ./scripts/fix-permissions.sh

set -euo pipefail

user="${SUDO_USER:-${USER}}"

found=0
for dev in /sys/bus/usb/devices/*/bDeviceClass; do
    class=$(cat "$dev" 2>/dev/null) || continue
    if [ "$class" = "11" ]; then
        busnum=$(cat "$(dirname "$dev")/busnum" 2>/dev/null) || continue
        devnum=$(cat "$(dirname "$dev")/devnum" 2>/dev/null) || continue
        devnode=$(printf '/dev/bus/usb/%03d/%03d' "$busnum" "$devnum")
        if [ -e "$devnode" ]; then
            chmod 0666 "$devnode"
            echo "fixed: $devnode ($(basename "$(dirname "$dev")"))"
            found=$((found + 1))
        fi
    fi
done

# Also check interface classes for composite devices
for dev in /sys/bus/usb/devices/*/*/bInterfaceClass; do
    class=$(cat "$dev" 2>/dev/null) || continue
    if [ "$class" = "11" ]; then
        parent=$(dirname "$(dirname "$dev")")
        busnum=$(cat "$parent/busnum" 2>/dev/null) || continue
        devnum=$(cat "$parent/devnum" 2>/dev/null) || continue
        devnode=$(printf '/dev/bus/usb/%03d/%03d' "$busnum" "$devnum")
        if [ -e "$devnode" ]; then
            chmod 0666 "$devnode"
            echo "fixed: $devnode ($(basename "$parent"))"
            found=$((found + 1))
        fi
    fi
done

if [ "$found" -eq 0 ]; then
    echo "no Billboard devices found"
else
    echo "fixed $found device(s), now run: nix run"
fi
