"""agent, for the screencast: a made-up program that works on code by itself,
as one that gives recipe-box's site a dark theme. It prints what it does and
tells the terminal how it stands, as such programs do. The scene says when
it goes on, a line on CUES each time, so that it takes as long as the scene
has it take. It asks about its edit, which it makes to the project's file
once Enter is pressed.

    agent PROMPT
"""

import base64
import os
import sys
import termios
import time

CUES = "/tmp/agent-cues"
STYLES = "src/style.css"
# The colors at the top of the project's styles, and what they become.
DARK = {"bg": "#17120f", "card": "#241c18", "ink": "#f7eee6", "muted": "#b5a497", "line": "#3a2e27", "accent": "#fb923c"}
GREEN, DIM, BOLD, BLUE, END = "\x1b[32m", "\x1b[2m", "\x1b[1m", "\x1b[38;5;111m", "\x1b[0m"
ADDED, REMOVED = "\x1b[48;5;22m", "\x1b[48;5;52m"


def say(text="", end="\n"):
    sys.stdout.write(text + end)
    sys.stdout.flush()


def report(state, message, kind=""):
    said = base64.b64encode(message.encode()).decode()
    say(f"\x1b]7501;state={state}{f':kind={kind}' if kind else ''}:msg={said}\x1b\\", end="")


def title(text):
    say(f"\x1b]0;{text}\x07", end="")


def works(doing):
    """The last line, while it works."""
    say(f"{DIM}{doing}… (esc to interrupt){END}", end="")


def did(*lines, then):
    """Lines in place of the last one, which comes back under them."""
    say("\r\x1b[K" + "\n".join(lines) + "\n")
    works(then)


def darkened(source):
    lines = source.split("\n")
    for i, line in enumerate(lines):
        name = line.strip().removeprefix("--").split(":")[0]
        if line.startswith("  --") and name in DARK:
            lines[i] = f"  --{name}: {DARK[name]};"
    return "\n".join(lines)


def main():
    prompt = " ".join(sys.argv[1:])
    file = os.path.join(os.getcwd(), STYLES)
    with open(file) as f:
        source = f.read()
    title(prompt)
    say(f"\n{DIM}>{END} {BOLD}{prompt}{END}\n")
    report("working", "Looking for the site's colors")
    works("Thinking")
    with open(CUES) as cues:
        cues.readline()
        did(f"{GREEN}●{END} {BOLD}Search{END} color, theme", f"  {DIM}5 matches in 3 files{END}", then="Reading")
        cues.readline()
        count = source.count("\n")
        did(f"{GREEN}●{END} {BOLD}Read{END} {STYLES}", f"  {DIM}{count} lines{END}", then="Thinking")
        cues.readline()
        did("● Every color of the site is a variable at", f"  the top of {STYLES}, so a dark theme", "  is new values for them.", then="Writing")
        report("working", "Writing the dark theme")
        cues.readline()
    # What waits in the terminal isn't an answer.
    old, new = ([line for line in text.split("\n") if line.startswith("  --")] for text in (source, darkened(source)))
    say(f"\r\x1b[K{GREEN}●{END} {BOLD}Edit{END} {STYLES}")
    say(f"  {REMOVED}- {old[0].strip():<24}{END}")
    say(f"  {ADDED}+ {new[0].strip():<24}{END}")
    say(f"  {DIM}  and {len(old) - 1} more colors{END}")
    say(f"\n{BLUE}Make this edit to style.css?{END}")
    say(f"{BLUE}❯ 1. Yes{END}\n  2. Yes, and don't ask again\n  3. No", end="")
    report("blocked", "Make this edit to style.css?", "permission")
    fd = sys.stdin.fileno()
    before = termios.tcgetattr(fd)
    quiet = termios.tcgetattr(fd)
    quiet[3] &= ~(termios.ECHO | termios.ICANON)
    termios.tcsetattr(fd, termios.TCSAFLUSH, quiet)
    os.read(fd, 1)
    termios.tcsetattr(fd, termios.TCSADRAIN, before)
    report("working", "Making the edit")
    say("\r\x1b[3A\x1b[J", end="")
    # At once, for the dev server never to read half of it.
    with open(file + "~", "w") as f:
        f.write(darkened(source))
    os.replace(file + "~", file)
    time.sleep(2)
    say("● The site has a dark theme now.\n")
    report("done", "The site has a dark theme now.")
    termios.tcsetattr(fd, termios.TCSADRAIN, quiet)
    say(f"{DIM}>{END} ", end="")
    while os.read(fd, 1) != b"\x04":
        pass
    termios.tcsetattr(fd, termios.TCSADRAIN, before)


main()
