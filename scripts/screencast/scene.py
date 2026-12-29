"""The scene run.sh records, played in its sandbox with real key presses
and clicks (see desktop.py). It starts Insulr, readies the Work and Writing
profiles out of sight, then goes through the scene, asking the app for a
shot at each step (see crates/insulr-gtk/src/window/capture.rs).

The shots go to /home/frames with timeline.json, which says when each one
shows in the screencast and what keys and pointer to draw over them. The
times are the screencast's, not how long the steps took here: typing goes at
a typist's pace, and programs take about as long to start as they do on a
desktop.
"""

import json
import os
import random
import socket
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from desktop import Desktop  # noqa: E402

FRAMES = "/home/frames"
random.seed(4)
# How long panes take to move to their places, and a moment more, and how far
# apart the frames that show it are.
GLIDE = 0.4
APART = 0.033
# The Personal profile's animation_speed: what draws the window here takes too
# long over a frame to show what moves at the speed the screencast has it.
SPEED = 0.25
# Where the pointer waits, in the window: over the panes, where it hovers
# over nothing.
PARKED = (700, 760)
# Where the agent is told to go on (see bin/agent.py).
CUES = "/tmp/agent-cues"
desktop = Desktop()


class App:
    """Insulr in capture mode, and its control socket."""

    def __init__(self):
        env = dict(os.environ, INSULR_CAPTURE=FRAMES, GTK_A11Y="none")
        log = open(f"{FRAMES}/app.log", "w")
        self.process = subprocess.Popen(["insulr"], env=env, stdout=log, stderr=log, stdin=subprocess.DEVNULL)
        path = f"{FRAMES}/control.sock"
        for _ in range(200):
            if os.path.exists(path):
                break
            time.sleep(0.1)
        self.socket = socket.socket(socket.AF_UNIX)
        self.socket.connect(path)
        self.lines = self.socket.makefile("r")
        for _ in range(100):
            if self.ask("origin", ok=False).startswith("ok"):
                break
            time.sleep(0.2)

    def ask(self, line, ok=True):
        self.socket.sendall((line + "\n").encode())
        answer = self.lines.readline().strip()
        if ok and not answer.startswith("ok"):
            raise SystemExit(f"scene: {line}: {answer}")
        return answer.removeprefix("ok").strip() if ok else answer

    def place(self, verb, text):
        """Where `find` or `find-text` says TEXT is, as x, y, width, height."""
        return tuple(float(v) for v in self.ask(f"{verb} {text}").split())


class Cast:
    """The screencast's timeline: its shots, keys and pointer, at the
    times they show."""

    def __init__(self, app):
        self.app = app
        self.t = 0.0
        self.count = 0
        self.frames = []
        self.keys = []
        self.pointer = []
        self.pointer_at = None
        self.pointer_left = PARKED
        ox, oy = (float(v) for v in app.ask("origin").split())
        self.origin = (ox, oy)

    def shot(self, hold, poster=False, slide=None, still=None, verb="shot"):
        """What the window shows now, shown for `hold` seconds. The poster
        is what shows where the SVG can't animate, and a shot with `still`
        is saved as a picture by that name (see stills.py). One with `slide` is
        reached by sliding the shot before up by `dy` over the `seconds`
        before it, within `x`, `y`, `width` and `height`: a page that
        scrolls."""
        name = f"{self.count:04d}"
        self.count += 1
        width, height = self.app.ask(f"{verb} {name}").split()
        self.size = (int(width), int(height))
        frame = {"t": round(self.t, 3), "frame": name}
        if poster:
            frame["poster"] = True
        if slide:
            frame["slide"] = slide
        if still:
            frame["still"] = still
        self.frames.append(frame)
        self.t += hold
        return name

    def film(self, act, hold, wait=0):
        """The frames the window draws after `act`, as the panes move, at
        the times it drew them, and then what it shows for `hold`, once
        `wait` has passed out of sight."""
        name = f"{self.count:04d}"
        self.count += 1
        self.app.ask(f"roll {APART / SPEED}")
        act()
        _, _, *times = self.app.ask(f"cut {GLIDE / SPEED} {name}").split()
        for n, at in enumerate(times):
            self.frames.append({"t": round(self.t + float(at) * SPEED, 3), "frame": f"{name}-{n}"})
        self.t += GLIDE
        time.sleep(wait)
        self.shot(hold)

    def mark(self):
        """Before something that changes what the window shows."""
        self.app.ask("mark")

    def show_keys(self, keys, start, until):
        self.keys.append({"t": round(start, 3), "until": round(until, 3), "keys": keys})

    def point(self, x, y, travel=0.7):
        """Moves the pointer to x, y in the window, drawn moving there over
        `travel` seconds, from where it was last if it isn't showing."""
        if self.pointer_at is None:
            x0, y0 = self.pointer_left
            self.pointer.append({"t": round(self.t, 3), "x": x0, "y": y0, "show": True})
        self.t += travel
        desktop.move(round(self.origin[0] + x), round(self.origin[1] + y))
        self.pointer.append({"t": round(self.t, 3), "x": x, "y": y})
        self.pointer_at = (x, y)

    def clicked(self):
        """A ring where the pointer is, as it clicks."""
        x, y = self.pointer_at
        self.pointer.append({"t": round(self.t, 3), "x": x, "y": y, "click": True})

    def hide_pointer(self):
        """The drawn pointer fades where it is, and the real one goes back
        where it waits, so nothing stays hovered."""
        x, y = self.pointer_at
        self.pointer.append({"t": round(self.t, 3), "x": x, "y": y, "hide": True})
        self.pointer_left = self.pointer_at
        self.pointer_at = None
        desktop.move(*(round(o + p) for o, p in zip(self.origin, PARKED)))

    def save(self):
        timeline = {"size": self.size, "length": round(self.t, 3), "frames": self.frames, "keys": self.keys,
                    "pointer": self.pointer}
        with open(f"{FRAMES}/timeline.json", "w") as f:
            json.dump(timeline, f, indent=1)


