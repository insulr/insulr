#!/usr/bin/env python3
"""Checks that what `insulr` prints stays in English in another language.

  scripts/check-translated.sh --commands

builds Insulr's translation into the made-up language and runs this, which
starts the app in a sandbox (see scripts/sandbox) that shows it, opens a pane
of each kind there, and runs insulr's commands. It fails when one prints a
text in that language, whose texts are all in ⟦brackets⟧. It needs a display
and dbus-run-session, and prints what each command does with
CHECK_COMMANDS_PRINT set.
"""

import json
import os
import pathlib
import re
import shlex
import subprocess
import sys
import tempfile
import time

BRACKETS = "⟦⟧"
# The program that the sandbox's own insulr runs, which leaves out what a
# terminal of Insulr's says of itself.
BUILT = pathlib.Path(__file__).resolve().parent.parent / "target/debug/insulr"
failed = []
ran = 0


class Insulr:
    """The sandbox's insulr."""

    def __init__(self, program, work):
        self.program, self.work = program, work

    def __call__(self, *args, wait=0.0, checked=True):
        """What `insulr args` prints, once its text is checked."""
        try:
            done = subprocess.run(
                [self.program, *map(str, args)],
                cwd=self.work,
                stdin=subprocess.DEVNULL,
                capture_output=True,
                text=True,
                timeout=60,
            )
        except subprocess.TimeoutExpired:
            failed.append(f"insulr {' '.join(map(str, args))}\n    didn't end")
            return ""
        if checked:
            self.look(args, done.stdout + done.stderr)
        time.sleep(wait)
        return done.stdout

    def look(self, args, said):
        """Whether `said`, which `insulr args` printed, is in English."""
        global ran
        ran += 1
        command = f"insulr {' '.join(map(str, args))}"
        if os.environ.get("CHECK_COMMANDS_PRINT"):
            print(f"$ {command}\n{said}", flush=True)
        # A line of JSON has everything that's open, so what's round the text.
        found = re.findall(rf".{{0,80}}[{BRACKETS}].{{0,80}}", said)
        if found:
            failed.append("\n".join([command, *(f"    {line.strip()}" for line in found[:5])]))

    def within(self, pane, *args):
        """Runs `insulr args` in the terminal of `pane`, for a command that
        works only there."""
        said = self.work / "said"
        command = shlex.join([str(BUILT), *map(str, args)])
        self("terminal", "send", "--pane", pane, f"{command} > {said}.new 2>&1; mv {said}.new {said}\n")
        for _ in range(100):
            if said.exists():
                self.look(args, said.read_text())
                said.unlink()
                return
            time.sleep(0.1)
        failed.append(f"insulr {' '.join(map(str, args))}, in pane {pane}\n    didn't end")

    def panes(self, **has):
        """The panes that have what `has` says, as `insulr pane list` numbers them."""
        listed = json.loads(self("pane", "list", "--json", checked=False) or "[]")
        return [pane["pane"] for pane in listed if all(pane.get(key) == value for key, value in has.items())]


def lists(insulr):
    """What's open, as each command that lists it prints it."""
    for of in ("pane", "tab", "window", "terminal", "workspace", "profile", "queue", "connection", "layout", "action"):
        insulr(of, "list")
        insulr(of, "list", "--json")
    insulr("pane", "list", "--usage")
    insulr("app", "list")
    insulr("host", "list")
    insulr("preferences", "list")
    insulr("preferences", "keys")


