"""Turns GTK render nodes (what GtkInspector or capture mode saves as .node)
into SVG that needs nothing outside itself: glyphs become paths from the
fonts fontconfig picks, textures become embedded WebP images.

    python3 node2svg.py IN.node OUT.svg

As a module, a Converter turns several frames into SVG bodies that share
one set of definitions, which is what animate.py does.
"""

import base64
import gzip
import hashlib
import io
import json
import math
import re
import subprocess
import sys

from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from PIL import Image

# Parsing


class Node:
    def __init__(self, kind, name=None):
        self.kind = kind
        self.name = name
        self.props = {}
        self.children = []

    def __repr__(self):
        return f"Node({self.kind})"


class Ref:
    """A reference to a node, path or texture named earlier."""

    def __init__(self, name):
        self.name = name


class Block:
    """A braced value: a path's strings, or a texture's description."""

    def __init__(self, name=None):
        self.name = name
        self.props = {}
        self.strings = []


# The size from which Converter(share=True) draws a part once and uses it.
SHARED = 300

# Properties whose values are text, kept as written.
RAW = {"glyphs", "font", "message", "fourcc"}


class Parser:
    def __init__(self, text):
        self.t = text
        self.i = 0
        # Each named node, and each named texture or path, by its name:
        # where it's first drawn can be out of view, and left out.
        self.names = {}
        self.values = {}

    def ws(self):
        t = self.t
        while self.i < len(t):
            if t[self.i].isspace():
                self.i += 1
            elif t.startswith("/*", self.i):
                end = t.find("*/", self.i + 2)
                self.i = len(t) if end < 0 else end + 2
            else:
                break

    def peek(self):
        self.ws()
        return self.t[self.i] if self.i < len(self.t) else ""

    def expect(self, c):
        if self.peek() != c:
            raise ValueError(f"expected {c!r} at {self.i}: {self.t[self.i:self.i + 40]!r}")
        self.i += 1

    def maybe(self, c):
        if self.peek() == c:
            self.i += 1
            return True
        return False

    def ident(self):
        self.ws()
        m = re.compile(r"[A-Za-z_-][A-Za-z0-9_-]*").match(self.t, self.i)
        if not m:
            raise ValueError(f"expected a name at {self.i}: {self.t[self.i:self.i + 40]!r}")
        self.i = m.end()
        return m.group()

    def string(self):
        self.expect('"')
        out = []
        t = self.t
        while True:
            c = t[self.i]
            self.i += 1
            if c == '"':
                return "".join(out)
            if c != "\\":
                out.append(c)
                continue
            n = t[self.i]
            if n == "\n":
                self.i += 1
            elif re.match(r"[0-9a-fA-F]", n):
                m = re.compile(r"[0-9a-fA-F]{1,6} ?").match(t, self.i)
                out.append(chr(int(m.group().strip(), 16)))
                self.i = m.end()
            else:
                out.append(n)
                self.i += 1

    def raw(self):
        """Everything up to the `;` or `}` that ends a value."""
        start = self.i
        depth = 0
        t = self.t
        while self.i < len(t):
            c = t[self.i]
            if c == '"':
                self.string()
                continue
            if c in "([":
                depth += 1
            elif c in ")]":
                depth -= 1
            elif depth == 0 and c in ";}":
                break
            self.i += 1
        return t[start:self.i].strip()

    def ahead_is_braced(self):
        """Whether a name, maybe followed by a string, then `{` comes next."""
        save = self.i
        try:
            self.ident()
            if self.peek() == '"':
                self.string()
            return self.peek() == "{"
        except (ValueError, IndexError):
            return False
        finally:
            self.i = save

    def node(self):
        kind = self.ident()
        name = self.string() if self.peek() == '"' else None
        node = Node(kind, name)
        if name:
            self.names[name] = node
        self.expect("{")
        while self.peek() != "}":
            if kind == "container":
                if self.peek() == '"':
                    node.children.append(Ref(self.string()))
                    self.maybe(";")
                else:
                    node.children.append(self.node())
                continue
            key = self.ident()
            self.expect(":")
            node.props[key] = self.raw() if key in RAW else self.value()
            self.maybe(";")
        self.expect("}")
        return node

    def block(self, name=None):
        block = Block(name)
        self.expect("{")
        while self.peek() != "}":
            if self.peek() == '"':
                block.strings.append(self.string())
            else:
                key = self.ident()
                self.expect(":")
                block.props[key] = self.raw() if key in RAW else self.value()
            self.maybe(";")
        self.expect("}")
        return block

    def value(self):
        c = self.peek()
        if c == '"':
            s = self.string()
            if self.peek() == "{":
                value = self.block(s)
            elif self.ahead_is_braced():
                value = ("named", s, self.node())
            else:
                rest = self.raw()
                if not rest:
                    return Ref(s)
                value = ("named", s, rest)
            self.values[s] = value
            return value
        if c == "{":
            return self.block()
        if self.ahead_is_braced():
            return self.node()
        return self.raw()

    def document(self):
        nodes = []
        while self.peek():
            nodes.append(self.node())
        if len(nodes) == 1:
            return nodes[0]
        root = Node("container")
        root.children = nodes
        return root


# Values


def numbers(text):
    return [float(x) for x in re.findall(r"[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?", text)]


def fmt(x):
    x = round(x, 2)
    if x == int(x):
        return str(int(x))
    return f"{x:.2f}".rstrip("0").rstrip(".")


NAMED = {"transparent": (0, 0, 0, 0), "black": (0, 0, 0, 1), "white": (1, 1, 1, 1)}


