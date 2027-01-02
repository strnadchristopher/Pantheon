"""A model-written SVG, read into a small scene the apps paint themselves.

The apps never see the SVG. compile_svg reads a fixed set of shapes, flattens transforms and curves, and turns every
colour into one of TONES, so a drawing follows the reader's theme and can't load, run or link to anything. A mistake
the reader would see (words past the edge, words on top of words) is a problem the model fixes in the same turn.

    {"w": 400, "h": 120, "items": [
        {"k": "rect", "x": 10, "y": 10, "w": 120, "h": 44, "r": 10, "fill": "blue", "fa": 0.14, "stroke": "blue"},
        {"k": "path", "d": [["M", 130, 32], ["L", 190, 32]], "stroke": "muted", "sw": 1.5, "anim": "flow"},
        {"k": "text", "x": 70, "y": 37, "t": "Start", "size": 14, "bold": true, "anchor": "middle", "fill": "ink"}]}
"""

import colorsys
import html
import math
import re
from dataclasses import dataclass, field, replace
from functools import lru_cache
from xml.etree import ElementTree

MAX_SVG, MAX_ITEMS, MAX_SEGMENTS, MAX_TEXT = 40_000, 400, 4_000, 200
MIN_W, MAX_W, MIN_H, MAX_H = 120, 800, 40, 1200
MIN_FONT, MAX_FONT = 11, 48
# Every colour a drawing can have. The apps hold the light and dark value of each.
HUES = ("blue", "teal", "green", "amber", "red", "pink", "purple")
TONES = ("ink", "muted", "line", "panel", "page", "accent", *HUES)
ANIMATIONS = ("pulse", "flow")
SHAPES = ("rect", "circle", "ellipse", "line", "polyline", "polygon", "path", "text")
# Read past without a word: they draw nothing here, and models add them from habit.
IGNORED = {"defs", "title", "desc", "marker", "style", "metadata", "animate", "animateTransform", "animateMotion"}

# Advance widths of the app font (Geist) for " " to "~", in hundredths of the font size.
_REGULAR = (25, 21, 35, 48, 63, 80, 62, 18, 27, 27, 43, 56, 20, 42, 20, 48, 66, 38, 62, 61, 62, 63, 59, 52, 60, 59, 30,
            30, 54, 54, 54, 56, 91, 67, 68, 70, 69, 60, 59, 70, 71, 27, 60, 64, 58, 88, 74, 74, 65, 73, 67, 64, 55, 69,
            67, 94, 61, 58, 54, 35, 46, 35, 43, 56, 25, 55, 60, 55, 60, 56, 40, 59, 58, 24, 26, 59, 27, 88, 58, 57, 60,
            60, 38, 52, 39, 58, 54, 82, 58, 54, 54, 39, 26, 39, 52)
BOLD_WIDER = 1.04


class Problem(Exception):
    """What stops a drawing, in words the model can act on."""


def text_width(text: str, size: float, bold: bool = False) -> float:
    """How wide a line of text draws: ("Start", 14) → about 34. Wide scripts and emoji count as a full em."""
    units = sum(_REGULAR[ord(c) - 32] if " " <= c <= "~" else 60 if ord(c) < 0x1100 else 100 for c in text)
    return units / 100 * size * (BOLD_WIDER if bold else 1)


def wrap(text: str, width: float, size: float, bold: bool) -> list[str]:
    """The words broken into lines no wider than `width`; a longer single word keeps its own line."""
    lines: list[str] = []
    for word in text.split():
        joined = f"{lines[-1]} {word}" if lines else word
        if lines and text_width(joined, size, bold) <= width:
            lines[-1] = joined
        else:
            lines.append(word)
    return lines


# --- colours ------------------------------------------------------------------------------------------------------

