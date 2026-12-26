"""Draw a checked report as one HTML page: no scripts, no requests, light and dark."""

from __future__ import annotations

from datetime import datetime
from html import escape
import math
from typing import TYPE_CHECKING

from markdown_it import MarkdownIt

if TYPE_CHECKING:
    from .report import Chart, Report, Section, Stat

_MARKDOWN = MarkdownIt("commonmark", {"html": False}).enable("table").disable("image")
_WIDTH, _HEIGHT, _LEFT, _BOTTOM, _TOP = 720, 280, 56, 32, 12

_STYLE = """
:root{color-scheme:light dark;--bg:#fbfbfa;--ink:#1a1a19;--muted:#6f6e69;--line:#e6e5e0;--card:#fff;--good:#1f7a4d;--bad:#b3402e;
--s0:#2f5fd0;--s1:#b9bfcc;--s2:#d98a2b;--s3:#3c9a7a}
@media(prefers-color-scheme:dark){:root{--bg:#141413;--ink:#ededea;--muted:#9b9a94;--line:#2b2b29;--card:#1c1c1b;--good:#5fc48f;--bad:#e8806e;
--s0:#7ea2ff;--s1:#5a606e;--s2:#e8a657;--s3:#6cc7a6}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--ink);font:17px/1.6 ui-sans-serif,system-ui,-apple-system,"Segoe UI",sans-serif;-webkit-font-smoothing:antialiased}
main{max-width:768px;margin:0 auto;padding:72px 24px 96px}
time,figcaption,.source{color:var(--muted);font-size:14px;line-height:1.5}
h1{font-size:clamp(30px,5vw,42px);line-height:1.15;letter-spacing:-.022em;margin:8px 0 16px;text-wrap:balance}
.lead{font-size:20px;line-height:1.5;margin:0;text-wrap:pretty}
section{margin-top:56px}
h2{font-size:23px;line-height:1.3;letter-spacing:-.012em;margin:0 0 12px;text-wrap:balance}
h3{font-size:17px;margin:24px 0 8px}
p,ul,ol,pre,blockquote{margin:0 0 16px}
li+li{margin-top:4px}
a{color:var(--s0)}
code{font:.88em ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;background:var(--line);padding:.12em .36em;border-radius:5px}
pre{background:var(--card);border:1px solid var(--line);border-radius:12px;padding:16px;overflow-x:auto}
pre code{background:none;padding:0}
.stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:12px;margin-top:40px}
.stat{background:var(--card);border:1px solid var(--line);border-radius:14px;padding:16px 18px}
.stat span{display:block;color:var(--muted);font-size:14px}
.stat b{display:block;font-size:30px;line-height:1.25;letter-spacing:-.02em;font-variant-numeric:tabular-nums}
.stat b small{font-size:16px;font-weight:500;letter-spacing:0}
.good{color:var(--good)!important}.bad{color:var(--bad)!important}
figure{margin:24px 0}
figure h3{margin:0 0 4px}
figcaption{margin-top:8px}
img{display:block;max-width:100%;height:auto;border-radius:12px;border:1px solid var(--line)}
svg{display:block;width:100%;height:auto;overflow:visible}
svg text{fill:var(--muted);font-size:12px;font-variant-numeric:tabular-nums}
svg .value{fill:var(--ink);font-weight:600}
.grid{stroke:var(--line)}
.c0{fill:var(--s0);color:var(--s0)}.c1{fill:var(--s1);color:var(--s1)}.c2{fill:var(--s2);color:var(--s2)}.c3{fill:var(--s3);color:var(--s3)}
path.c0,path.c1,path.c2,path.c3{fill:none;stroke:currentColor;stroke-width:2.5;stroke-linejoin:round;stroke-linecap:round}
.key{display:flex;flex-wrap:wrap;gap:4px 18px;margin:0 0 12px;font-size:14px;color:var(--muted)}
.key i{display:inline-block;width:10px;height:10px;border-radius:3px;background:currentColor;margin-right:7px}
.key span span{color:var(--muted)}
.scroll{overflow-x:auto;margin:0 0 16px}
table{border-collapse:collapse;width:100%;font-size:15px;font-variant-numeric:tabular-nums}
th,td{text-align:left;padding:9px 16px 9px 0;border-bottom:1px solid var(--line);vertical-align:top}
th{color:var(--muted);font-weight:500}
@media print{main{padding:0}section{break-inside:avoid}}
"""