def color(text):
    """RGBA in 0..1 from rgb(), rgba(), color(srgb ...) or a name."""
    text = text.strip()
    if text in NAMED:
        return NAMED[text]
    if text.startswith("#"):
        h = text[1:]
        if len(h) in (3, 4):
            h = "".join(c * 2 for c in h)
        v = [int(h[i:i + 2], 16) / 255 for i in range(0, len(h), 2)]
        return tuple(v + [1.0] * (4 - len(v)))
    n = numbers(text)
    if text.startswith("rgb"):
        r, g, b = (x / 255 for x in n[:3])
        return (r, g, b, n[3] if len(n) > 3 else 1.0)
    if text.startswith("color("):
        space = text[6:].split()[0]
        r, g, b = n[:3]
        a = n[3] if "/" in text else 1.0
        if space in ("oklab", "oklch"):
            lightness, x, y = r, g, b
            if space == "oklch":
                x, y = g * math.cos(math.radians(b)), g * math.sin(math.radians(b))
            r, g, b = oklab_to_linear(lightness, x, y)
            space = "srgb-linear"
        if space == "srgb-linear":
            r, g, b = (encode_srgb(v) for v in (r, g, b))
        elif space != "srgb":
            raise ValueError(f"unknown color space in {text!r}")
        return (r, g, b, a)
    raise ValueError(f"unknown color {text!r}")


def oklab_to_linear(lightness, a, b):
    """OKLab to linear sRGB, as in Björn Ottosson's definition."""
    l_ = (lightness + 0.3963377774 * a + 0.2158037573 * b) ** 3
    m_ = (lightness - 0.1055613458 * a - 0.0638541728 * b) ** 3
    s_ = (lightness - 0.0894841775 * a - 1.2914855480 * b) ** 3
    return (
        4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_,
        -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_,
        -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_,
    )


def encode_srgb(v):
    v = min(max(v, 0.0), 1.0)
    return 12.92 * v if v <= 0.0031308 else 1.055 * v ** (1 / 2.4) - 0.055


def paint(rgba):
    """`fill`-style attributes for a color, empty for a transparent one."""
    r, g, b, a = (min(max(v, 0.0), 1.0) for v in rgba)
    hexed = "#%02x%02x%02x" % tuple(round(v * 255) for v in (r, g, b))
    return hexed, a


def rect(text):
    x, y, w, h = numbers(text)[:4]
    return x, y, w, h


def rounded(text):
    """A rounded rect: (x, y, w, h, [(rx, ry) for tl, tr, br, bl])."""
    parts = text.split("/")
    x, y, w, h = numbers(parts[0])[:4]
    horiz = numbers(parts[1]) if len(parts) > 1 else [0]
    vert = numbers(parts[2]) if len(parts) > 2 else horiz

    def four(v):
        v = v or [0]
        return [v[0], v[1 % len(v)], v[2 % len(v)], v[(1 if len(v) > 1 else 0) if len(v) < 4 else 3]]

    hs, vs = four(horiz), four(vert)
    if len(horiz) == 3:
        hs[3] = horiz[1]
    if len(vert) == 3:
        vs[3] = vert[1]
    return x, y, w, h, list(zip(hs, vs))


def rounded_path(rr):
    x, y, w, h, corners = rr
    (tlx, tly), (trx, try_), (brx, bry), (blx, bly) = corners
    if not any(a or b for a, b in corners):
        return f"M{fmt(x)} {fmt(y)}h{fmt(w)}v{fmt(h)}h{fmt(-w)}z"
    d = [f"M{fmt(x + tlx)} {fmt(y)}", f"H{fmt(x + w - trx)}"]
    if trx and try_:
        d.append(f"A{fmt(trx)} {fmt(try_)} 0 0 1 {fmt(x + w)} {fmt(y + try_)}")
    d.append(f"V{fmt(y + h - bry)}")
    if brx and bry:
        d.append(f"A{fmt(brx)} {fmt(bry)} 0 0 1 {fmt(x + w - brx)} {fmt(y + h)}")
    d.append(f"H{fmt(x + blx)}")
    if blx and bly:
        d.append(f"A{fmt(blx)} {fmt(bly)} 0 0 1 {fmt(x)} {fmt(y + h - bly)}")
    d.append(f"V{fmt(y + tly)}")
    if tlx and tly:
        d.append(f"A{fmt(tlx)} {fmt(tly)} 0 0 1 {fmt(x + tlx)} {fmt(y)}")
    return "".join(d) + "z"


def shrink(rr, top, right, bottom, left):
    x, y, w, h, corners = rr
    (tlx, tly), (trx, try_), (brx, bry), (blx, bly) = corners
    return (
        x + left,
        y + top,
        max(w - left - right, 0),
        max(h - top - bottom, 0),
        [
            (max(tlx - left, 0), max(tly - top, 0)),
            (max(trx - right, 0), max(try_ - top, 0)),
            (max(brx - right, 0), max(bry - bottom, 0)),
            (max(blx - left, 0), max(bly - bottom, 0)),
        ],
    )


def grow(rr, by):
    return shrink(rr, -by, -by, -by, -by)


def path_data(text):
    """GSK path syntax is SVG's plus O, a conic; those become quadratics,
    which is close for the weights GTK uses."""
    if "O" not in text:
        return re.sub(r"\s+", " ", text).strip()
    out = []
    for cmd, args in re.findall(r"([A-Za-z])([^A-Za-z]*)", text):
        n = numbers(args)
        if cmd in "Oo":
            for i in range(0, len(n), 5):
                x1, y1, x2, y2, _w = n[i:i + 5]
                out.append(f"{'Q' if cmd == 'O' else 'q'}{fmt(x1)} {fmt(y1)} {fmt(x2)} {fmt(y2)}")
        else:
            out.append(cmd + " ".join(fmt(v) for v in n))
    return " ".join(out)


def scale_translate(svg_transform):
    """(sx, sy, tx, ty) for an SVG transform that only translates and
    scales, else None."""
    sx, sy, tx, ty = 1.0, 1.0, 0.0, 0.0
    for fn, args in re.findall(r"(\w+)\(([^)]*)\)", svg_transform):
        n = numbers(args)
        if fn == "translate":
            tx, ty = tx + sx * n[0], ty + sy * n[1]
        elif fn == "scale" and n[0] > 0 and n[1] > 0:
            sx, sy = sx * n[0], sy * n[1]
        else:
            return None
    return sx, sy, tx, ty