_NAMED = {
    "black": "ink", "white": "page", "gray": "muted", "grey": "muted", "currentcolor": "ink", "orange": "amber",
    "yellow": "amber", "gold": "amber", "coral": "red", "crimson": "red", "cyan": "teal", "navy": "blue",
    "indigo": "purple", "violet": "purple", "magenta": "pink", "lime": "green", "good": "green", "warn": "amber",
    "bad": "red", "silver": "line", "lightgray": "line", "lightgrey": "line", "darkgray": "muted", "darkgrey": "muted",
}
# Where each hue starts on the colour wheel, in degrees.
_WHEEL = ((0, "red"), (22, "amber"), (70, "green"), (160, "teal"), (198, "blue"), (250, "purple"), (300, "pink"),
          (342, "red"))


def _rgb(value: str) -> tuple[float, float, float] | None:
    """"#1a2b3c", "#abc" or "rgb(1, 2, 3)" as three parts of 1; None for anything else."""
    if found := re.fullmatch(r"#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})", value):
        digits = found[1]
        pairs = [c * 2 for c in digits[:3]] if len(digits) < 6 else [digits[i:i + 2] for i in (0, 2, 4)]
        return tuple(int(p, 16) / 255 for p in pairs)  # type: ignore[return-value]
    if found := re.match(r"rgba?\(\s*(\d+)[\s,]+(\d+)[\s,]+(\d+)", value):
        return tuple(min(int(p), 255) / 255 for p in found.groups())  # type: ignore[return-value]
    return None


def tone(value: str, role: str) -> str | None:
    """The theme colour nearest to what the model wrote; None paints nothing. `role` is fill, stroke or text: a grey
    means a panel, an outline or quiet words by what it paints, never a fixed shade that breaks in the other theme.

    ("none", …) → None;  ("blue", …) → "blue";  ("#e11d48", …) → "pink" or "red" by hue;  ("#333", "text") → "ink"
    """
    word = value.strip().lower()
    if word in ("none", "transparent"):
        return None
    if found := re.match(r"var\(\s*--([a-z-]+)", word):
        word = found[1].removeprefix("color-").removeprefix("text-").removeprefix("c-")
        word = {"primary": "ink", "secondary": "muted", "border": "line", "surface": "panel"}.get(word, word)
    if word in TONES:
        return word
    grey = {"fill": "panel", "stroke": "line", "text": "ink"}[role]
    if word in _NAMED:
        mapped = _NAMED[word]
        return "ink" if role == "text" and mapped in ("page", "line") else mapped
    rgb = _rgb(word)
    if rgb is None:
        return grey
    hue, light, strength = colorsys.rgb_to_hls(*rgb)
    if strength < 0.18 or not 0.06 < light < 0.96:
        if role == "text":
            return "muted" if 0.35 < light < 0.72 else "ink"
        return "muted" if role == "stroke" and 0.35 < light < 0.72 else grey
    return next(name for start, name in reversed(_WHEEL) if hue * 360 >= start)


# --- geometry -----------------------------------------------------------------------------------------------------

Matrix = tuple[float, float, float, float, float, float]
IDENTITY: Matrix = (1, 0, 0, 1, 0, 0)


def _times(m: Matrix, n: Matrix) -> Matrix:
    a, b, c, d, e, f = m
    g, h, i, j, k, l = n
    return (a * g + c * h, b * g + d * h, a * i + c * j, b * i + d * j, a * k + c * l + e, b * k + d * l + f)


def _at(m: Matrix, x: float, y: float) -> tuple[float, float]:
    return m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]


def _numbers(text: str) -> list[float]:
    found = [float(n) for n in re.findall(r"[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?", text or "")]
    if any(not math.isfinite(n) or abs(n) > 1e5 for n in found):
        raise Problem("a number is too large")
    return found


def _transform(text: str | None) -> Matrix:
    matrix = IDENTITY
    for name, inside in re.findall(r"([a-zA-Z]+)\s*\(([^)]*)\)", text or ""):
        n = _numbers(inside)
        if name == "translate" and n:
            step: Matrix = (1, 0, 0, 1, n[0], n[1] if len(n) > 1 else 0)
        elif name == "scale" and n:
            step = (n[0], 0, 0, n[1] if len(n) > 1 else n[0], 0, 0)
        elif name == "rotate" and n:
            turn = math.radians(n[0])
            step = (math.cos(turn), math.sin(turn), -math.sin(turn), math.cos(turn), 0, 0)
            if len(n) == 3:
                step = _times(_times((1, 0, 0, 1, n[1], n[2]), step), (1, 0, 0, 1, -n[1], -n[2]))
        elif name == "matrix" and len(n) == 6:
            step = tuple(n)  # type: ignore[assignment]
        else:
            raise Problem(f'transform "{name}" isn\'t read: use translate, scale or rotate')
        matrix = _times(matrix, step)
    return matrix


