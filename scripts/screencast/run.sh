#!/bin/bash
# Records the screencast of Insulr's window as a scene of real key presses
# and clicks plays out in it: docs/public/screencast.svg, which the README
# shows, a video for each of the docs' themes, which their home page shows,
# and the pictures in docs/public/screenshots, which software centers show.
#
#   scripts/screencast/run.sh           build, record, and write the SVG
#   scripts/screencast/run.sh --reuse   write the SVG from the last recording
#   scripts/screencast/run.sh --video   write the videos from the SVG as well
#
# The app is a release build with the `capture` feature, in
# target/screencast. It runs on mutter's headless desktop, in a bwrap
# sandbox with a network of its own, a made-up home at /home/dev (home/
# here) and the recipe-box project (project/), and scene.py presses its keys
# (see desktop.py). At each step the app saves what its window shows as GTK's
# render nodes, which animate.py turns into one SVG that plays them at the
# times scene.py gives. video.py plays that SVG in Chromium a frame at a time
# for ffmpeg to encode over each theme's page, as screencast-light.mp4 and
# screencast-dark.mp4, and saves their first frames as posters.
#
# Needs bwrap, mutter, git, jq, chromium, firefox, waypipe,
# gnome-text-editor, rsvg-convert, and Python 3 with PyGObject, fontTools,
# Pillow and its WebP support. --video also needs ffmpeg with libx264, and
# Python's playwright.

set -euo pipefail
export PYTHONDONTWRITEBYTECODE=1
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
work=$repo/target/screencast
recording=$work/recording
public=$repo/docs/public

reuse=false
video=false
for arg in "$@"; do
    case $arg in
        --reuse) reuse=true ;;
        --video) video=true ;;
        *) echo "usage: $0 [--reuse] [--video]" >&2; exit 2 ;;
    esac
done

if ! $reuse; then
    cargo build --release --features insulr-gtk/capture --target-dir "$work" \
        -p insulr-gtk -p insulrd -p insulr

    # A fresh run each time: the app saves its settings and session.
    mkdir -p "$work/runs"
    run=$(mktemp -d "$work/runs/run.XXXXXX")
    mkdir -m 700 "$run/xdg"
    mkdir "$run/frames"
    cp -r "$here/home" "$run/home"
    mkdir -p "$run/fake"
    cp -r "$here/bin" "$here/site" "$here/devbox" "$here/scene.py" "$here/desktop.py" "$here/sandbox.sh" "$run/fake/"
    # The applications the launcher lists, in place of this computer's.
    mkdir "$run/fake/applications"
    for app in firefox chromium org.gnome.Nautilus org.gnome.TextEditor org.gnome.Calculator \
        org.gnome.Loupe org.gnome.Settings gimp inkscape; do
        if [ -f "/usr/share/applications/$app.desktop" ]; then
            cp "/usr/share/applications/$app.desktop" "$run/fake/applications/"
        fi
    done
    "$here/projects.sh" "$here/project" "$run/home"

    # Each browser's profile for the workspace, without first-run pages.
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
        bash /home/fake/sandbox.sh >"$run/log" 2>&1 || status=$?
    if [ "$status" != 0 ]; then
        tail -n 30 "$run/log" >&2
        echo "screencast: the recording failed ($status); $run/log has the rest" >&2
        exit 1
    fi
    # Each run keeps its frames; recording is the last one's.
    ln -sfn "runs/$(basename "$run")/frames" "$recording"
fi

python3 "$here/animate.py" "$recording" "$public/screencast.svg"
python3 "$here/stills.py" "$recording" "$public/screenshots"
if $video; then
    python3 "$here/video.py" "$public/screencast.svg" "$public/screencast"
fi