def render(report: Report, pictures: dict[str, str], now: datetime) -> str:
    title = escape(report.title)
    return "".join((
        '<!doctype html><html lang="en"><head><meta charset="utf-8">',
        '<meta name="viewport" content="width=device-width,initial-scale=1">',
        '<meta http-equiv="Content-Security-Policy" content="default-src \'none\'; img-src data:; style-src \'unsafe-inline\'">',
        f"<title>{title}</title><style>{_STYLE}</style></head><body><main><header>",
        f'<time datetime="{now.isoformat(timespec="seconds")}">{now:%B} {now.day}, {now.year}</time>',
        f'<h1>{title}</h1><p class="lead">{escape(report.summary)}</p></header>',
        _stats(report.stats),
        *(_section(section, pictures) for section in report.sections),
        "</main></body></html>"))


def _section(section: Section, pictures: dict[str, str]) -> str:
    parts = [f"<section><h2>{escape(section.heading)}</h2>", _MARKDOWN.render(section.text)]
    if section.chart:
        parts.append(_chart(section.chart))
    for image in section.images:
        caption = escape(image.caption)
        parts.append(f'<figure><img src="{pictures[image.path]}" alt="{caption}"><figcaption>{caption}</figcaption></figure>')
    if section.table:
        head = "".join(f"<th>{escape(name)}</th>" for name in section.table.columns)
        rows = "".join("<tr>" + "".join(f"<td>{escape(_cell(cell))}</td>" for cell in row) + "</tr>"
                       for row in section.table.rows)
        parts.append(f'<div class="scroll"><table><thead><tr>{head}</tr></thead><tbody>{rows}</tbody></table></div>')
    return "".join(parts) + "</section>"


def _cell(value: str | float) -> str:
    return value if isinstance(value, str) else f"{value:,}"


def _number(value: float) -> str:
    """The number as sent: at most six decimals, or six figures when it is smaller than that."""
    if value and abs(value) < 1e-4:
        return f"{value:.6g}"
    text = f"{value:,.6f}"
    return text.rstrip("0").rstrip(".")


def _stats(stats: list[Stat]) -> str:
    if not stats:
        return ""
    cards = []
    for stat in stats:
        unit = f" <small>{escape(stat.unit)}</small>" if stat.unit else ""
        card = f"<span>{escape(stat.label)}</span><b>{_number(stat.value)}{unit}</b>"
        if stat.before is not None:
            card += _change(stat)
        cards.append(f'<div class="stat">{card}</div>')
    return f'<div class="stats">{"".join(cards)}</div>'


def _change(stat: Stat) -> str:
    before, moved = stat.before, stat.value - stat.before
    was = f"was {_number(before)}"
    if not moved:
        return f"<span>No change, {was}</span>"
    tone = ""
    if stat.better:
        tone = ' class="good"' if (moved < 0) == (stat.better == "lower") else ' class="bad"'
    by = f"{_number(round(abs(moved) / abs(before) * 100, 1))}% " if before else f"{_number(abs(moved))} "
    return f"<span{tone}>{by}{'lower' if moved < 0 else 'higher'}, {was}</span>"


def _ticks(low: float, high: float) -> list[float]:
    """Round values that span ``low`` to ``high`` in about four steps."""
    span = (high - low) or abs(high) or 1
    power = 10 ** math.floor(math.log10(span / 4))
    step = next(size * power for size in (1, 2, 2.5, 5, 10) if size * power >= span / 4)
    first, last = math.floor(low / step), math.ceil(high / step)
    return [round(at * step, 12) for at in range(first, max(last, first + 1) + 1)]