def _arc(x0: float, y0: float, n: list[float]) -> list[list]:
    """An SVG arc as cubic curves (the standard endpoint to centre conversion)."""
    rx, ry, turn, large, sweep, x, y = abs(n[0]), abs(n[1]), math.radians(n[2]), n[3] != 0, n[4] != 0, n[5], n[6]
    if not rx or not ry or (x0 == x and y0 == y):
        return [["L", x, y]]
    cos, sin = math.cos(turn), math.sin(turn)
    dx, dy = (x0 - x) / 2, (y0 - y) / 2
    px, py = cos * dx + sin * dy, -sin * dx + cos * dy
    grow = math.sqrt(max(1, (px / rx) ** 2 + (py / ry) ** 2))
    rx, ry = rx * grow, ry * grow
    under = (rx * py) ** 2 + (ry * px) ** 2
    k = math.sqrt(max(0, ((rx * ry) ** 2 - under) / under)) * (-1 if large == sweep else 1)
    cx, cy = k * rx * py / ry, -k * ry * px / rx
    mx, my = cos * cx - sin * cy + (x0 + x) / 2, sin * cx + cos * cy + (y0 + y) / 2
    start = math.atan2((py - cy) / ry, (px - cx) / rx)
    span = math.atan2((-py - cy) / ry, (-px - cx) / rx) - start
    if sweep and span < 0:
        span += 2 * math.pi
    elif not sweep and span > 0:
        span -= 2 * math.pi
    parts = max(1, math.ceil(abs(span) / (math.pi / 2) - 1e-9))
    step = span / parts
    bow = 4 / 3 * math.tan(step / 4)

    def point(ex: float, ey: float) -> tuple[float, float]:
        return cos * rx * ex - sin * ry * ey + mx, sin * rx * ex + cos * ry * ey + my

    out = []
    for i in range(parts):
        a, b = start + i * step, start + (i + 1) * step
        out.append(["C", *point(math.cos(a) - bow * math.sin(a), math.sin(a) + bow * math.cos(a)),
                    *point(math.cos(b) + bow * math.sin(b), math.sin(b) - bow * math.cos(b)),
                    *point(math.cos(b), math.sin(b))])
    return out


_TAKES = {"M": 2, "L": 2, "H": 1, "V": 1, "C": 6, "S": 4, "Q": 4, "T": 2, "A": 7, "Z": 0}


def _arc_numbers(text: str) -> list[float]:
    """An arc's numbers, where the two flags may be written without spaces: "5 5 0 0110 10" → 5 5 0 0 1 10 10"""
    number = r"[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?"
    gap = r"[\s,]*"
    found = re.findall(rf"({number}){gap}({number}){gap}({number}){gap}([01]){gap}([01]){gap}({number}){gap}({number})",
                       text)
    return [float(n) for arc in found for n in arc]


