#!/bin/bash
# Runs in run.sh's sandbox, and frames.sh's: a desktop the size of the
# window, mutter's headless one, and scene.py, or the scene given, for
# Insulr to run on it. They're in a D-Bus session of their own, and mutter
# has an empty bus for the system's.
#
#   sandbox.sh [SCENE]

set -euo pipefail
if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
    exec dbus-run-session -- bash "$0" "$@"
fi
DBUS_SYSTEM_BUS_ADDRESS=$(dbus-daemon --session --fork --print-address)
export DBUS_SYSTEM_BUS_ADDRESS
mutter --headless --no-x11 --virtual-monitor 1280x800 --wayland-display wayland-1 >/home/frames/mutter.log 2>&1 &
for _ in $(seq 100); do
    [ -S "$XDG_RUNTIME_DIR/wayland-1" ] && break
    sleep 0.1
done
if [ ! -S "$XDG_RUNTIME_DIR/wayland-1" ]; then
    cat /home/frames/mutter.log >&2
    exit 1
fi
export WAYLAND_DISPLAY=wayland-1 XDG_SESSION_TYPE=wayland
python3 -I "/home/fake/${1:-scene.py}"