def transform(text):
    """GSK transforms as SVG ones; 3D parts are flattened or dropped."""
    out = []
    for fn, args in re.findall(r"([a-zA-Z0-9]+)\(([^)]*)\)", text):
        n = numbers(args)
        if fn in ("translate", "translate3d"):
            out.append(f"translate({fmt(n[0])} {fmt(n[1] if len(n) > 1 else 0)})")
        elif fn in ("scale", "scale3d"):
            out.append(f"scale({fmt(n[0])} {fmt(n[1] if len(n) > 1 else n[0])})")
        elif fn in ("rotate", "rotateZ"):
            out.append(f"rotate({fmt(n[0])})")
        elif fn == "matrix":
            out.append("matrix(" + " ".join(f"{v:.6g}" for v in n[:6]) + ")")
        elif fn == "matrix3d":
            a, b, _, _, c, d, _, _, _, _, _, _, e, f = n[:14]
            out.append(f"matrix({a:.6g} {b:.6g} {c:.6g} {d:.6g} {e:.6g} {f:.6g})")
        elif fn == "skew":
            out.append(f"skewX({fmt(n[0])}) skewY({fmt(n[1] if len(n) > 1 else 0)})")
        elif fn in ("skewX", "skewY"):
            out.append(f"{fn}({fmt(n[0])})")
    return " ".join(out)


# Fonts

WEIGHTS = {
    "thin": 100, "ultra-light": 200, "extra-light": 200, "ultralight": 200, "light": 300,
    "semi-light": 350, "book": 380, "regular": 400, "medium": 500, "semi-bold": 600,
    "semibold": 600, "demi-bold": 600, "bold": 700, "ultra-bold": 800, "extra-bold": 800,
    "heavy": 900, "black": 900, "ultra-heavy": 1000,
}
SLANTS = {"italic", "oblique"}


class Font:
    def __init__(self, description):
        description, _, variations = description.partition(" @")
        axes = {k: float(v) for k, v in re.findall(r"(\w+)=([-\d.]+)", variations)}
        words = description.split()
        size = words.pop()
        self.size = float(size[:-2]) if size.endswith("px") else float(size) * 96 / 72
        weight, slant = axes.get("wght", 400), None
        while words and (words[-1].lower() in WEIGHTS or words[-1].lower() in SLANTS):
            w = words.pop().lower()
            if w in SLANTS:
                slant = w
            else:
                weight = WEIGHTS[w]
        family = " ".join(words).rstrip(",")
        pattern = f"{family}:weight={weight_to_fc(weight)}" + (f":slant={slant}" if slant else "")
        found = subprocess.run(
            ["fc-match", "-f", "%{file}\t%{index}", pattern], capture_output=True, text=True, check=True
        ).stdout
        file, index = found.split("\t")
        self.file = file
        self.font = TTFont(file, fontNumber=int(index) & 0xFFFF, lazy=True)
        location = {}
        if "fvar" in self.font:
            for axis in self.font["fvar"].axes:
                tag = axis.axisTag
                if tag in axes:
                    location[tag] = axes[tag]
                elif tag == "wght":
                    location[tag] = weight
                elif tag == "slnt" and slant:
                    location[tag] = axis.minValue
                if tag in location:
                    location[tag] = min(max(location[tag], axis.minValue), axis.maxValue)
        self.glyphs = self.font.getGlyphSet(location=location or None)
        self.order = self.font.getGlyphOrder()
        self.cmap = self.font.getBestCmap()
        self.upem = self.font["head"].unitsPerEm
        self.key = hashlib.sha1(f"{file}{index}{location}".encode()).hexdigest()[:6]

    def glyph_name(self, gid):
        return self.order[gid] if gid < len(self.order) else ".notdef"

    def advance(self, gid):
        return self.glyphs[self.glyph_name(gid)].width

    def outline(self, gid):
        pen = SVGPathPen(self.glyphs, ntos=lambda v: str(round(v)))
        self.glyphs[self.glyph_name(gid)].draw(TransformPen(pen, (1, 0, 0, -1, 0, 0)))
        return pen.getCommands()


def weight_to_fc(weight):
    # fontconfig's own scale
    table = [(100, 0), (200, 40), (300, 50), (350, 55), (380, 75), (400, 80), (500, 100),
             (600, 180), (700, 200), (800, 205), (900, 210), (1000, 215)]
    for css, fc in table:
        if weight <= css:
            return fc
    return 215


def glyph_runs(text):
    """The glyphs value: strings of ASCII characters and `gid width [dx dy]`
    entries, separated by commas."""
    p = Parser(text)
    out = []
    while p.peek():
        if p.peek() == '"':
            out.append(p.string())
        else:
            start = p.i
            while p.i < len(p.t) and p.t[p.i] != ",":
                p.i += 1
            out.append(numbers(p.t[start:p.i]) + ["same-cluster"] * ("same-cluster" in p.t[start:p.i]))
        p.maybe(",")
    return out


# Textures


class Textures(dict):
    """The images of a frame's named textures, each made when it's first
    used: what names one can be out of sight, and left out."""

    def __init__(self, values):
        super().__init__()
        self.values = values

    def __missing__(self, name):
        return texture_image(self.values[name], self)


def texture_image(value, named):
    """A PIL image from a texture value: a data URL or a dmabuf block."""
    if isinstance(value, Ref):
        return named[value.name]
    name = None
    if isinstance(value, tuple):
        _, name, value = value
    if isinstance(value, Node) or isinstance(value, Block):
        image = raw_image(value.props)
        name = name or value.name
    else:
        m = re.search(r'url\("?data:([^;,]*)(;base64)?,([^")]*)', value, re.S)
        data = base64.b64decode(re.sub(r"\s", "", m.group(3)))
        image = Image.open(io.BytesIO(data))
        image.load()
    if name:
        named[name] = image
    return image