def path_segments(d: str) -> list[list]:
    """A path's commands as absolute M, L, C and Z: "M0 0h10v5z" → [["M",0,0],["L",10,0],["L",10,5],["Z"]]"""
    out: list[list] = []
    x = y = sx = sy = 0.0
    bend: tuple[str, float, float] | None = None  # the last curve's kind and control point, for S and T
    for letter, inside in re.findall(r"([MmLlHhVvCcSsQqTtAaZz])([^MmLlHhVvCcSsQqTtAaZz]*)", d or ""):
        kind, local = letter.upper(), letter.islower()
        n = _arc_numbers(inside) if kind == "A" else _numbers(inside)
        takes = _TAKES[kind]
        if kind == "Z":
            out.append(["Z"])
            x, y, bend = sx, sy, None
            continue
        if not n or len(n) % takes:
            raise Problem(f'path command "{letter}" has the wrong number of values')
        for i in range(0, len(n), takes):
            v = n[i:i + takes]
            if local:
                if kind == "H":
                    v = [v[0] + x]
                elif kind == "V":
                    v = [v[0] + y]
                elif kind == "A":
                    v = [*v[:5], v[5] + x, v[6] + y]
                else:
                    v = [p + (x if j % 2 == 0 else y) for j, p in enumerate(v)]
            turn: tuple[str, float, float] | None = None
            if kind == "M":
                out.append(["M" if i == 0 else "L", *v])
                if i == 0:
                    sx, sy = v
            elif kind == "L":
                out.append(["L", *v])
            elif kind == "H":
                out.append(["L", v[0], y])
            elif kind == "V":
                out.append(["L", x, v[0]])
            elif kind in "CS":
                if kind == "S":
                    first = (2 * x - bend[1], 2 * y - bend[2]) if bend and bend[0] == "C" else (x, y)
                    v = [*first, *v]
                out.append(["C", *v])
                turn = ("C", v[2], v[3])
            elif kind in "QT":
                if kind == "T":
                    control = (2 * x - bend[1], 2 * y - bend[2]) if bend and bend[0] == "Q" else (x, y)
                    v = [*control, *v]
                qx, qy, ex, ey = v
                out.append(["C", x + 2 / 3 * (qx - x), y + 2 / 3 * (qy - y), ex + 2 / 3 * (qx - ex),
                            ey + 2 / 3 * (qy - ey), ex, ey])
                turn = ("Q", qx, qy)
            else:
                out += _arc(x, y, v)
            bend = turn
            x, y = out[-1][-2], out[-1][-1]
    if out and out[0][0] != "M":
        raise Problem("a path starts with M")
    return out


def _ellipse(cx: float, cy: float, rx: float, ry: float) -> list[list]:
    k = 0.5523
    return [["M", cx + rx, cy],
            ["C", cx + rx, cy + k * ry, cx + k * rx, cy + ry, cx, cy + ry],
            ["C", cx - k * rx, cy + ry, cx - rx, cy + k * ry, cx - rx, cy],
            ["C", cx - rx, cy - k * ry, cx - k * rx, cy - ry, cx, cy - ry],
            ["C", cx + k * rx, cy - ry, cx + rx, cy - k * ry, cx + rx, cy], ["Z"]]


# --- the walk -----------------------------------------------------------------------------------------------------

@dataclass(frozen=True)
class Look:
    """What a shape inherits from the groups around it."""
    matrix: Matrix = IDENTITY
    classes: frozenset[str] = frozenset()
    fill: str | None = None
    stroke: str | None = None
    width: float | None = None
    dash: tuple[float, ...] = ()
    opacity: float = 1.0
    fill_opacity: float = 1.0
    size: float | None = None
    bold: bool | None = None
    anchor: str = "start"


@dataclass
class Scene:
    w: float
    h: float
    items: list[dict] = field(default_factory=list)
    segments: int = 0
    problems: list[str] = field(default_factory=list)

    def add(self, item: dict) -> None:
        self.items.append(item)
        self.segments += len(item.get("d", ()))
        if len(self.items) > MAX_ITEMS or self.segments > MAX_SEGMENTS:
            raise Problem(f"too much in one drawing (max {MAX_ITEMS} shapes): simplify it")


def _number(raw: str | None, default: float = 0.0) -> float:
    found = _numbers(raw or "")
    return found[0] if found else default


def _attributes(node: ElementTree.Element) -> dict[str, str]:
    """A shape's attributes, with its style="…" spread over them."""
    own = {name.rsplit("}", 1)[-1]: value for name, value in node.attrib.items()}
    for part in own.pop("style", "").split(";"):
        name, _, value = part.partition(":")
        if value.strip():
            own[name.strip().lower()] = value.strip()
    return own


