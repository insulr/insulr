#!/bin/bash
# Captures the docs' frames, the stills of Insulr's window that the guide's
# demos show (docs/development/demos.md): NAME.svg in docs/public/frames,
# and NAME.json with the frame's size and where each tooltip is.
#
#   scripts/screencast/frames.sh           build, capture, and write the frames
#   scripts/screencast/frames.sh --reuse   write the frames from the last capture
#
# It runs the app as run.sh does for the screencast, in the same sandbox,
# with the home from home/ but Insulr's settings and workspaces from
# frames/home/, and frames.py drives it. Needs what run.sh needs, but
# ffmpeg and playwright.

set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
work=$repo/target/screencast
captured=$work/frames
out=$repo/docs/public/frames

# The frames, by the names frames.py gives their shots.
frames="terminal grid columns tabs expo goto workspaces second-profile third-profile"

reuse=false
for arg in "$@"; do
    case $arg in
        --reuse) reuse=true ;;
        *) echo "usage: $0 [--reuse]" >&2; exit 2 ;;
    esac
done

if ! $reuse; then
    cargo build --release --features insulr-gtk/capture --target-dir "$work" \
        -p insulr-gtk -p insulrd -p insulr

    # A fresh run each time: the app saves its settings and session.
    mkdir -p "$work/runs"
    run=$(mktemp -d "$work/runs/frames.XXXXXX")
    mkdir -m 700 "$run/xdg"
    mkdir "$run/frames" "$run/home"
    # The screencast's home, with Insulr's settings and workspaces for the
    # frames in place of its own.
    tar -C "$here/home" --exclude=./.config/insulr -cf - . | tar -C "$run/home" -xf -
    cp -r "$here/frames/home/." "$run/home/"
    mkdir -p "$run/fake"
    cp -r "$here/bin" "$here/site" "$here/devbox" "$here/scene.py" "$here/frames.py" "$here/desktop.py" \
        "$here/sandbox.sh" "$run/fake/"
    mkdir "$run/fake/applications"
    for app in firefox chromium; do
        if [ -f "/usr/share/applications/$app.desktop" ]; then
            cp "/usr/share/applications/$app.desktop" "$run/fake/applications/"
        fi
    done
    "$here/projects.sh" "$here/project" "$run/home"

    firefox=$run/home/.local/share/insulr/apps/firefox/recipe-box
    mkdir -p "$firefox"
    cp "$here/firefox.js" "$firefox/user.js"

    # The applications installed here aren't there to be listed.
    hidden=()
    if [ -d /var/lib/flatpak ]; then
        hidden=(--tmpfs /var/lib/flatpak)
    fi
    status=0
    bwrap --die-with-parent --dev-bind / / --unshare-pid --proc /proc --tmpfs /tmp --tmpfs /home \
        --unshare-net --unshare-uts --hostname laptop \
        --bind "$run/home" /home/dev \
        --ro-bind "$run/fake" /home/fake \
        --ro-bind "$run/fake/applications" /usr/share/applications \
        --tmpfs /dev/dri \
        "${hidden[@]}" \
        --ro-bind "$work/release" /home/insulr \
        --bind "$run/frames" /home/frames \
        --bind "$run/xdg" /run/user/"$(id -u)" \
        --chdir /home/dev \
        -- env -i HOME=/home/dev USER=dev LOGNAME=dev SHELL=/bin/bash LANG=en_US.UTF-8 \
        XDG_RUNTIME_DIR=/run/user/"$(id -u)" XDG_CURRENT_DESKTOP=GNOME \
        PATH=/home/fake/bin:/home/insulr:/usr/local/bin:/usr/bin:/bin \
        bash /home/fake/sandbox.sh frames.py >"$run/log" 2>&1 || status=$?
    if [ "$status" != 0 ]; then
        tail -n 30 "$run/log" >&2
        echo "frames: the capture failed ($status); $run/log has the rest" >&2
        exit 1
    fi
    ln -sfn "runs/$(basename "$run")/frames" "$captured"
fi

mkdir -p "$out"
for frame in $frames; do
    python3 "$here/node2svg.py" "$captured/$frame.node" "$out/$frame.svg"
    jq -c '{width, height, tooltips}' "$captured/$frame.json" >"$out/$frame.json"
done