# How GDK names the keys the screencast shows.
NAMES = {"Ctrl": "Control_L", "Alt": "Alt_L", "Shift": "Shift_L", "Enter": "Return", "←": "Left", "→": "Right",
         "PgDn": "Page_Down", ">": "period", "<": "comma"}


def keysym(key):
    return NAMES.get(key, key.lower() if len(key) == 1 else key)


def press(cast, keys, hold=0.9, wait=0.3, **shot):
    """Presses keys together and lets go, and shows the result for `hold`."""
    start = cast.t
    cast.mark()
    desktop.down(*map(keysym, keys))
    desktop.up(*map(keysym, reversed(keys)))
    time.sleep(wait)
    cast.shot(hold, **shot)
    cast.show_keys(keys, start, start + 0.9)


def hold_and(cast, keys, extra=None, held=0.55, hold=0.9, wait=0):
    """Holds keys down, as a keyboard split or new tab does to show where
    the pane goes, maybe presses `extra` for the kind of pane, and lets go."""
    start = cast.t
    cast.mark()
    desktop.down(*map(keysym, keys))
    time.sleep(0.3)
    cast.shot(held)
    cast.show_keys(keys, start, cast.t)
    if extra:
        cast.show_keys(keys + [extra], cast.t, cast.t + 0.5)

    def let_go():
        if extra:
            desktop.key(keysym(extra))
        desktop.up(*map(keysym, reversed(keys)))

    cast.film(let_go, hold, wait)


def arrange(cast, letter, hold=2.0):
    """Holds the arrange keys down, picks an arrangement by its letter, which
    moves the panes there and then, and lets go."""
    keys = ["Alt", "Shift", "A"]
    start = cast.t
    cast.mark()
    desktop.down(*map(keysym, keys))
    time.sleep(0.3)
    cast.shot(0.7)
    cast.show_keys(keys, start, cast.t)
    picked = cast.t
    cast.film(lambda: desktop.key(keysym(letter)), 0.6)
    cast.show_keys([*keys, letter], picked, cast.t)
    cast.mark()
    desktop.up(*map(keysym, reversed(keys)))
    time.sleep(0.3)
    cast.shot(hold)


def swap(cast, keys, hold=1.0):
    """Presses keys that move the active pane, and shows it moving."""
    start = cast.t
    cast.mark()

    def tap():
        desktop.down(*map(keysym, keys))
        desktop.up(*map(keysym, reversed(keys)))

    cast.film(tap, hold)
    cast.show_keys(keys, start, start + 0.9)


def name_tab(cast, name):
    """Types the name of the tab just opened into the prompt it opens with."""
    for _ in range(30):
        if "GtkPopover" in cast.app.ask("focus"):
            break
        time.sleep(0.1)
    else:
        raise SystemExit("scene: the new tab's name prompt doesn't have the keyboard")
    typing(cast, name, wait=0.3, hold=0.6)


def typing(cast, text, enter=True, wait=0.4, hold=1.5):
    """Types text a character at a time, then presses Enter, and shows what
    that did for `hold`."""
    for c in text:
        cast.mark()
        desktop.type(c)
        cast.shot(random.uniform(0.05, 0.12))
    if enter:
        cast.t += 0.25
        cast.mark()
        desktop.key("Return")
        time.sleep(wait)
        cast.shot(hold)