def _inherit(look: Look, a: dict[str, str]) -> Look:
    weight = a.get("font-weight")
    return replace(
        look,
        matrix=_times(look.matrix, _transform(a.get("transform"))),
        classes=look.classes | frozenset(a.get("class", "").split()),
        fill=a.get("fill", look.fill), stroke=a.get("stroke", look.stroke),
        width=_number(a["stroke-width"]) if "stroke-width" in a else look.width,
        dash=tuple(_numbers(a["stroke-dasharray"]))[:6] if "stroke-dasharray" in a else look.dash,
        opacity=look.opacity * min(1, max(0, _number(a.get("opacity"), 1))),
        fill_opacity=look.fill_opacity * min(1, max(0, _number(a.get("fill-opacity"), 1))),
        size=_number(a["font-size"]) if "font-size" in a else look.size,
        bold=weight in ("bold", "bolder", "500", "600", "700", "800", "900") if weight else look.bold,
        anchor=a.get("text-anchor", look.anchor),
    )


def _named_tone(classes: frozenset[str]) -> str | None:
    return next((c[2:] for c in sorted(classes) if c.startswith("c-") and c[2:] in TONES), None)


def _paint(look: Look, line: bool) -> dict:
    """A shape's fill, outline and motion. Said colours win over class names; a shape that says nothing is a panel."""
    named = _named_tone(look.classes)
    out: dict = {}
    if look.fill is not None and not line:
        if (fill := tone(look.fill, "fill")) is not None:
            out["fill"], strength = fill, look.fill_opacity
            if strength < 1:
                out["fa"] = round(strength, 3)
    elif not line and "line" not in look.classes:
        solid = "solid" in look.classes
        out["fill"] = named or "panel"
        if named and not solid:
            out["fa"] = 0.14
    if look.stroke is not None:
        if (stroke := tone(look.stroke, "stroke")) is not None:
            out["stroke"] = stroke
    elif line or "line" in look.classes:
        out["stroke"] = named or "muted"
    elif look.fill is None and "solid" not in look.classes:
        out["stroke"] = named or "line"
    if "stroke" in out:
        scale = math.sqrt(abs(look.matrix[0] * look.matrix[3] - look.matrix[1] * look.matrix[2]))
        default = 1.5 if line or "line" in look.classes else 1
        out["sw"] = round(min(24, max(0.5, (look.width if look.width is not None else default) * scale)), 2)
        dash = look.dash or ((5, 5) if look.classes & {"dash", "flow"} else ())
        if dash and sum(dash) >= 1:
            out["dash"] = [round(max(0.5, d), 2) for d in dash]
    if look.opacity < 1:
        out["o"] = round(look.opacity, 3)
    if anim := next((a for a in ANIMATIONS if a in look.classes), None):
        out["anim"] = anim
    return out


def _moved(segments: list[list], m: Matrix) -> list[list]:
    out = []
    for segment in segments:
        points = [_at(m, segment[i], segment[i + 1]) for i in range(1, len(segment), 2)]
        out.append([segment[0], *(round(v, 2) for point in points for v in point)])
    return out


def _arrow(scene: Scene, segments: list[list], paint: dict, at_start: bool) -> None:
    """A small filled head at one end of a line, in the line's own colour."""
    if at_start:
        tip, back = segments[0][-2:], (segments[1][1:3] if len(segments) > 1 else segments[0][-2:])
    else:
        last = segments[-1]
        tip = last[-2:]
        back = last[3:5] if last[0] == "C" else segments[-2][-2:] if len(segments) > 1 else tip
    length = math.hypot(tip[0] - back[0], tip[1] - back[1])
    if length < 0.01:
        return
    ux, uy = (tip[0] - back[0]) / length, (tip[1] - back[1]) / length
    size = 6 + paint.get("sw", 1.5)
    bx, by = tip[0] - ux * size, tip[1] - uy * size
    half = size * 0.55
    head = [["M", *tip], ["L", bx - uy * half, by + ux * half], ["L", bx + uy * half, by - ux * half], ["Z"]]
    item = {"k": "path", "d": [[s[0], *(round(v, 2) for v in s[1:])] for s in head], "fill": paint["stroke"]}
    if "o" in paint:
        item["o"] = paint["o"]
    scene.add(item)


