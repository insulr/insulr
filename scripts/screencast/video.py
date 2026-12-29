"""Turns the screencast's SVG into videos that loop, for the docs' home
page: Chromium plays the SVG's animations a frame at a time and ffmpeg
encodes what it draws, once over each theme's page. Each video's first
frame is also saved as a poster image, which the page shows until the
video can play.

    python3 video.py IN.svg OUT [SECONDS]

writes OUT-light.mp4, OUT-dark.mp4, OUT-light.webp and OUT-dark.webp.
SECONDS renders only the start, for trying out settings.
"""

import base64
import collections
import io
import multiprocessing
import os
import queue
import re
import subprocess
import sys

from PIL import Image
from playwright.sync_api import sync_playwright

FPS = 60
# Drawn at twice the SVG's size, so that text stays sharp on high-density
# screens.
SCALE = 2
# What shows around the window, where the SVG is transparent: the page in
# each of the docs' themes (VitePress's --vp-c-bg).
THEMES = {"light": "ffffff", "dark": "1b1b1f"}
CRF = 20
# How many browsers draw frames at once, and how many frames each draws at a
# time.
BROWSERS = 4
BATCH = 30

# Pauses the SVG's animations and draws it at the video's size.
SETUP = """([width, height]) => {
    const root = document.documentElement;
    root.setAttribute("width", width);
    root.setAttribute("height", height);
    window.animations = document.getAnimations();
    for (const a of window.animations) a.pause();
    window.targets = [...new Set(window.animations.map(a => a.effect.target))];
    return Math.max(...window.animations.map(a => a.effect.getComputedTiming().duration)) / 1000;
}"""

# Moves the animations to a time, and returns what they set there. A frame
# that sets the same as the one before draws the same.
SEEK = """ms => {
    for (const a of window.animations) a.currentTime = ms;
    return window.targets.map(t => {
        const c = getComputedStyle(t);
        // The arcs that turn out of sight draw nothing.
        return c.visibility === "hidden" ? "" : c.visibility + c.opacity + c.transform;
    }).join("|");
}"""


def encoder(color, width, height, path):
    """An ffmpeg that puts PNG frames over a color and encodes them.
    Tagged BT.709 throughout, as browsers assume for HD video, so the
    colors come out as the SVG has them. Level 5.2 caps the reference
    frames, which -tune animation doubles: at this size they took the
    stream to level 6, and Intel's VA-API decoder drew blocks of stale
    frames over parts of the window that had stood still."""
    return subprocess.Popen([
        "ffmpeg", "-y", "-loglevel", "error",
        "-f", "image2pipe", "-framerate", str(FPS), "-c:v", "png", "-i", "-",
        "-filter_complex",
        f"color=c=0x{color}:s={width}x{height}:r={FPS}[bg];[bg][0:v]overlay=format=rgb:shortest=1,"
        "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,"
        "setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv",
        "-c:v", "libx264", "-preset", "slow", "-crf", str(CRF), "-tune", "animation", "-level:v", "5.2",
        "-movflags", "+faststart", "-an", path,
    ], stdin=subprocess.PIPE)


class Drawer:
    """The SVG in a browser of its own, still at whichever time it's moved
    to."""

    def __init__(self, svg_path, width, height):
        self.playwright = sync_playwright().start()
        self.browser = self.playwright.chromium.launch(executable_path=os.environ.get("CHROMIUM", "/usr/bin/chromium"))
        self.page = self.browser.new_page(viewport={"width": width, "height": height})
        self.cdp = self.page.context.new_cdp_session(self.page)
        self.cdp.send("Emulation.setDefaultBackgroundColorOverride", {"color": {"r": 0, "g": 0, "b": 0, "a": 0}})
        self.page.goto("file://" + os.path.abspath(svg_path))
        self.total = self.page.evaluate(SETUP, [width, height])

    def draw(self, frames):
        """What the animations set in each frame, and the frame as a PNG, or
        None for one that draws the same as the one before."""
        drawn, last = [], None
        for n in frames:
            state = self.page.evaluate(SEEK, n * 1000 / FPS)
            png = None
            if state != last:
                png = base64.b64decode(self.cdp.send("Page.captureScreenshot", {"optimizeForSpeed": True})["data"])
            drawn.append((state, png))
            last = state
        return drawn

    def close(self):
        self.browser.close()
        self.playwright.stop()


def draws(jobs, done, *svg):
    """One of the processes that draw: batches from `jobs`, until a None."""
    drawer = Drawer(*svg)
    for at, frames in iter(jobs.get, None):
        done.put((at, drawer.draw(frames)))
    drawer.close()


def drawn(svg, frames):
    """Every frame in order, as `Drawer.draw` gives them, from BROWSERS
    processes, which are only a few batches ahead."""
    start = multiprocessing.get_context("spawn")
    jobs, done = start.Queue(), start.Queue()
    drawers = [start.Process(target=draws, args=(jobs, done, *svg), daemon=True) for _ in range(BROWSERS)]
    for drawer in drawers:
        drawer.start()
    batches = collections.deque(enumerate(range(at, min(at + BATCH, frames)) for at in range(0, frames, BATCH)))
    ready, count = {}, len(batches)
    for _ in range(2 * BROWSERS):
        if batches:
            jobs.put(batches.popleft())
    for at in range(count):
        while at not in ready:
            try:
                got, batch = done.get(timeout=5)
            except queue.Empty:
                if not all(drawer.is_alive() for drawer in drawers):
                    raise SystemExit("video: a browser failed") from None
                continue
            ready[got] = batch
        yield from ready.pop(at)
        if batches:
            jobs.put(batches.popleft())
    for _ in drawers:
        jobs.put(None)
    for drawer in drawers:
        drawer.join()


def main():
    svg_path, out = sys.argv[1:3]
    limit = float(sys.argv[3]) if len(sys.argv) > 3 else None
    with open(svg_path) as f:
        head = f.read(4096)
    width, height = (int(re.search(rf'<svg[^>]* {k}="(\d+)"', head).group(1)) * SCALE for k in ("width", "height"))
    first = Drawer(svg_path, width, height)
    frames = round((limit or first.total) * FPS)
    first.close()
    encoders = [encoder(color, width, height, f"{out}-{theme}.mp4") for theme, color in THEMES.items()]

    last, png, count = None, None, 0
    for n, (state, new) in enumerate(drawn((svg_path, width, height), frames)):
        if state != last:
            png, last = new, state
            count += 1
            if n == 0:
                shot = Image.open(io.BytesIO(png)).convert("RGBA")
                for theme, color in THEMES.items():
                    poster = Image.new("RGBA", shot.size, "#" + color)
                    poster.alpha_composite(shot)
                    poster.convert("RGB").save(f"{out}-{theme}.webp", "WEBP", quality=82, method=6)
        for e in encoders:
            e.stdin.write(png)
        if n and n % (FPS * 10) == 0:
            print(f"video: {n // FPS} of {frames // FPS} s", file=sys.stderr)
    for e in encoders:
        e.stdin.close()
    if any(e.wait() for e in encoders):
        raise SystemExit("video: ffmpeg failed")

    sizes = ", ".join(f"{theme} {os.path.getsize(f'{out}-{theme}.mp4') // 1024} KB" for theme in THEMES)
    print(f"video: {frames} frames, {count} drawn; {sizes}", file=sys.stderr)


if __name__ == "__main__":
    main()