def _chart(chart: Chart) -> str:
    series, labels, bars = chart.series, chart.labels, chart.type == "bar"
    values = [value for line in series for value in line.values if value is not None] or [0]
    # A bar's length is its value, so its axis starts at zero; a line may start near its lowest point.
    ticks = _ticks(min(0, *values), max(0, *values)) if bars else _ticks(min(values), max(values))
    low, high = ticks[0], ticks[-1]
    plot, tall = _WIDTH - _LEFT, _HEIGHT - _TOP - _BOTTOM

    def y(value: float) -> float:
        return _TOP + tall * (high - value) / (high - low)

    slot = plot / len(labels)

    def x(index: int) -> float:
        return _LEFT + slot * (index + .5)

    drawn = [f'<line class="grid" x1="{_LEFT}" x2="{_WIDTH}" y1="{y(tick):.1f}" y2="{y(tick):.1f}"/>'
             f'<text x="{_LEFT - 10}" y="{y(tick) + 4:.1f}" text-anchor="end">{_number(tick)}</text>' for tick in ticks]
    every = math.ceil(len(labels) * max(len(label[:18]) for label in labels) * 7.5 / plot) or 1
    drawn += [f'<text x="{x(at):.1f}" y="{_HEIGHT - 8}" text-anchor="middle">{escape(_short(label))}</text>'
              for at, label in enumerate(labels) if at % every == 0]
    drawn += _bars(series, x, y, slot) if bars else _lines(series, x, y)
    unit = f", {escape(chart.unit)}" if chart.unit else ""
    key = "" if len(series) == 1 else '<div class="key">' + "".join(
        f'<span class="c{at}"><i></i><span>{escape(line.name)}</span></span>' for at, line in enumerate(series)) + "</div>"
    title = escape(chart.title)
    return (f'<figure><h3>{title}{unit}</h3>{key}<svg viewBox="0 0 {_WIDTH} {_HEIGHT}" role="img" aria-label="{title}">'
            f'{"".join(drawn)}</svg><figcaption>Source: {escape(chart.source)}</figcaption></figure>')


def _short(label: str) -> str:
    return label if len(label) <= 18 else label[:17].rstrip() + "…"


def _bars(series, x, y, slot) -> list[str]:
    wide = min(slot * .72 / len(series), 56)
    drawn = []
    for at, line in enumerate(series):
        for index, value in enumerate(line.values):
            if value is None:
                continue
            left = x(index) + (at - len(series) / 2) * wide
            top, foot = sorted((y(value), y(0)))
            drawn.append(f'<rect class="c{at}" x="{left + 1.5:.1f}" y="{top:.1f}" width="{max(wide - 3, 1):.1f}" '
                         f'height="{max(foot - top, 1):.1f}" rx="{min(4, wide / 6):.1f}"/>')
            if wide >= 30:
                drawn.append(f'<text class="value" x="{left + wide / 2:.1f}" y="{top - 6 if value >= 0 else foot + 15:.1f}" '
                             f'text-anchor="middle">{_number(value)}</text>')
    return drawn


def _lines(series, x, y) -> list[str]:
    drawn = []
    # The first series is the subject, so it is drawn last, over the others.
    for at, line in reversed(list(enumerate(series))):
        points, pen = [], "M"
        for index, value in enumerate(line.values):
            if value is None:  # A gap in the measurements is a gap in the line.
                pen = "M"
                continue
            points.append(f"{pen}{x(index):.1f} {y(value):.1f}")
            pen = "L"
        drawn.append(f'<path class="c{at}" d="{" ".join(points)}"/>')
        measured = [(index, value) for index, value in enumerate(line.values) if value is not None]
        shown = measured if len(measured) <= 12 else measured[-1:]
        drawn += [f'<circle class="c{at}" cx="{x(index):.1f}" cy="{y(value):.1f}" r="3.5"/>' for index, value in shown]
    return drawn