def scroll_down(cast, x, y, seconds=0.9, hold=0.6):
    """Turns the wheel over the page at x, y until it scrolls no further,
    drawn as one smooth scroll over `seconds`: a shot a wheel click would
    show a new page's worth of picture each time, too much for a browser
    to draw smoothly."""
    cast.point(x, y)
    cast.shot(0.3)
    px, py, pw, ph, top = (float(v) for v in cast.app.ask(f"page-at {x} {y}").split())
    scrolled = top
    for _ in range(40):
        desktop.scroll_down()
        time.sleep(0.12)
        now = float(cast.app.ask(f"page-at {x} {y}").split()[-1])
        if now == scrolled:
            break
        scrolled = now
    # Long enough for the scrollbar to fade.
    time.sleep(1.5)
    cast.t += seconds
    cast.shot(hold, slide={"seconds": seconds, "x": px, "y": py, "width": pw, "height": ph, "dy": scrolled - top})


def ctrl_click(cast, x, y, wait=2.0, hold=2.0):
    """Holds Ctrl and clicks at x, y, as opens a link in a terminal."""
    cast.point(x, y)
    start = cast.t
    cast.mark()
    desktop.down("Control_L")
    time.sleep(0.3)
    cast.shot(0.35)
    cast.clicked()
    cast.mark()
    desktop.click()
    desktop.up("Control_L")
    cast.show_keys(["Ctrl"], start, cast.t + 0.3)
    time.sleep(wait)
    cast.shot(0.3)
    cast.hide_pointer()
    cast.t += hold - 0.3


def click(cast, x, y, wait=0.8, hold=1.2, stay=False):
    """Moves the pointer to x, y and clicks there. It stays for what's
    clicked next, or goes."""
    cast.point(x, y)
    cast.mark()
    time.sleep(0.3)
    cast.shot(0.35)
    cast.clicked()
    cast.mark()
    desktop.click()
    time.sleep(wait)
    cast.shot(hold)
    if not stay:
        cast.hide_pointer()


def go_on(cues, cast, hold):
    """Has the agent go on with its next lines, shown for `hold`."""
    cast.mark()
    cues.write("\n")
    cues.flush()
    time.sleep(0.3)
    cast.shot(hold)


def run(keys, wait=1.0):
    """Out of sight: presses keys."""
    desktop.key(keys)
    time.sleep(wait)


def type_out(text, wait=1.0):
    """Out of sight: types text and presses Enter."""
    desktop.type(text)
    desktop.key("Return")
    time.sleep(wait)


def name_out_of_sight(app, name):
    """Out of sight: types a tab's name into the prompt that asks for it."""
    for _ in range(30):
        if "GtkPopover" in app.ask("focus") and app.ask("find ${title}", ok=False).startswith("ok"):
            run("ctrl+a", 0.2)
            type_out(name, 0.5)
            return
        time.sleep(0.1)
    raise SystemExit(f"scene: the prompt for the tab {name} didn't show")


def ready_profiles(app):
    """Gives the Work and Writing profiles something to show when the scene
    gets there, and comes back. Work has billing-api's server, tests and
    history in one tab and staging's pods in another; Writing has a draft
    post beside the blog's history in one tab and the posts in another."""
    run("ctrl+alt+shift+Page_Down", 1.5)
    run("ctrl+alt+1", 2.0)
    type_out("go run ./cmd/server")
    run("ctrl+alt+r", 1.5)
    type_out("go test ./...")
    run("ctrl+alt+d", 1.5)
    type_out("git log --oneline")
    run("ctrl+shift+t", 0.5)
    name_out_of_sight(app, "staging")
    type_out("kubectl get pods")
    run("ctrl+Page_Up", 1.0)

    run("ctrl+alt+shift+Page_Down", 1.5)
    run("ctrl+alt+1", 2.0)
    type_out("insulr open viewer posts/one-window-many-projects.md", 3.0)
    run("alt+1", 0.5)
    type_out("git log --oneline")
    type_out("wc -w posts/*.md")
    run("ctrl+shift+t", 0.5)
    name_out_of_sight(app, "site")
    type_out("ls posts")
    run("ctrl+Page_Up", 1.0)

    run("ctrl+alt+shift+Page_Up", 1.0)
    run("ctrl+alt+shift+Page_Up", 1.5)


