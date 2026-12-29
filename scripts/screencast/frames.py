"""The scene frames.sh captures: the docs' frames, each a shot of Insulr's
window at a step of the story the guide's demos tell (docs/demos). It
starts Insulr, readies the two other profiles and the portfolio workspace
out of sight, then goes through recipe-box: its dev server, three
terminals, a tab that scrolls sideways out to Firefox, tabs in a tree, the
expo, Go To and the workspaces, and on to the two other profiles.

insulr's own commands do most of it, as a script would. Go To is typed
into with key presses. Each frame is a shot in /home/frames, NAME.node and
NAME.json (see crates/insulr-gtk/src/window/capture.rs).
"""

import json
import os
import subprocess
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from scene import PARKED, App, desktop

SRC = "/home/dev/src"


def insulr(*args, cwd=SRC, asks=False):
    """Runs insulr with args, as from a shell in cwd, and gives what it
    printed. One that `asks` opens something for a person to answer, which
    insulr exits with 7 for."""
    done = subprocess.run(["insulr", *args], cwd=cwd, capture_output=True, text=True, check=False)
    if done.returncode not in ((0, 7) if asks else (0,)):
        raise SystemExit(f"frames: insulr {' '.join(args)}: {done.stderr.strip()}")
    return done.stdout.strip()


def panes():
    return json.loads(insulr("pane", "list", "--json"))


def terminal_of(workspace):
    """The first terminal of a workspace, by its id."""
    for pane in panes():
        if (pane["workspace"] or "").split("/")[-1] == workspace and pane["kind"] == "terminal":
            return pane["terminal"]
    raise SystemExit(f"frames: {workspace} has no terminal")


def until(what, test, seconds=30):
    for _ in range(seconds * 10):
        if test():
            return
        time.sleep(0.1)
    raise SystemExit(f"frames: waited too long for {what}")


def titled(title, seconds=30):
    """Waits until a pane's title has `title` in it."""
    until(title, lambda: any(title in pane["title"] for pane in panes()), seconds)


def prompted(pane):
    """Whether a terminal's shell is at its prompt."""
    lines = insulr("terminal", "read", "--pane", pane).rstrip().splitlines()
    return bool(lines) and lines[-1].endswith("$")


def run(pane, command, shows=None):
    """Types command into a terminal at its prompt and presses Enter, then
    waits for the terminal to show `shows`."""
    until(f"a prompt in {pane}", lambda: prompted(pane))
    insulr("terminal", "send", "--pane", pane, command)
    insulr("terminal", "send", "--pane", pane, "--key", "Enter")
    if shows:
        until(shows, lambda: shows in insulr("terminal", "read", "--pane", pane))


def shot(app, name):
    """Saves what the window shows, once it stops drawing, as frame NAME."""
    app.ask(f"shot {name}")


def action(name, **options):
    insulr("action", "run", name, **options)


def ready_profiles():
    """The Orange profile's admin-portal, with its dev server and the page in
    Chromium, its browser; the Purple profile's tinyjson, testing as it
    changes; and in this profile, portfolio's dev server."""
    insulr("workspace", "show", "admin-portal", "--profile", "orange")
    term = terminal_of("admin-portal")
    run(term, "npm run dev", shows="Ready in")
    insulr("open", "browser", "--split", "right", "--pane", term, "http://localhost:3000/")
    titled("Billing admin", 60)
    insulr("workspace", "show", "tinyjson", "--profile", "purple")
    run(terminal_of("tinyjson"), "cargo watch -x test", shows="Finished running")
    insulr("workspace", "show", "portfolio", "--profile", "default")
    run(terminal_of("portfolio"), "npm run dev", shows="index.astro")


def main():
    app = App()
    desktop.move(*PARKED)
    until("Insulr to answer insulr", lambda: subprocess.run(["insulr", "window"], capture_output=True, check=False).returncode == 0)
    ready_profiles()

    # recipe-box's dev server, in its one terminal.
    insulr("workspace", "show", "recipe-box")
    dev = terminal_of("recipe-box")
    box = f"{SRC}/recipe-box"
    run(dev, "npm run dev", shows="press h")
    shot(app, "terminal")

    # Two more terminals: its history beside it, and its files below that.
    log = insulr("open", "terminal", "--split", "right", "--pane", dev, cwd=box)
    run(log, "git log --oneline", shows="Start recipe-box")
    files = insulr("open", "terminal", "--split", "down", "--pane", log, cwd=box)
    run(files, "ls", shows="README.md")
    shot(app, "grid")

    # Columns out to the right: the README, the site in a browser pane, and
    # in Firefox, in an application pane.
    readme = insulr("open", "viewer", "--split", "right", "--pane", log, "README.md", cwd=box)
    site = insulr("open", "browser", "--split", "right", "--pane", readme, "http://localhost:5173/", cwd=box)
    titled("Recipe Box")
    insulr("open", "app", "--split", "right", "--pane", site, "--", "firefox", "http://localhost:5173/", cwd=box)
    titled("Mozilla Firefox", 60)
    time.sleep(2)
    shot(app, "columns")

    # Tabs in a tree: npm test beside the first, and npm run e2e under it.
    # The first is called after its active pane, the dev server's.
    insulr("pane", "focus", "--pane", dev)
    action("hide-tab-sidebar")
    test = insulr("open", "terminal", "--sibling-tab", "--pane", dev, cwd=box)
    run(test, "npm test", shows="Waiting for file changes")
    # Named, so the tab keeps its name when the tests end.
    e2e = insulr("open", "terminal", "--child-tab", "--pane", test, "--name", "npm run e2e", cwd=box)
    run(e2e, "npm run e2e", shows="8 passed")
    shot(app, "tabs")

    action("expo")
    time.sleep(1)
    shot(app, "expo")
    desktop.key("Escape")
    time.sleep(1)

    # The workspaces, and Go To, picking portfolio.
    action("sidebar")
    action("go-to", asks=True)
    time.sleep(1)
    desktop.type("port", 0.12)
    time.sleep(1)
    shot(app, "goto")
    desktop.key("Return")
    time.sleep(1.5)
    shot(app, "workspaces")

    action("next-profile")
    time.sleep(1.5)
    shot(app, "second-profile")
    action("next-profile")
    time.sleep(1.5)
    shot(app, "third-profile")


if __name__ == "__main__":
    main()