# Pixel layouts PIL reads, by dmabuf fourcc and by GdkMemoryFormat.
LAYOUTS = {
    "XR24": ("RGBX", "BGRX"), "AR24": ("RGBA", "BGRA"), "XB24": ("RGBX", "RGBX"), "AB24": ("RGBA", "RGBA"),
    "RX24": ("RGBX", "XBGR"), "BX24": ("RGBX", "XRGB"),
    "A8": ("L", "L"), "G8": ("L", "L"), "G8A8": ("LA", "LA"), "R8G8B8": ("RGB", "RGB"), "B8G8R8": ("RGB", "BGR"),
    "R8G8B8A8": ("RGBA", "RGBA"), "B8G8R8A8": ("RGBA", "BGRA"), "A8R8G8B8": ("RGBA", "ARGB"),
    "A8B8G8R8": ("RGBA", "ABGR"), "R8G8B8A8_PREMULTIPLIED": ("RGBA", "RGBa"),
    "B8G8R8A8_PREMULTIPLIED": ("RGBA", "BGRa"), "R8G8B8X8": ("RGBX", "RGBX"), "B8G8R8X8": ("RGBX", "BGRX"),
    # The names node files give memory textures.
    "RGBA8": ("RGBA", "RGBA"), "BGRA8": ("RGBA", "BGRA"), "ARGB8": ("RGBA", "ARGB"), "ABGR8": ("RGBA", "ABGR"),
    "RGBA8p": ("RGBA", "RGBa"), "BGRA8p": ("RGBA", "BGRa"), "RGB8": ("RGB", "RGB"), "BGR8": ("RGB", "BGR"),
    "RGBX8": ("RGBX", "RGBX"), "BGRX8": ("RGBX", "BGRX"), "XRGB8": ("RGBX", "XRGB"), "XBGR8": ("RGBX", "XBGR"),
    "GA8": ("LA", "LA"),
}


def raw_image(props):
    """A texture given as raw pixels: a dmabuf's or a memory texture's."""
    def num(key, default=0):
        v = props.get(key)
        return int(numbers(v)[0]) if isinstance(v, str) and numbers(v) else default

    layout = Parser(props["fourcc"]).string() if "fourcc" in props else props.get("format", "").strip()
    if layout not in LAYOUTS:
        raise ValueError(f"unsupported texture format {layout}")
    mode, rawmode = LAYOUTS[layout]
    width, height = num("width"), num("height")
    m = re.search(r'base64,([^")]*)', props["data"], re.S)
    data = gzip.decompress(base64.b64decode(re.sub(r"\s", "", m.group(1))))
    stride, offset = num("stride", width * len(mode)), num("offset")
    image = Image.frombuffer(mode, (width, height), data[offset:], "raw", rawmode, stride, 1)
    if layout == "A8":
        # Only coverage: white where it covers, for masks.
        alpha = image
        image = Image.new("RGBA", (width, height), "white")
        image.putalpha(alpha)
    return image.convert("RGB") if mode == "RGBX" else image


# Converting