def _shape(scene: Scene, kind: str, a: dict[str, str], look: Look) -> None:
    def n(name: str, default: float = 0.0) -> float:
        return _number(a.get(name), default)

    m = look.matrix
    upright = abs(m[1]) < 1e-6 and abs(m[2]) < 1e-6 and m[0] > 0 and m[3] > 0
    line = kind in ("line", "polyline") or (
        kind == "path" and "z" not in a.get("d", "").lower() and (look.fill is None or tone(look.fill, "fill") is None))
    paint = _paint(look, line)
    if "fill" not in paint and "stroke" not in paint:
        return
    if kind == "rect" or (kind in ("circle", "ellipse") and upright):
        if kind == "rect":
            x, y, w, h = n("x"), n("y"), n("width"), n("height")
            r = n("rx", n("ry"))
        else:
            rx, ry = (n("r"), n("r")) if kind == "circle" else (n("rx"), n("ry"))
            x, y, w, h, r = n("cx") - rx, n("cy") - ry, 2 * rx, 2 * ry, rx
        if w <= 0 or h <= 0:
            return
        if upright and (kind == "rect" or abs(w * m[0] - h * m[3]) < 0.01):
            x, y = _at(m, x, y)
            w, h = w * m[0], h * m[3]
            scene.add({"k": "rect", "x": round(x, 2), "y": round(y, 2), "w": round(w, 2), "h": round(h, 2),
                       "r": round(min(r * m[0], w / 2, h / 2), 2), **paint})
            return
    if kind == "rect":
        segments = [["M", x, y], ["L", x + w, y], ["L", x + w, y + h], ["L", x, y + h], ["Z"]]
    elif kind in ("circle", "ellipse"):
        rx, ry = (n("r"), n("r")) if kind == "circle" else (n("rx"), n("ry"))
        if rx <= 0 or ry <= 0:
            return
        segments = _ellipse(n("cx"), n("cy"), rx, ry)
    elif kind == "line":
        segments = [["M", n("x1"), n("y1")], ["L", n("x2"), n("y2")]]
    elif kind == "path":
        segments = path_segments(a.get("d", ""))
    else:
        points = _numbers(a.get("points", ""))
        segments = [["L" if i else "M", points[i], points[i + 1]] for i in range(0, len(points) - 1, 2)]
        if kind == "polygon":
            segments.append(["Z"])
    if len(segments) < 2:
        return
    segments = _moved(segments, m)
    scene.add({"k": "path", "d": segments, **paint})
    if "stroke" in paint and segments[-1][0] != "Z":
        if "arr" in look.classes or "arr2" in look.classes or a.get("marker-end", "none") != "none":
            _arrow(scene, segments, paint, at_start=False)
        if "arr2" in look.classes or a.get("marker-start", "none") != "none":
            _arrow(scene, segments, paint, at_start=True)


def _clean(text: str) -> str:
    return " ".join("".join(c for c in text if c.isprintable() or c.isspace()).split())


def _words(scene: Scene, node: ElementTree.Element, a: dict[str, str], look: Look) -> None:
    """A text element: each tspan with its own x, y or dy is a line; a width wraps the words."""
    m = look.matrix
    if abs(m[1]) > 1e-3 or abs(m[2]) > 1e-3:
        raise Problem("text can't be turned: write it level")
    x, y = _number(a.get("x")), _number(a.get("y")) + _number(a.get("dy"))
    runs: list[tuple[str, float, float, Look]] = [(node.text or "", x, y, look)]
    for child in node:
        if child.tag.rsplit("}", 1)[-1] != "tspan":
            continue
        own = _attributes(child)
        style = _inherit(look, own)
        size = _text_style(style)[0]
        rise = own.get("dy", "")
        y = _number(own["y"]) if "y" in own else y
        y += _number(rise) * (size if rise.strip().endswith("em") else 1)
        words = "".join(child.itertext())
        if "x" in own or "y" in own or "dy" in own or not _clean(runs[-1][0]):
            x = _number(own.get("x"), x)
            runs.append((words, x, y, style))
        else:  # a styled run inside a line: keep the words, in the line's own style
            before, bx, by, kept = runs[-1]
            runs[-1] = (before + words, bx, by, kept)
        if child.tail and _clean(child.tail):
            before, bx, by, kept = runs[-1]
            runs[-1] = (before + child.tail, bx, by, kept)
    for words, tx, ty, style in runs:
        words = _clean(words)
        if not words:
            continue
        if len(words) > MAX_TEXT:
            raise Problem(f'text is at most {MAX_TEXT} characters: put "{words[:24]}…" in the reply instead')
        size, bold, colour = _text_style(style)
        lines = wrap(words, _number(a["width"]), size, bold) if "width" in a else [words]
        centred = a.get("dominant-baseline") in ("middle", "central")
        for i, line in enumerate(lines):
            px, py = _at(style.matrix, tx, ty)
            drop = i * size * 1.35 + (size * 0.35 - (len(lines) - 1) * size * 0.675 if centred else 0)
            item = {"k": "text", "x": round(px, 2), "y": round(py + drop, 2), "t": line, "size": round(size, 2),
                    "anchor": style.anchor if style.anchor in ("middle", "end") else "start", "fill": colour}
            if bold:
                item["bold"] = True
            if style.opacity < 1:
                item["o"] = round(style.opacity, 3)
            scene.add(item)


