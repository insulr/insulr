"""Draws the shots of a recording that scene.py names as stills, twice their
size and with the corners a window has, for the software centers' pages
(data/dev.insulr.Insulr.metainfo.xml).

    python3 stills.py RECORDING OUT_DIR

Writes OUT_DIR/NAME.png for each. Needs rsvg-convert.
"""

import json
import os
import subprocess
import sys

from node2svg import Converter, size_of, svg

RADIUS = 12


def main():
    recording, out = sys.argv[1:3]
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(recording, "timeline.json")) as f:
        shots = [shot for shot in json.load(f)["frames"] if "still" in shot]
    for shot in shots:
        node = os.path.join(recording, shot["frame"] + ".node")
        w, h = size_of(node)
        conv = Converter()
        with open(node) as f:
            body = conv.frame(f.read(), (w, h))
        conv.defs["window"] = f'<clipPath id="window"><rect width="{w}" height="{h}" rx="{RADIUS}"/></clipPath>'
        drawn = svg(w, h, conv.defs_svg() + f'<g clip-path="url(#window)">{body}</g>')
        path = os.path.join(out, shot["still"] + ".png")
        subprocess.run(["rsvg-convert", "--zoom", "2", "--output", path], input=drawn.encode(), check=True)
        print(f"stills: {path}, {os.path.getsize(path) // 1024} KB", file=sys.stderr)


if __name__ == "__main__":
    main()
