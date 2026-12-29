"""Turns a recording of scene.py's into one SVG that plays it in a loop:
each shot for as long as the timeline says, cut to the next as the window
changes, with the keys pressed drawn under the window, the pointer where it
clicks, and a title card at the end. It uses only CSS animation, so it plays
where an SVG is shown as an image, such as in a GitHub README.

    python3 animate.py RECORDING OUT.svg

RECORDING has timeline.json and a .node file for each shot.
"""

import base64
import collections
import difflib
import json
import os
import re
import sys

from node2svg import SHARED, Converter, fmt, svg

# Room around the window for its shadow, and its corners as libadwaita
# rounds them. The keys pressed show under the window, their bottom KEYS_AT
# below it, in a strip FOOTER high.
MARGIN = 24
RADIUS = 12
FOOTER = 84
KEYS_AT = 58
# At the end a title card fades in over the window, shows for CARD seconds,
# then fades into the first shot as the loop starts again.
LOOP_FADE = 0.6
CARD_FADE = 0.6
CARD = 5.0
LOGO = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../docs/public/logo.svg")
TITLE_FONT = "Adwaita Sans Bold 76px"
LINK_FONT = "Adwaita Sans 30px"
KEY_FONT = "Adwaita Sans Bold 17px"
KEY_FADE = 0.12
POINTER_FADE = 0.2
# Ease-in-out, for the pointer's moves.
EASE = "cubic-bezier(0.45,0,0.25,1)"
# A page's scroll, which starts and stops gently as wheel scrolling does.
PAGE_EASE = "cubic-bezier(0.4,0,0.2,1)"


def text(conv, string, font_desc, color):
    """Text as glyph paths, with its baseline at 0; returns it and its
    width."""
    font = conv.font(font_desc)
    k = font.size / font.upem
    gids = [font.order.index(font.cmap[ord(c)]) if ord(c) in font.cmap else 0 for c in string]
    pen = 0
    uses = []
    for gid in gids:
        key = ("glyph", font.key, gid)
        outline = None if key in conv.ids else font.outline(gid)
        if key in conv.ids or outline:
            ident = conv.define(key, lambda i: f'<path id="{i}" d="{outline}"/>')
            uses.append(f'<use href="#{ident}" x="{round(pen)}"/>')
        pen += font.advance(gid)
    return f'<g fill="{color}" transform="scale({k:.6g})">{"".join(uses)}</g>', pen * k


def keycaps(conv, keys, cx, bottom):
    """Keycaps for keys held together, centered on cx, on a dark backing."""
    height, pad, gap = 34, 11, 6
    caps = []
    x = 0.0
    for i, key in enumerate(keys):
        if i:
            x += gap
        label, width = text(conv, key, KEY_FONT, "#ffffff")
        cap = max(width + 2 * pad, height)
        caps.append((x, cap, label, width))
        x += cap
    left, top = cx - x / 2, bottom - height
    out = [f'<rect x="{fmt(left - 10)}" y="{fmt(top - 10)}" width="{fmt(x + 20)}" height="{height + 20}" '
           f'rx="13" fill="#16181c" fill-opacity="0.86"/>']
    for x, cap, label, width in caps:
        out.append(f'<rect x="{fmt(left + x)}" y="{fmt(top)}" width="{fmt(cap)}" height="{height}" rx="7" '
                   f'fill="#3a3f47" stroke="#5c636e"/>')
        out.append(f'<g transform="translate({fmt(left + x + (cap - width) / 2)} {fmt(top + 23)})">{label}</g>')
    return "".join(out)


# An arrow pointer with its tip at 0,0, as Adwaita's is.
POINTER = ('<path d="M0 0V17.5L4.6 13.3L7.6 20.2L10.6 18.9L7.6 12.1H13.5Z" fill="#fff" stroke="#000" '
           'stroke-width="1.2" stroke-linejoin="round"/>')