def _text_style(look: Look) -> tuple[float, bool, str]:
    """Size, weight and colour: the t, ts, th and tl classes, unless the text says its own."""
    size, bold, colour = 14.0, False, "ink"
    if "ts" in look.classes:
        size, colour = 12.0, "muted"
    if "th" in look.classes:
        bold = True
    if "tl" in look.classes:
        size, bold = 20.0, True
    if look.size:
        size = look.size * look.matrix[3]
    if look.bold is not None:
        bold = look.bold
    if look.fill is not None:
        colour = tone(look.fill, "text") or colour
    return min(MAX_FONT, max(MIN_FONT, size)), bold, colour


def _walk(scene: Scene, node: ElementTree.Element, look: Look, depth: int = 0) -> None:
    if depth > 20:
        raise Problem("groups are nested too deep")
    for child in node:
        kind = child.tag.rsplit("}", 1)[-1] if isinstance(child.tag, str) else ""
        if not kind or kind in IGNORED:
            continue
        a = _attributes(child)
        if a.get("display") == "none" or a.get("visibility") == "hidden":
            continue
        style = _inherit(look, a)
        if kind in ("g", "a", "svg"):
            _walk(scene, child, style, depth + 1)
        elif kind == "text":
            _words(scene, child, a, style)
        elif kind in SHAPES:
            _shape(scene, kind, a, style)
        else:
            raise Problem(f"<{kind}> isn't drawn: use {', '.join(SHAPES)} and g")


# --- what a reader would see go wrong -------------------------------------------------------------------------------

def _box(item: dict) -> tuple[float, float, float, float]:
    wide = text_width(item["t"], item["size"], item.get("bold", False))
    left = item["x"] - {"start": 0, "middle": wide / 2, "end": wide}[item["anchor"]]
    return left, item["y"] - item["size"] * 0.74, left + wide, item["y"] + item["size"] * 0.2


AIR = 2  # between words and the side of their box


def _look_over(scene: Scene) -> list[str]:
    """Words that leave the drawing, spill out of their box, or sit on other words."""
    problems: list[str] = []
    texts = [(item, _box(item)) for item in scene.items if item["k"] == "text"]
    boxes = [i for i in scene.items if i["k"] == "rect" and i["h"] >= 16]
    for i, (item, (left, top, right, bottom)) in enumerate(texts):
        name = item["t"] if len(item["t"]) <= 32 else item["t"][:31] + "…"
        wide = math.ceil(right - left)
        if left < -3 or right > scene.w + 3 or top < -3 or bottom > scene.h + 3:
            problems.append(f'"{name}" runs past the edge of the drawing (it is about {wide} wide, from x {left:.0f} to '
                            f"{right:.0f}, in a {scene.w:g} by {scene.h:g} view)")
            continue
        middle = (top + bottom) / 2
        around = [b for b in boxes if b["x"] <= item["x"] <= b["x"] + b["w"] and b["y"] <= middle <= b["y"] + b["h"]]
        home = min(around, key=lambda b: b["w"] * b["h"], default=None)
        if home and (left < home["x"] + AIR or right > home["x"] + home["w"] - AIR):
            problems.append(f'"{name}" is about {wide} wide and its box is {home["w"]:g}: widen the box, shorten the '
                            f'words, or wrap them with width="{max(40, home["w"] - 20):.0f}"')
            continue
        for other, (l2, t2, r2, b2) in texts[i + 1:]:
            if min(right, r2) - max(left, l2) > 3 and min(bottom, b2) - max(top, t2) > 3:
                problems.append(f'"{name}" and "{other["t"][:32]}" are on top of each other')
                break
    return problems