def main():
    os.mkfifo(CUES)
    app = App()
    desktop.move(*PARKED)
    time.sleep(2)
    ready_profiles(app)
    run("ctrl+alt+1", 3)
    cast = Cast(app)

    # One terminal in recipe-box, saying hello.
    cast.shot(1.0)
    typing(cast, 'echo "Hello, Insulr!"', wait=0.3, hold=2.0)

    # A pane below, for git status.
    hold_and(cast, ["Ctrl", "Alt", "D"], hold=0.7)
    typing(cast, "git status", hold=2.2)

    # A viewer to the right, on the README its launcher picks, scrolled to
    # its end.
    hold_and(cast, ["Ctrl", "Alt", "R"], "V", hold=0.9)
    cast.mark()
    desktop.key("Return")
    time.sleep(1.5)
    cast.shot(1.2)
    # The viewer is the right half of the window.
    scroll_down(cast, cast.size[0] * 0.75, cast.size[1] * 0.55)
    cast.hide_pointer()

    # Back to git status's pane, for the dev server.
    press(cast, ["Alt", "3"], hold=0.5)
    typing(cast, "pnpm dev", wait=0.15, hold=0.4)
    time.sleep(1.0)
    cast.shot(1.2)

    # A browser stacked on the viewer, and the dev server's address
    # Ctrl+clicked into it, from its pane: a click on a pane without the
    # focus only gives it the focus.
    press(cast, ["Alt", "2"], hold=0.5)
    hold_and(cast, ["Ctrl", "Alt", "S"], "B", hold=0.8)
    press(cast, ["Alt", "3"], hold=0.5)
    x, y, w, h = app.place("find-text", "http://localhost:5173/")
    ctrl_click(cast, x + w / 2, y + h / 2, hold=2.4)

    # Another column, which the tab scrolls to, for an agent, which takes a
    # moment to say anything.
    hold_and(cast, ["Ctrl", "Alt", "R"], hold=0.6)
    typing(cast, 'agent "Add a dark theme"', wait=0.6, hold=2.2)
    with open(CUES, "w") as cues:
        play_on(app, cast, cues)


def play_on(app, cast, cues):
    """The scene from there on, with the agent at work."""
    go_on(cues, cast, hold=1.0)
    go_on(cues, cast, hold=0.8)

    # The browser as the tab's main pane, on the left, with the other three
    # beside it.
    arrange(cast, "M", hold=1.0)
    press(cast, ["Alt", "3"], hold=0.5)
    swap(cast, ["Alt", "Shift", "←"], hold=0.8)
    go_on(cues, cast, hold=2.0)

    # The tab sidebar, and a tab under this one with Chromium and Firefox.
    press(cast, ["Shift", "F9"], hold=1.0)
    hold_and(cast, ["Ctrl", "Shift", ">"], "A", hold=0.5)
    name_tab(cast, "browsers")
    typing(cast, "chromium http://localhost:5173", wait=1.0, hold=0.8)
    time.sleep(6)
    cast.shot(1.4)
    hold_and(cast, ["Ctrl", "Alt", "R"], "A", hold=0.6)
    typing(cast, "firefox http://localhost:5173", enter=False)
    cast.t += 1.0
    desktop.key("Return")
    time.sleep(9)
    # Out of sight, off the tab and back: Firefox's first window is a little
    # wider than its pane until then.
    run("ctrl+Page_Up", 1.0)
    run("ctrl+Page_Down", 2.0)
    cast.shot(1.8)

    # The agent asks about its edit, and gets its answer: the pages turn dark
    # as it makes it.
    go_on(cues, cast, hold=2.0)
    press(cast, ["Ctrl", "Alt", "N"], hold=2.2, wait=1.0)
    press(cast, ["Enter"], hold=0.8)
    time.sleep(2.5)
    cast.shot(2.4, poster=True, still="agent")
    press(cast, ["Ctrl", "PgDn"], hold=2.0, wait=1.0, still="browsers")

    # The workspaces, and one whose terminals are on devbox, with a local
    # terminal below for comparison.
    press(cast, ["F9"], hold=1.0)
    x, y, w, h = app.place("find", "data-pipeline")
    click(cast, x + min(w / 2, 40), y + h / 2, hold=0.1)
    time.sleep(1.5)
    cast.shot(1.0)
    typing(cast, 'echo "Hello from $(hostname)"', wait=0.4, hold=1.4)
    hold_and(cast, ["Ctrl", "Alt", "D"], "L", hold=0.5)
    typing(cast, 'echo "Hello from $(hostname)"', wait=0.4, hold=2.0)

    # An application on devbox, beside its terminal.
    press(cast, ["Alt", "1"], hold=0.4)
    hold_and(cast, ["Ctrl", "Alt", "R"], "A", hold=0.8, wait=1.5)
    for runs, last in [("In data-pipeline", False), ("On devbox", True)]:
        x, y, w, h = app.place("find", runs)
        click(cast, x + w / 2, y + h / 2, hold=0.7, stay=not last)
    time.sleep(1.5)
    typing(cast, "gnome-text-editor data-pipeline/jobs/ingest.py", wait=0.6, hold=0.6)
    time.sleep(5)
    cast.shot(3.0, still="devbox")

    # The Work profile, and the Writing one after it.
    press(cast, ["Ctrl", "Alt", "Shift", "PgDn"], wait=1.2, hold=5.5)
    press(cast, ["Ctrl", "Alt", "Shift", "PgDn"], wait=1.2, hold=4.5)
    cast.save()


if __name__ == "__main__":
    main()