class Keyframes:
    """@keyframes for one element, from (seconds, value) stops."""

    def __init__(self, total):
        self.total = total
        self.rules = []

    def pct(self, seconds):
        return min(max(seconds / self.total * 100, 0.0), 100.0)

    def make(self, name, prop, stops, timing="step-end", selector=None):
        """With `prop` None, each stop's value is its declarations. The
        animation is the element's with id `name`, or those `selector`
        picks."""
        out = []
        last = -1.0
        for stop in stops:
            seconds, value = stop[:2]
            ease = stop[2] if len(stop) > 2 else None
            p = max(self.pct(seconds), last + 0.0001)
            last = p
            rule = (value if prop is None else f"{prop}:{value}") + (
                f";animation-timing-function:{ease}" if ease else "")
            out.append(f"{p:.4f}%{{{rule}}}")
        self.rules.append(f"@keyframes {name}{{{''.join(out)}}}"
                          f"{selector or '#' + name}{{animation-name:{name};animation-timing-function:{timing}}}")


def title_card(conv, w, h):
    """Insulr's logo and name, its website and its repository, centered on
    the window."""
    with open(LOGO, "rb") as f:
        logo = base64.b64encode(f.read()).decode()
    size = 168
    top = h / 2 - 190
    title, title_w = text(conv, "Insulr", TITLE_FONT, "#ffffff")
    site, site_w = text(conv, "insulr.dev", LINK_FONT, "#d7b4f3")
    repo, repo_w = text(conv, "github.com/insulr/insulr", LINK_FONT, "#a4a4ad")
    return (
        f'<rect width="{w}" height="{h}" fill="url(#card-bg)"/>'
        f'<image x="{fmt(w / 2 - size / 2)}" y="{fmt(top)}" width="{size}" height="{size}" '
        f'href="data:image/svg+xml;base64,{logo}"/>'
        f'<g transform="translate({fmt(w / 2 - title_w / 2)} {fmt(top + size + 86)})">{title}</g>'
        f'<g transform="translate({fmt(w / 2 - site_w / 2)} {fmt(top + size + 160)})">{site}</g>'
        f'<g transform="translate({fmt(w / 2 - repo_w / 2)} {fmt(top + size + 206)})">{repo}</g>'
    )


# How long the arc of an agent at work takes to turn once, as in the app
# (TURN_MS in crates/insulr-gtk/src/cue.rs), which turns it in 12 steps.
TURN = 1.1
# How long an element has to be for using it again to be shorter.
WORTH_SHARING = 90
# What node2svg gives an arc that turns.
TURNING = 'class="turn"'
# An element's start tag, end tag or whole self, in what node2svg writes.
TAG = re.compile(r"<(/?)([\w:-]+)[^>]*?(/?)>")
NAME = re.compile(r"<[\w:-]+")


def parse(body):
    """A shot's elements as (text, tag, elements) items. An element that's
    small or holds only empty elements is drawn whole, its text all of it
    and its tag None; any other has its start tag as its text, and the
    elements in it."""
    top, stack = [], []
    for m in TAG.finditer(body):
        if m.group(1):
            start, at, items = stack.pop()
            whole = body[at:m.end()]
            if len(whole) <= SHARED or all(i[1] is None and i[0].endswith("/>") for i in items):
                item = (whole, None, None)
            else:
                item = (start, m.group(2), items)
        elif m.group(3):
            item = (m.group(0), None, None)
        else:
            stack.append((m.group(0), m.start(), []))
            continue
        (stack[-1][2] if stack else top).append(item)
    return top


class Part:
    """An element of one or more shots, in each the same."""

    __slots__ = ("parts", "shots", "tag", "text")

    def __init__(self, item, shot):
        self.text, self.tag, items = item
        self.parts = None if items is None else [Part(i, shot) for i in items]
        self.shots = {shot}