@lru_cache(maxsize=128)
def _compiled(svg: str) -> tuple[dict | None, tuple[str, ...]]:
    if len(svg) > MAX_SVG:
        return None, (f"svg is over {MAX_SVG // 1000} KB: simplify it",)
    text = re.sub(r"<!--.*?-->", "", svg, flags=re.DOTALL).strip()
    if "<!" in text or "<?" in text:
        return None, ("svg starts at <svg …>, with no doctype or entities",)
    # HTML's own entities ("&nbsp;", "&rarr;") and a bare & are common slips, and neither is XML.
    text = re.sub(r"&(?!(?:amp|lt|gt|quot|apos|#\d+|#x[0-9a-fA-F]+);)(\w+;)?",
                  lambda m: html.unescape(m[0]) if m[1] and html.unescape(m[0]) != m[0] else "&amp;" + (m[1] or ""),
                  text)
    # A prefix nobody declared (xlink:href) would stop the parser.
    text = re.sub(r"\s(?:xlink|xml|inkscape|sodipodi):[\w-]+=(\"[^\"]*\"|'[^']*')", "", text)
    try:
        root = ElementTree.fromstring(text)  # noqa: S314 - no doctype gets here, so no entities
    except ElementTree.ParseError as error:
        return None, (f"svg isn't well formed: {error}",)
    if root.tag.rsplit("}", 1)[-1] != "svg":
        return None, ("svg needs one <svg viewBox=…> around everything",)
    try:
        view = _numbers(root.get("viewBox", ""))
        if len(view) != 4:
            view = [0, 0, _number(root.get("width")), _number(root.get("height"))]
        x, y, w, h = view
        if not (MIN_W <= w <= MAX_W and MIN_H <= h <= MAX_H):
            return None, (f"viewBox is {MIN_W}-{MAX_W} wide and {MIN_H}-{MAX_H} high, e.g. viewBox=\"0 0 400 220\"",)
        scene = Scene(w, h)
        attributes = {k: v for k, v in _attributes(root).items() if k not in ("width", "height", "transform")}
        _walk(scene, root, replace(_inherit(Look(), attributes), matrix=(1, 0, 0, 1, -x, -y)))
    except Problem as problem:
        return None, (str(problem),)
    except RecursionError:
        return None, ("groups are nested too deep",)
    if not scene.items:
        return None, ("the drawing is empty",)
    return {"w": w, "h": h, "items": scene.items}, tuple(_look_over(scene)[:6])


def compile_svg(svg: object) -> tuple[dict | None, list[str]]:
    """(scene, problems). A scene can come with problems: it draws, but not well. No scene: it can't be drawn."""
    if not isinstance(svg, str) or not svg.strip():
        return None, ["drawing needs svg"]
    scene, problems = _compiled(svg)
    return scene, list(problems)


def with_scenes(blocks: list) -> list:
    """Blocks as the apps read them: each drawing carries its scene in place of its svg. Lists are copied, never
    changed, and a drawing that no longer reads keeps only its words."""
    def ready(value: object) -> object:
        if isinstance(value, list):
            return [ready(v) for v in value]
        if not isinstance(value, dict):
            return value
        if value.get("type") == "drawing":
            scene, _ = compile_svg(value.get("svg"))
            kept = {k: v for k, v in value.items() if k != "svg"}
            return {**kept, "scene": scene} if scene else kept
        return {k: ready(v) if k in ("children", "tabs", "blocks") else v for k, v in value.items()}

    return [ready(block) for block in blocks]