class Converter:
    def __init__(self, prefix="", share=False):
        """With `share`, any part of a frame that's big enough is drawn
        once among the definitions and used from there, so that frames
        which differ a little, such as while typing, cost only what
        changed."""
        self.prefix = prefix
        self.share = share
        self.defs = {}
        self.ids = {}
        self.fonts = {}
        self.warned = set()

    def define(self, key, make):
        """The id of a definition, made once per distinct key."""
        if key not in self.ids:
            ident = f"{self.prefix}i{len(self.ids):x}"
            self.ids[key] = ident
            self.defs[ident] = make(ident)
        return self.ids[key]

    def warn(self, what):
        if what not in self.warned:
            self.warned.add(what)
            print(f"node2svg: {what}", file=sys.stderr)

    def defs_svg(self):
        return "<defs>" + "".join(self.defs.values()) + "</defs>"

    def frame(self, text, size=None, view=None):
        """A frame's SVG; with its size, what's outside it is left out, or
        with `view`, what's outside that x, y, width and height."""
        parser = Parser(text)
        root = parser.document()
        self.named = dict(parser.names)
        self.values = parser.values
        self.textures = Textures(parser.values)
        self.view = tuple(view) if view else (0, 0, *size) if size else None
        self.holes = []
        return self.render(root)

    def visible(self, x, y, w, h):
        """Whether a rect, in the current coordinates, can be seen. GTK
        snapshots the rows a list has scrolled away, clipped, and Insulr
        the panes under those on their way, with holes for them."""
        v = self.view
        if v is None:
            return True
        x0, y0 = max(x, v[0]), max(y, v[1])
        x1, y1 = min(x + w, v[0] + v[2]), min(y + h, v[1] + v[3])
        if x1 <= x0 or y1 <= y0:
            return False
        return not any(hx <= x0 and hy <= y0 and hx + hw >= x1 and hy + hh >= y1 for hx, hy, hw, hh in self.holes)

    def within(self, view, draw, holes=None):
        saved = self.view, self.holes
        self.view = view
        if holes is not None:
            self.holes = holes
        try:
            return draw()
        finally:
            self.view, self.holes = saved

    def resolve(self, node):
        if isinstance(node, Ref):
            return self.named[node.name]
        if node.name:
            self.named[node.name] = node
        return node

    def render(self, node):
        node = self.resolve(node)
        handler = getattr(self, "node_" + node.kind.replace("-", "_"), None)
        if handler is None:
            self.warn(f"{node.kind} nodes are drawn as their child only")
            child = node.props.get("child")
            return self.render(child) if child is not None else ""
        out = handler(node)
        if self.share and len(out) > SHARED:
            digest = hashlib.sha1(out.encode()).hexdigest()
            ident = self.define(("shared", digest), lambda i: f'<g id="{i}">{out}</g>')
            return f'<use href="#{ident}"/>'
        return out

    def child(self, node, key="child"):
        value = node.props.get(key)
        return "" if value is None else self.render(value)

    def node_container(self, node):
        return "".join(self.render(c) for c in node.children)

    def node_debug(self, node):
        message = node.props.get("message", "").strip().strip('"')
        if message.startswith("turning "):
            return self.turning(node, *message.split(" ", 2)[1:])
        return self.child(node)

    def node_subsurface(self, node):
        return self.child(node)

    node_isolation = node_subsurface

    def turning(self, node, size, ink):
        """The mark of an agent at work, in the middle of what it's given, as
        the app draws it (`paint` in crates/insulr-gtk/src/cue.rs): a faint
        ring, and an arc of the class `turn`, which animate.py turns."""
        x, y, w, h = rect(self.resolve(node.props["child"]).props["bounds"])
        if not self.visible(x, y, w, h):
            return ""
        fill, alpha = paint(color(ink))
        scale = float(size) / 16
        turn = 2 * math.pi * 0.3
        end = f"{fmt(5.3 * math.sin(turn))} {fmt(-5.3 * math.cos(turn))}"
        return (f'<g fill="none" stroke="{fill}" transform="translate({fmt(x + w / 2)} {fmt(y + h / 2)}) scale({fmt(scale)})">'
                f'<circle r="5.3" stroke-width="1.6" stroke-opacity="{fmt(0.26 * alpha)}"/>'
                f'<g class="turn"><path d="M0 -5.3A5.3 5.3 0 0 1 {end}" stroke-width="1.9" '
                f'stroke-opacity="{fmt(0.9 * alpha)}" stroke-linecap="round"/></g></g>')

    def node_transform(self, node):
        t = transform(node.props.get("transform", ""))
        view, holes = None, []
        m = scale_translate(t)
        if self.view and m:
            sx, sy, tx, ty = m
            view, *holes = (((x - tx) / sx, (y - ty) / sy, w / sx, h / sy) for x, y, w, h in [self.view, *self.holes])
        inner = self.within(view, lambda: self.child(node), holes)
        if not inner or not t:
            return inner
        return f'<g transform="{t}">{inner}</g>'

    def node_color(self, node):
        x, y, w, h = rect(node.props["bounds"])
        fill, a = paint(color(node.props["color"]))
        if a <= 0 or w <= 0 or h <= 0 or not self.visible(x, y, w, h):
            return ""
        op = f' fill-opacity="{fmt(a)}"' if a < 1 else ""
        return f'<rect x="{fmt(x)}" y="{fmt(y)}" width="{fmt(w)}" height="{fmt(h)}" fill="{fill}"{op}/>'

    def node_opacity(self, node):
        a = float(node.props.get("opacity", "1"))
        inner = self.child(node)
        if not inner or a <= 0:
            return ""
        return inner if a >= 1 else f'<g opacity="{fmt(a)}">{inner}</g>'

    def clip(self, d, inner):
        if not inner:
            return ""
        ident = self.define(("clip", d), lambda i: f'<clipPath id="{i}"><path d="{d}"/></clipPath>')
        return f'<g clip-path="url(#{ident})">{inner}</g>'

    def clipped(self, x, y, w, h):
        """Draws a clip node's child seeing only the clip's rect."""
        v = self.view
        if v is not None:
            x0, y0 = max(x, v[0]), max(y, v[1])
            x1, y1 = min(x + w, v[0] + v[2]), min(y + h, v[1] + v[3])
            if x1 <= x0 or y1 <= y0:
                return None
            x, y, w, h = x0, y0, x1 - x0, y1 - y0
            if not self.visible(x, y, w, h):
                return None
        return (x, y, w, h)

    def node_clip(self, node):
        x, y, w, h = rect(node.props["clip"])
        view = self.clipped(x, y, w, h)
        if view is None:
            return ""
        inner = self.within(view, lambda: self.child(node))
        return self.clip(rounded_path((x, y, w, h, [(0, 0)] * 4)), inner)

    def node_rounded_clip(self, node):
        rr = rounded(node.props["clip"])
        view = self.clipped(*rr[:4])
        if view is None:
            return ""
        inner = self.within(view, lambda: self.child(node))
        return self.clip(rounded_path(rr), inner)

    def node_border(self, node):
        rr = rounded(node.props["outline"])
        if not self.visible(*rr[:4]):
            return ""
        widths = numbers(node.props.get("widths", "1"))
        widths = [widths[i % len(widths)] if len(widths) != 3 else [widths[0], widths[1], widths[2], widths[1]][i]
                  for i in range(4)]
        colors = re.findall(r"(?:rgba?|color)\([^)]*\)|#[0-9a-fA-F]+|[a-z]+", node.props.get("colors", "black"))
        colors = [colors[i % len(colors)] if len(colors) != 3 else [colors[0], colors[1], colors[2],
                   colors[1]][i] for i in range(4)]
        used = {colors[i] for i in range(4) if widths[i] > 0}
        if not used:
            return ""
        inner = shrink(rr, *widths)
        if len(used) == 1:
            fill, a = paint(color(used.pop()))
            if a <= 0:
                return ""
            op = f' fill-opacity="{fmt(a)}"' if a < 1 else ""
            return f'<path d="{rounded_path(rr)}{rounded_path(inner)}" fill-rule="evenodd" fill="{fill}"{op}/>'
        # Sides of different colors: each side's trapezoid.
        x, y, w, h, _ = rr
        ix, iy, iw, ih, _ = inner
        sides = [
            (f"M{fmt(x)} {fmt(y)}H{fmt(x + w)}L{fmt(ix + iw)} {fmt(iy)}H{fmt(ix)}z", 0),
            (f"M{fmt(x + w)} {fmt(y)}V{fmt(y + h)}L{fmt(ix + iw)} {fmt(iy + ih)}V{fmt(iy)}z", 1),
            (f"M{fmt(x + w)} {fmt(y + h)}H{fmt(x)}L{fmt(ix)} {fmt(iy + ih)}H{fmt(ix + iw)}z", 2),
            (f"M{fmt(x)} {fmt(y + h)}V{fmt(y)}L{fmt(ix)} {fmt(iy)}V{fmt(iy + ih)}z", 3),
        ]
        out = []
        for d, i in sides:
            if widths[i] <= 0:
                continue
            fill, a = paint(color(colors[i]))
            if a > 0:
                op = f' fill-opacity="{fmt(a)}"' if a < 1 else ""
                out.append(f'<path d="{d}" fill="{fill}"{op}/>')
        return self.clip(rounded_path(rr) + rounded_path(inner), "".join(out)) if out else ""

    def blur_filter(self, region, radius):
        x, y, w, h = region
        sd = radius / 2
        pad = sd * 3
        key = ("blur", fmt(sd), fmt(x - pad), fmt(y - pad), fmt(w + 2 * pad), fmt(h + 2 * pad))
        return self.define(key, lambda i: (
            f'<filter id="{i}" filterUnits="userSpaceOnUse" x="{key[2]}" y="{key[3]}" width="{key[4]}" '
            f'height="{key[5]}"><feGaussianBlur stdDeviation="{fmt(sd)}"/></filter>'
        ))

    def node_outset_shadow(self, node):
        rr = rounded(node.props["outline"])
        fill, a = paint(color(node.props.get("color", "black")))
        if a <= 0:
            return ""
        dx = float(node.props.get("dx", "0"))
        dy = float(node.props.get("dy", "0"))
        spread = float(node.props.get("spread", "0"))
        blur = float(node.props.get("blur", "0"))
        x, y, w, h, corners = grow(rr, spread)
        reach = blur + abs(dx) + abs(dy)
        if not self.visible(x - reach, y - reach, w + 2 * reach, h + 2 * reach):
            return ""
        shadow = (x + dx, y + dy, w, h, corners)
        op = f' fill-opacity="{fmt(a)}"' if a < 1 else ""
        flt = ""
        if blur > 0:
            flt = f' filter="url(#{self.blur_filter((x + dx, y + dy, w, h), blur)})"'
        shape = f'<path d="{rounded_path(shadow)}" fill="{fill}"{op}{flt}/>'
        # Only outside the outline.
        pad = spread + blur * 2 + abs(dx) + abs(dy) + 2
        ox, oy, ow, oh, _ = rr
        outer = rounded_path((ox - pad, oy - pad, ow + 2 * pad, oh + 2 * pad, [(0, 0)] * 4))
        d = outer + rounded_path(rr)
        ident = self.define(("clip-out", d), lambda i: (
            f'<clipPath id="{i}"><path d="{d}" clip-rule="evenodd"/></clipPath>'))
        return f'<g clip-path="url(#{ident})">{shape}</g>'

    def node_inset_shadow(self, node):
        rr = rounded(node.props["outline"])
        fill, a = paint(color(node.props.get("color", "black")))
        if a <= 0:
            return ""
        dx = float(node.props.get("dx", "0"))
        dy = float(node.props.get("dy", "0"))
        spread = float(node.props.get("spread", "0"))
        blur = float(node.props.get("blur", "0"))
        x, y, w, h, corners = shrink(rr, spread, spread, spread, spread)
        hole = (x + dx, y + dy, w, h, corners)
        pad = blur * 2 + abs(dx) + abs(dy) + 2
        ox, oy, ow, oh, _ = rr
        outer = rounded_path((ox - pad, oy - pad, ow + 2 * pad, oh + 2 * pad, [(0, 0)] * 4))
        op = f' fill-opacity="{fmt(a)}"' if a < 1 else ""
        flt = ""
        if blur > 0:
            flt = f' filter="url(#{self.blur_filter((ox - pad, oy - pad, ow + 2 * pad, oh + 2 * pad), blur)})"'
        shape = f'<path d="{outer}{rounded_path(hole)}" fill-rule="evenodd" fill="{fill}"{op}{flt}/>'
        return self.clip(rounded_path(rr), shape)

    def node_shadow(self, node):
        inner = self.child(node)
        if not inner:
            return ""
        out = []
        for spec in re.split(r",(?![^()]*\))", node.props.get("shadows", "")):
            m = re.match(r"\s*((?:rgba?|color)\([^)]*\)|#[0-9a-fA-F]+|[a-z]+)(.*)", spec)
            if not m:
                continue
            fill, a = paint(color(m.group(1)))
            n = numbers(m.group(2)) + [0, 0, 0]
            dx, dy, blur = n[:3]
            key = ("shadow", fill, fmt(a), fmt(dx), fmt(dy), fmt(blur))
            ident = self.define(key, lambda i: (
                f'<filter id="{i}" x="-20%" y="-20%" width="140%" height="140%">'
                f'<feGaussianBlur in="SourceAlpha" stdDeviation="{fmt(blur / 2)}"/>'
                f'<feOffset dx="{fmt(dx)}" dy="{fmt(dy)}" result="s"/>'
                f'<feFlood flood-color="{fill}" flood-opacity="{fmt(a)}"/>'
                f'<feComposite operator="in" in2="s"/></filter>'))
            out.append(f'<g filter="url(#{ident})">{inner}</g>')
        return "".join(out) + inner

    def node_blur(self, node):
        inner = self.child(node)
        radius = float(node.props.get("blur", "1"))
        if not inner or radius <= 0:
            return inner
        key = ("blur-node", fmt(radius))
        ident = self.define(key, lambda i: (
            f'<filter id="{i}" x="-10%" y="-10%" width="120%" height="120%">'
            f'<feGaussianBlur stdDeviation="{fmt(radius / 2)}"/></filter>'))
        return f'<g filter="url(#{ident})">{inner}</g>'

    def path_of(self, value):
        if isinstance(value, Ref):
            named = self.values.get(value.name)
            return self.path_of(named) if named is not None else path_data(value.name)
        if isinstance(value, Block):
            return path_data(" ".join(value.strings))
        return path_data(value.strip().strip('"'))

    def solid(self, value):
        """The color of a child that's a plain color node, else None."""
        node = self.resolve(value) if value is not None else None
        if isinstance(node, Node) and node.kind == "color":
            return color(node.props["color"])
        return None

    def node_fill(self, node):
        d = self.path_of(node.props["path"])
        rule = "evenodd" if node.props.get("fill-rule", "winding").strip() == "even-odd" else "nonzero"
        c = self.solid(node.props.get("child"))
        if c is not None:
            fill, a = paint(c)
            if a <= 0 or not self.visible(*rect(self.resolve(node.props["child"]).props["bounds"])):
                return ""
            op = f' fill-opacity="{fmt(a)}"' if a < 1 else ""
            fr = ' fill-rule="evenodd"' if rule == "evenodd" else ""
            return f'<path d="{d}" fill="{fill}"{op}{fr}/>'
        inner = self.child(node)
        ident = self.define(("fill", d, rule), lambda i: (
            f'<clipPath id="{i}"><path d="{d}" clip-rule="{rule}"/></clipPath>'))
        return f'<g clip-path="url(#{ident})">{inner}</g>' if inner else ""

    def node_stroke(self, node):
        d = self.path_of(node.props["path"])
        child = self.resolve(node.props["child"]) if node.props.get("child") is not None else None
        c = self.solid(node.props.get("child"))
        if c is not None:
            fill, a = paint(c)
        elif isinstance(child, Node) and child.kind.endswith("gradient"):
            fill, a = f"url(#{self.gradient_def(child)})", 1.0
        else:
            self.warn("strokes of anything but a color or a gradient are drawn in gray")
            fill, a = paint((0.5, 0.5, 0.5, 1))
        if a <= 0:
            return ""
        attrs = [f'stroke="{fill}"', f'stroke-width="{fmt(float(node.props.get("line-width", "1")))}"']
        if a < 1:
            attrs.append(f'stroke-opacity="{fmt(a)}"')
        cap = node.props.get("line-cap", "butt").strip()
        if cap != "butt":
            attrs.append(f'stroke-linecap="{cap}"')
        join = node.props.get("line-join", "miter").strip()
        if join != "miter":
            attrs.append(f'stroke-linejoin="{join}"')
        dash = node.props.get("dash", "none").strip()
        if dash and dash != "none":
            attrs.append(f'stroke-dasharray="{" ".join(fmt(v) for v in numbers(dash))}"')
            if "dash-offset" in node.props:
                attrs.append(f'stroke-dashoffset="{fmt(float(node.props["dash-offset"]))}"')
        return f'<path d="{d}" fill="none" {" ".join(attrs)}/>'

    def gradient(self, node, tag, geometry):
        """A gradient node's definition, as SVG's gradient of `tag`; its id."""
        stops = []
        for offset, col in re.findall(
            r"([-+\d.eE]+)\s+((?:rgba?|color)\([^)]*\)|#[0-9a-fA-F]+|[a-z]+)", node.props.get("stops", "")
        ):
            fill, a = paint(color(col))
            op = f' stop-opacity="{fmt(a)}"' if a < 1 else ""
            stops.append(f'<stop offset="{fmt(float(offset))}" stop-color="{fill}"{op}/>')
        spread = ' spreadMethod="repeat"' if node.kind.startswith("repeating") else ""
        key = (tag, geometry, spread, "".join(stops))
        return self.define(key, lambda i: (
            f'<{tag} id="{i}" gradientUnits="userSpaceOnUse" {geometry}{spread}>{"".join(stops)}</{tag}>'))

    def gradient_def(self, node):
        """The id of a linear or radial gradient node's definition."""
        if "linear" in node.kind:
            x1, y1 = numbers(node.props["start"])[:2]
            x2, y2 = numbers(node.props["end"])[:2]
            return self.gradient(node, "linearGradient",
                                 f'x1="{fmt(x1)}" y1="{fmt(y1)}" x2="{fmt(x2)}" y2="{fmt(y2)}"')
        if "center" in node.props:
            cx, cy = numbers(node.props["center"])[:2]
            r = float(node.props.get("hradius", "1"))
            return self.gradient(node, "radialGradient", f'cx="{fmt(cx)}" cy="{fmt(cy)}" r="{fmt(r)}"')
        # From one circle, `start`, to another, `end`, each `x y radius`.
        fx, fy, fr = numbers(node.props["start"])[:3]
        cx, cy, r = numbers(node.props["end"])[:3]
        return self.gradient(node, "radialGradient", f'fx="{fmt(fx)}" fy="{fmt(fy)}" fr="{fmt(fr)}" '
                             f'cx="{fmt(cx)}" cy="{fmt(cy)}" r="{fmt(r)}"')

    def node_gradient(self, node):
        x, y, w, h = rect(node.props["bounds"])
        fill = f"url(#{self.gradient_def(node)})"
        return f'<rect x="{fmt(x)}" y="{fmt(y)}" width="{fmt(w)}" height="{fmt(h)}" fill="{fill}"/>'

    node_linear_gradient = node_gradient
    node_repeating_linear_gradient = node_gradient
    node_radial_gradient = node_gradient
    node_repeating_radial_gradient = node_gradient

    def image(self, image, bounds, nearest=False):
        x, y, w, h = bounds
        if not self.visible(x, y, w, h):
            return ""
        digest = hashlib.sha1(image.tobytes()).hexdigest()
        ident = self.define(("image", digest, nearest), lambda i: self.image_def(i, image, nearest))
        return (f'<use href="#{ident}" transform="translate({fmt(x)} {fmt(y)}) '
                f'scale({w / image.width:.6g} {h / image.height:.6g})"/>')

    def image_def(self, ident, image, nearest):
        buf = io.BytesIO()
        image.save(buf, "WEBP", lossless=True, method=6)
        data = base64.b64encode(buf.getvalue()).decode()
        # Such as a terminal's cell backgrounds, a pixel a cell.
        style = ' style="image-rendering:pixelated"' if nearest else ""
        return (f'<image id="{ident}" width="{image.width}" height="{image.height}"{style} '
                f'href="data:image/webp;base64,{data}"/>')

    def node_texture(self, node):
        image = texture_image(node.props["texture"], self.textures)
        nearest = node.props.get("filter", "").strip() == "nearest"
        return self.image(image, rect(node.props["bounds"]), nearest)

    node_texture_scale = node_texture

    def node_cairo(self, node):
        if "pixels" not in node.props:
            return ""
        return self.image(texture_image(node.props["pixels"], self.textures), rect(node.props["bounds"]))

    def node_cross_fade(self, node):
        p = float(node.props.get("progress", "0.5"))
        start, end = self.child(node, "start"), self.child(node, "end")
        return (f'<g opacity="{fmt(1 - p)}">{start}</g>' if start and p < 1 else "") + (
            f'<g opacity="{fmt(p)}">{end}</g>' if end and p > 0 else "")

    def node_blend(self, node):
        mode = node.props.get("mode", "normal").strip()
        top = self.child(node, "top")
        style = f' style="mix-blend-mode:{mode}"' if mode != "normal" else ""
        return self.child(node, "bottom") + (f"<g{style}>{top}</g>" if top else "")

    def covers(self, node):
        """The rects a mask covers when it's only those, and None when
        there's more to it."""
        node = self.resolve(node)
        if node.kind == "container":
            each = [self.covers(child) for child in node.children]
            return None if None in each else sum(each, [])
        if node.kind != "color" or paint(color(node.props["color"]))[1] < 1:
            return None
        return [rect(node.props["bounds"])]

    def around(self, holes, source):
        """What `source` draws, but for in `holes`."""
        apart = []
        for hole in holes:
            x, y, w, h = hole
            for group in apart:
                if not any(x < ox + ow and x + w > ox and y < oy + oh and y + h > oy for ox, oy, ow, oh in group):
                    group.append(hole)
                    break
            else:
                apart.append([hole])
        for group in apart:
            d = "".join(rounded_path((*hole, [(0, 0)] * 4)) for hole in [(-10000, -10000, 20000, 20000), *group])
            ident = self.define(("clip-out", d), lambda i, d=d: (
                f'<clipPath id="{i}"><path d="{d}" clip-rule="evenodd"/></clipPath>'))
            source = f'<g clip-path="url(#{ident})">{source}</g>'
        return source

    def node_mask(self, node):
        mode = node.props.get("mode", "alpha").strip()
        holes = self.covers(node.props["mask"]) if mode == "inverted-alpha" else None
        if holes is not None:
            holes = [hole for hole in holes if self.visible(*hole)]
            source = self.within(self.view, lambda: self.child(node, "source"), self.holes + holes)
            return self.around(holes, source) if source else ""
        source, mask = self.child(node, "source"), self.child(node, "mask")
        if not source:
            return ""
        kind = "alpha" if mode == "alpha" else "luminance"
        if mode == "inverted-alpha":
            black = self.define("black", lambda i: (
                f'<filter id="{i}"><feColorMatrix values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0"/></filter>'))
            x, y, w, h = (fmt(v) for v in self.view or (-10000, -10000, 20000, 20000))
            mask = f'<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="#fff"/><g filter="url(#{black})">{mask}</g>'
        elif mode == "inverted-luminance":
            self.warn("inverted luminance masks are drawn uninverted")
        ident = self.define(("mask", mask, kind), lambda i: (
            f'<mask id="{i}" maskUnits="userSpaceOnUse" x="-10000" y="-10000" width="20000" height="20000" '
            f'style="mask-type:{kind}">{mask}</mask>'))
        return f'<g mask="url(#{ident})">{source}</g>'

    def node_color_matrix(self, node):
        inner = self.child(node)
        if not inner:
            return ""
        m = numbers(node.props.get("matrix", "")) or [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]
        if len(m) == 6:
            self.warn("2D color matrices are ignored")
            return inner
        off = numbers(node.props.get("offset", "0 0 0 0")) + [0, 0, 0, 0]
        # GSK's matrix is column-major and applies to (r g b a); SVG's rows
        # end with an offset column.
        rows = []
        for r in range(4):
            rows += [m[c * 4 + r] for c in range(4)] + [off[r]]
        values = " ".join(f"{v:.4g}" for v in rows)
        ident = self.define(("matrix", values), lambda i: (
            f'<filter id="{i}" color-interpolation-filters="sRGB"><feColorMatrix values="{values}"/></filter>'))
        return f'<g filter="url(#{ident})">{inner}</g>'

    def font(self, description):
        if description not in self.fonts:
            self.fonts[description] = Font(description)
        return self.fonts[description]

    def node_text(self, node):
        fill, a = paint(color(node.props.get("color", "black")))
        if a <= 0:
            return ""
        font = self.font(Parser(node.props["font"]).string())
        k = font.size / font.upem
        hint = node.props.get("hint-metrics", "off").strip() == "on"
        ox, oy = numbers(node.props.get("offset", "0 0"))[:2]
        items = []
        for run in glyph_runs(node.props["glyphs"]):
            if isinstance(run, str):
                for ch in run:
                    gid = font.order.index(font.cmap[ord(ch)]) if ord(ch) in font.cmap else 0
                    width = font.advance(gid) * k
                    items.append((gid, round(width) if hint else width, 0, 0))
            else:
                n = [v for v in run if not isinstance(v, str)]
                items.append((int(n[0]), n[1], n[2] if len(n) > 2 else 0, n[3] if len(n) > 3 else 0))
        # A terminal's text node can span rows, by offsetting glyphs.
        top = min([0.0] + [i[3] for i in items])
        bottom = max([0.0] + [i[3] for i in items])
        if not self.visible(ox, oy + top - font.size, sum(i[1] for i in items), bottom - top + font.size * 1.5):
            return ""
        x = 0.0
        uses = []
        for gid, width, dx, dy in items:
            outline = None
            key = ("glyph", font.key, gid)
            if key not in self.ids:
                outline = font.outline(gid)
            if key in self.ids or outline:
                ident = self.define(key, lambda i: f'<path id="{i}" d="{outline}"/>')
                # In font units, where a whole one is a hundredth of a pixel.
                gy = f' y="{round(dy / k)}"' if dy else ""
                uses.append(f'<use href="#{ident}" x="{round((x + dx) / k)}"{gy}/>')
            x += width
        if not uses:
            return ""
        op = f' fill-opacity="{fmt(a)}"' if a < 1 else ""
        return (f'<g fill="{fill}"{op} transform="translate({fmt(ox)} {fmt(oy)}) scale({k:.6g})">'
                + "".join(uses) + "</g>")

    def node_repeat(self, node):
        self.warn("repeat nodes are drawn once")
        return self.child(node)


def main():
    src, dst = sys.argv[1], sys.argv[2]
    text = open(src).read()
    conv = Converter()
    w, h = size_of(src)
    body = conv.frame(text, (w, h))
    with open(dst, "w") as f:
        f.write(svg(w, h, conv.defs_svg() + body))


def size_of(node_path):
    """The size capture mode recorded beside a node, else 1440x900."""
    try:
        with open(re.sub(r"\.node$", ".json", node_path)) as f:
            info = json.load(f)
        return info["width"], info["height"]
    except (OSError, KeyError, ValueError):
        return 1440, 900


def svg(w, h, inner, extra=""):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" '
            f'viewBox="0 0 {w} {h}" width="{w}" height="{h}"{extra}>{inner}</svg>\n')


if __name__ == "__main__":
    main()