def merge(parts, items, shot):
    """Adds a shot's elements to the parts of the shots before it, in an
    order that keeps every shot's: an element that's there already gains
    the shot, and the rest are added."""
    matcher = difflib.SequenceMatcher(None, [p.text for p in parts], [i[0] for i in items], autojunk=False)
    out, a0, b0 = [], 0, 0
    for a, b, n in matcher.get_matching_blocks():
        out += parts[a0:a]
        out += [Part(i, shot) for i in items[b0:b]]
        for part, item in zip(parts[a:a + n], items[b:b + n]):
            part.shots.add(shot)
            if part.parts is not None:
                merge(part.parts, item[2], shot)
            out.append(part)
        a0, b0 = a + n, b + n
    parts[:] = out


def count(parts, counts):
    """How often each element that's drawn whole is among the parts."""
    for part in parts:
        if part.parts is None:
            counts[part.text] += 1
        else:
            count(part.parts, counts)


def emit(parts, shots, mark, out, again):
    """The parts as SVG, those that show in other shots than the element
    they're in marked with the class `mark` gives for their shots. `again`
    gives the id to use for one that's drawn more than once."""
    for part in parts:
        extra = "" if part.shots == shots else f' class="{mark(part.shots)}"'
        ident = again(part.text) if part.parts is None else None
        if ident:
            out.append(f'<use href="#{ident}"{extra}/>')
            continue
        name = NAME.match(part.text).end()
        out.append(part.text[:name] + extra + part.text[name:])
        if part.parts is not None:
            emit(part.parts, part.shots, mark, out, again)
            out.append(f"</{part.tag}>")