def check(insulr, work):
    file = work / "notes.md"
    file.write_text("# Notes\n")
    insulr("connection", "disable", "docker")

    # A pane of each kind that has no title of its own yet, on Host too,
    # whose browser is called after this computer.
    insulr("open", "browser", "--tab", wait=1)
    insulr("workspace", "create", "one", "--directory", work, wait=1)
    insulr("workspace", "show", "one", wait=1)
    for kind in ("terminal", "browser", "viewer", "connection", "app"):
        insulr("open", kind, "--tab", wait=1)
    insulr("open", "viewer", "--split", "right", file, wait=1)
    lists(insulr)
    for kind in ("nosuch", "type"):
        insulr("open", kind, "nosuch")
    insulr("open", "viewer", "missing.md")
    insulr("open", "connection", "nosuch")

    # An agent, whose state a pane's name and its tab's have in them.
    pane = insulr.panes(kind="terminal", workspace="one")[0]
    insulr("pane", "rename", "--pane", pane, "${agent_state}: ${title}")
    insulr("tab", "rename", "--pane", pane, "${agent_state} in ${title}")
    for state in ("working", "blocked", "error", "done", "idle"):
        insulr("agent", "state", state, "--app", "claude", "--pane", pane, wait=0.5)
        for of in ("pane", "tab", "queue"):
            insulr(of, "list")
            insulr(of, "list", "--json")
    insulr("terminal", "list")

    # What asks first, or can't be done, names the panes it's about.
    insulr("agent", "state", "blocked", "--app", "claude", "--pane", pane)
    insulr("workspace", "delete", "one")
    insulr("workspace", "create", "two", "--directory", work, wait=1)
    insulr("workspace", "show", "two", wait=1)
    insulr("open", "app", "--split", "right", wait=1)
    insulr("workspace", "delete", "two")
    insulr("workspace", "show", "one", wait=1)
    insulr("workspace", "rename", "one", "three")
    insulr("profile", "delete", "default")
    asks = insulr.panes(kind="terminal", workspace="one")[1]
    for kind in ("browser", "app", "viewer", "connection"):
        other = insulr.panes(kind=kind, workspace="one")[0]
        insulr.within(asks, "pane", "request-access", "--pane", other, "--timeout", "1")
        insulr("pane", "output", other)
        insulr("pane", "reconnect", other)
        insulr("pane", "change-to", "--pane", other, "nosuch")
    # A peek with a stack, hidden from the tab as another shows.
    insulr("pane", "focus", pane, wait=0.5)
    insulr("open", "terminal", "--peek", wait=1)
    insulr("open", "viewer", "--peek", wait=1)
    insulr("pane", "focus", asks, wait=0.5)
    insulr("pane", "focus", pane, wait=0.5)
    insulr("terminal", "send", "--pane", pane, "sleep 600\n", wait=1)
    insulr("pane", "close", pane, "--timeout", "1", wait=0.5)
    insulr("action", "run", "close-tab", "--timeout", "1", wait=0.5)
    insulr("action", "run", "quit", "--timeout", "1", wait=0.5)
    for args in (("focus", "999"), ("close", "999"), ("move", "tab", "9"), ("color", "chartreuse")):
        insulr("pane", *args)
    insulr("tab", "arrange", "nosuch")
    insulr("queue", "later", "--pane", pane)
    insulr("queue", "aside", "--pane", pane)

    # Names and values that can't be.
    for args in (("create", "one"), ("create", "a/b"), ("rename", "nosuch", "x"), ("show", "nosuch")):
        insulr("workspace", *args)
    for args in (("create", "Work"), ("create", "Work"), ("create", ""), ("rename", "work", "Job"), ("delete", "x")):
        insulr("profile", *args)
    for name in ("one", "one", "a/b", ".x"):
        insulr("layout", "save", name)
    insulr("layout", "apply", "nosuch")
    insulr("layout", "startup", "open")
    for name, value in (("terminal_bell", "nonsense"), ("nosuch", "1"), ("toast_seconds", "-3"), ("style", "dark")):
        insulr("preferences", "set", name, value)
    insulr("preferences", "set", "shortcuts.next-pane", "nonsense key")
    insulr("preferences", "keys", "nosuch")
    for args in (("save", "box"), ("delete", "nosuch"), ("disable", "nosuch")):
        insulr("connection", *args)
    for action in ("nosuch", "go-to-tab", "sync-input", "copy-last-output", "maximize-pane"):
        insulr("action", "run", action, "--timeout", "1")
    lists(insulr)
    insulr("debug", "info")

    # The history has what a notification said, in the language it was said
    # in, which shows that the windows were in the made-up one.
    if not any(b in insulr("notification", "list", checked=False) for b in BRACKETS):
        failed.append("the app didn't show the made-up language, so nothing was checked")


def main():
    with tempfile.TemporaryDirectory(prefix="insulr-commands.") as home:
        home = pathlib.Path(home)
        work = home / "work"
        work.mkdir()
        kept = {name: value for name, value in os.environ.items() if not name.startswith(("INSULR_", "HIST"))}
        env = kept | {
            "HOME": str(home),
            "SHELL": "/bin/sh",
            "CARGO_HOME": os.environ.get("CARGO_HOME", os.path.expanduser("~/.cargo")),
            "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", os.path.expanduser("~/.rustup")),
            # No containers of whoever runs this.
            "DOCKER_HOST": "unix:///nonexistent",
            "CONTAINER_HOST": "unix:///nonexistent",
        }
        log = open(home / "log", "w+", encoding="utf-8")
        app = subprocess.Popen(
            ["dbus-run-session", "--", "scripts/sandbox"],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=log,
            text=True,
        )
        insulr = None
        for line in app.stdout:
            if line.startswith("sandbox: "):
                insulr = Insulr(line.removeprefix("sandbox: ").strip() + "/insulr", work)
            elif line == "ready\n":
                break
        else:
            log.seek(0)
            sys.exit(f"check-commands: Insulr didn't start\n{log.read()[-3000:]}")
        try:
            time.sleep(1)
            check(insulr, work)
        finally:
            insulr("action", "run", "quit", "--yes")
            try:
                app.wait(timeout=30)
            except subprocess.TimeoutExpired:
                app.terminate()
                app.wait()
    for one in failed:
        print(one)
    print(f"{ran} commands, {len(failed)} printed what isn't in English")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