def main():
    recording, out_path = sys.argv[1:3]
    with open(os.path.join(recording, "timeline.json")) as f:
        timeline = json.load(f)
    w, h = timeline["size"]
    total = timeline["length"] + CARD_FADE + CARD + LOOP_FADE
    conv = Converter()
    css = Keyframes(total)

    def frame(name, view=None):
        with open(os.path.join(recording, name + ".node")) as f:
            return conv.frame(f.read(), (w, h), view)

    # Each shot as SVG, those that look the same as the one before joined
    # to it.
    shots = []
    for item in timeline["frames"]:
        body = frame(item["frame"])
        if shots and shots[-1]["body"] == body and not item.get("slide"):
            continue
        shots.append({"t": item["t"], "body": body, "poster": item.get("poster", False), "frame": item["frame"],
                      "slide": item.get("slide")})
    poster = next((i for i, s in enumerate(shots) if s["poster"]), len(shots) - 1)

    # The shots as one drawing, in which each element shows in the shots
    # that have it. Drawing each shot whole, even from definitions they
    # share, has the browser build every shot's elements, which for a few
    # hundred shots takes it seconds before it shows any.
    parts = []
    for i, shot in enumerate(shots):
        merge(parts, parse(shot["body"]), i)

    # Each shot shows from its time until the next one's, the last until
    # the title card has faded in over it, and the first again under the
    # card as that fades out for the loop to start again. An element shows
    # while any of its shots do.
    # Elements step between visible and hidden rather than fade: browsers
    # give every element whose opacity animates a layer of its own, and a
    # whole window's worth of them for each shot runs them out of memory.
    hidden, shown = "visibility:hidden", "visibility:visible"
    hide = timeline["length"] + CARD_FADE
    spans = [(s["t"], shots[i + 1]["t"] if i + 1 < len(shots) else hide) for i, s in enumerate(shots)]
    marks = {}

    def mark(group):
        """The classes of the elements that show in a group of shots."""
        group = frozenset(group)
        if group not in marks:
            ident = f"f{len(marks):x}"
            times = []
            for i in sorted(group):
                start, end = spans[i]
                if times and times[-1] == (start, hidden):
                    times[-1] = (end, hidden)
                else:
                    times += [(start, shown), (end, hidden)]
            if 0 in group:
                times.append((total - LOOP_FADE, shown))
            if times[0][0] > 0:
                times.insert(0, (0, hidden))
            times.append((total, times[0][1]))
            css.make(ident, None, times, selector="." + ident)
            marks[group] = f"s a {ident}" + " p" * (poster in group)
        return marks[group]

    # An element that's drawn in several places, as a line of a terminal is
    # while its pane moves, is written once.
    counts = collections.Counter()
    count(parts, counts)

    def again(whole):
        # An animation in what a `use` draws isn't among the document's, which
        # video.py moves.
        if counts[whole] < 2 or len(whole) < WORTH_SHARING or " id=" in whole or TURNING in whole:
            return None
        name = NAME.match(whole).end()
        return conv.define(("again", whole), lambda i: f'{whole[:name]} id="{i}"{whole[name:]}')

    every = set(range(len(shots)))
    drawn = [f'<g class="{mark(every)}">']
    emit(parts, every, mark, drawn, again)
    bodies = ["".join(drawn) + "</g>"]

    # Slides, over the `seconds` before a shot that has one: the shot before
    # moves up a page by as far as it scrolled, as this one moves in.
    for i, shot in enumerate(shots):
        slide = shot["slide"]
        if not slide or i == 0:
            continue
        x, y, sw, sh = (slide[k] for k in ("x", "y", "width", "height"))
        dy = -slide["dy"]
        if abs(dy) > sh:
            print(f"animate: {shot['frame']} scrolls further than its page shows, so it has gaps", file=sys.stderr)
        place = conv.define(("slide-place", x, y, sw, sh), lambda d: (
            f'<clipPath id="{d}"><rect x="{fmt(x)}" y="{fmt(y)}" width="{fmt(sw)}" height="{fmt(sh)}"/></clipPath>'))
        end = shot["t"]
        start = end - slide["seconds"]
        css.make(f"v{i}", None, [(0, hidden), (start, shown), (end, hidden), (total, hidden)])
        slid = [(0, 0), (start, 0, PAGE_EASE), (end, 1), (total, 1)]
        move = lambda k: f"translate(0px,{k * dy:.2f}px)"  # noqa: E731
        css.make(f"o{i}", "transform", [(t, move(k), *e) for t, k, *e in slid])
        css.make(f"n{i}", "transform", [(t, move(k - 1), *e) for t, k, *e in slid])
        # Each moves only what it shows there, clipped before it moves.
        old, new = (frame(shots[j]["frame"], (x, y, sw, sh)) for j in (i - 1, i))
        bodies.append(f'<g id="v{i}" class="s a" clip-path="url(#{place})">'
                      f'<g id="o{i}" class="a"><g clip-path="url(#{place})">{old}</g></g>'
                      f'<g id="n{i}" class="a"><g clip-path="url(#{place})">{new}</g></g></g>')

    # The title card, over the window as the scene ends, until the loop
    # starts again.
    card_at = timeline["length"]
    css.make("card", "opacity", [(0, 0), (card_at, 0, "linear"), (card_at + CARD_FADE, 1),
                                 (total - LOOP_FADE, 1, "linear"), (total, 0)])
    card = f'<g id="card" class="o a">{title_card(conv, w, h)}</g>'

    # The keys pressed, under the window, from when they go down until a
    # moment after. Keys that follow on from others replace them at once.
    keys = []
    pressed = sorted(timeline["keys"], key=lambda k: k["t"])
    for n, item in enumerate(pressed):
        start, until = item["t"], item["until"]
        after = n > 0 and pressed[n - 1]["until"] >= start - 0.05
        before = n + 1 < len(pressed) and pressed[n + 1]["t"] <= until + 0.05
        fade_in = 0.0001 if after else KEY_FADE
        fade_out = 0.0001 if before else KEY_FADE * 2
        ident = f"k{n}"
        css.make(ident, "opacity", [(0, 0), (start - fade_in, 0, "linear"), (start, 1), (until, 1, "linear"),
                                    (until + fade_out, 0), (total, 0)])
        keys.append(f'<g id="{ident}" class="o a">{keycaps(conv, item["keys"], w / 2, h + KEYS_AT)}</g>')

    # The pointer, moving from stop to stop while it shows, from a stop
    # that shows it to one that hides it, with a ring where it clicks.
    pointer = ""
    stops = timeline.get("pointer", [])
    if stops:
        moves = [(s["t"], f"translate({fmt(s['x'])}px,{fmt(s['y'])}px)", EASE) for s in stops]
        css.make("pm", "transform", [(0, moves[0][1])] + moves + [(total, moves[-1][1])], timing=EASE)
        seen = [(0, 0)]
        for s in stops:
            if s.get("show"):
                seen += [(s["t"], 0, "linear"), (s["t"] + POINTER_FADE, 1)]
            elif s.get("hide"):
                seen += [(s["t"], 1, "linear"), (s["t"] + POINTER_FADE, 0)]
        css.make("po", "opacity", seen + [(total, 0)])
        rings = []
        for n, s in enumerate(x for x in stops if x.get("click")):
            ident = f"r{n}"
            t = s["t"]
            css.make(ident, "transform", [(0, "scale(0.2)"), (t, "scale(0.2)", "ease-out"), (t + 0.45, "scale(1)"),
                                          (total, "scale(1)")])
            css.make(ident + "o", "opacity", [(0, 0), (t, 0.55, "ease-out"), (t + 0.45, 0), (total, 0)])
            rings.append(f'<g transform="translate({fmt(s["x"])} {fmt(s["y"])})"><g id="{ident}o" class="o a">'
                         f'<circle id="{ident}" class="a" r="18" fill="#ffffff" fill-opacity="0.35" '
                         f'stroke="#ffffff" stroke-width="2"/></g></g>')
        pointer = "".join(rings) + f'<g id="po" class="o a"><g id="pm" class="a">{POINTER}</g></g>'

    style = (f".a{{animation-duration:{total:g}s;animation-iteration-count:infinite}}"
             ".s{visibility:hidden}.p{visibility:visible}.o{opacity:0}"
             f"@keyframes turn{{to{{transform:rotate(360deg)}}}}.turn{{animation:turn {TURN}s linear infinite}}"
             "#pm,[id^=r],[id^=o],[id^=n]{transform-box:view-box;transform-origin:0 0}" + "".join(css.rules))
    conv.defs["card-bg"] = ('<radialGradient id="card-bg" cx="50%" cy="42%" r="75%">'
                            '<stop offset="0" stop-color="#2c2236"/><stop offset="1" stop-color="#18171b"/>'
                            '</radialGradient>')
    conv.defs["window"] = f'<clipPath id="window"><rect width="{w}" height="{h}" rx="{RADIUS}"/></clipPath>'
    conv.defs["shadow"] = ('<filter id="shadow" x="-10%" y="-10%" width="120%" height="125%">'
                           '<feGaussianBlur stdDeviation="9"/></filter>')
    inner = (
        f"<style>{style}</style>"
        + conv.defs_svg()
        + f'<g transform="translate({MARGIN} {MARGIN})">'
        + f'<rect width="{w}" height="{h}" rx="{RADIUS}" y="5" fill="#000" fill-opacity="0.35" filter="url(#shadow)"/>'
        + '<g clip-path="url(#window)">' + "".join(bodies) + pointer + card + "</g>"
        + f'<rect x="0.5" y="0.5" width="{w - 1}" height="{h - 1}" rx="{RADIUS}" fill="none" stroke="#ffffff" '
        + 'stroke-opacity="0.12"/>'
        + "".join(keys)
        + "</g>"
    )
    with open(out_path, "w") as f:
        f.write(svg(w + 2 * MARGIN, h + MARGIN + FOOTER, inner))
    size = os.path.getsize(out_path)
    print(f"animate: {len(shots)} shots, {total:.1f} s, {size // 1024} KB", file=sys.stderr)


if __name__ == "__main__":
    main()
