"""Synthetic GenUI app and chart boards (`PARITY_GENUI_APP_ONLY=1`).

All content is synthetic. `fixture genui app` draws board a99b111e, a bill splitter written as an `app` block (state,
controls, results, a button and a note). `fixture genui charts` draws board c4a27e11, a two-series line chart;
`fixture genui parts` draws board d0e5a1c3, a bar chart beside a donut; `fixture genui kinds` horizontal bars beside a
scatter (e7f2b904) and `fixture genui stacks` stacked bars beside a pie (f1a6c385). Board state is kept per address in memory and
written to `genui-app-state.json` beside the private quota log, so the journey can see what a control saved and that
a reload reads it back.
"""
import json
import os

if "gallery_board" not in globals():  # the app concatenates the fixtures into one script
    from genui_gallery_fixture import GALLERY_TODAY, gallery_board

APP_BOARD = "a99b111e"
CHART_BOARD = "c4a27e11"
PARTS_BOARD = "d0e5a1c3"

BILL = {
    "type": "app",
    "title": "Split the bill",
    "state": {"total": 86.4, "people": 3, "tip": 18, "round_up": False},
    "controls": [
        {"kind": "number", "bind": "total", "label": "Bill", "unit": "$"},
        {"kind": "stepper", "bind": "people", "label": "People", "min": 1, "max": 20},
        {"kind": "choice", "bind": "tip", "label": "Tip", "options": [15, 18, 20, 25], "unit": "%"},
        {"kind": "toggle", "bind": "round_up", "label": "Round up"},
    ],
    "show": [
        {"label": "Each pays", "unit": "$", "big": True,
         "formula": "if(round_up, ceil(total*(1+tip/100)/people), total*(1+tip/100)/people)"},
        {"label": "Tip", "formula": "total*tip/100", "unit": "$"},
        {"label": "Total", "formula": "total*(1+tip/100)", "unit": "$"},
    ],
    "actions": [{"label": "Reset", "set": {"people": 3, "tip": 18, "round_up": 0}}],
    "when": [{"if": "people>8", "text": "Big table: many places add a service charge for {people}.",
              "tone": "warn"}],
    "text": "{people} people, {tip}% tip.",
}

LINE = [
    {"type": "chart", "kind": "line", "title": "Weekly distance", "unit": "km",
     "x": ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"],
     "series": [{"name": "This week", "data": [5.2, 0, 7.8, 6.1, 0, 14.5, 9.3]},
                {"name": "Last week", "data": [4.8, 6.0, 0, 7.2, 5.5, 11.0, 0]}]},
]
PARTS = [
    {"type": "columns", "children": [
        {"type": "chart", "kind": "bar", "title": "Revenue by quarter", "unit": "$M",
         "x": ["Q1", "Q2", "Q3", "Q4"], "series": [{"name": "Revenue", "data": [4.2, 5.1, 6.3, 5.8]}]},
        {"type": "chart", "kind": "donut", "title": "Where it goes", "unit": "$",
         "x": ["Rent", "Food", "Travel", "Fun"], "series": [{"name": "Spend", "data": [1800, 620, 340, 240]}]},
    ]},
]
KINDS = [
    {"type": "columns", "children": [
        {"type": "chart", "kind": "hbar", "title": "Time by project", "unit": "h",
         "x": ["Atlas", "Beacon", "Cinder", "Delta"], "series": [{"name": "Hours", "data": [38, 27, 21, 14]}]},
        {"type": "chart", "kind": "scatter", "title": "Price against range", "unit": "$k",
         "series": [{"name": "Cars", "points": [{"x": 250, "y": 32, "label": "Model A"}, {"x": 310, "y": 41},
                                                {"x": 358, "y": 45, "label": "Model C"}, {"x": 420, "y": 58},
                                                {"x": 512, "y": 79, "label": "Model E"}]}]},
    ]},
]
STACKS = [
    {"type": "columns", "children": [
        {"type": "chart", "kind": "stacked", "title": "Energy mix", "unit": "TWh", "x": ["2021", "2022", "2023", "2024"],
         "series": [{"name": "Solar", "data": [12, 16, 21, 27]}, {"name": "Wind", "data": [20, 22, 25, 28]},
                    {"name": "Gas", "data": [40, 36, 31, 26]}]},
        {"type": "chart", "kind": "pie", "title": "Team time", "unit": "h",
         "x": ["Build", "Review", "Meetings"], "series": [{"name": "Hours", "data": [22, 9, 6]}]},
    ]},
]
KINDS_BOARD = "e7f2b904"
STACKS_BOARD = "f1a6c385"


class GenUiAppLane:
    def __init__(self, fixture, quota_log):
        self.fixture = fixture
        self.boards = {}
        self.state = {}
        self.log = quota_log.with_name("genui-app-state.json") if quota_log else None
        # PARITY_GENUI_GALLERY_ONLY=1 shares this lane: its boards are drawn the same way.
        self.gallery = os.environ.get("PARITY_GENUI_GALLERY_ONLY") == "1"

    def read(self, path, route):
        """The answer to a GenUI REST path, or None when it is not this lane's board."""
        if self.gallery and path.startswith("/dashboard"):
            return {"ok": True} if path.endswith("/state") else {"blocks": GALLERY_TODAY}
        address = path.removeprefix("/blocks/").removesuffix("/state")
        if address not in self.boards:
            return None
        if not path.endswith("/state"):
            return self.boards[address]
        if route.get("verb") == "PUT":
            self.state[address] = route["body"]["state"]
            if self.log is not None:
                self.log.write_text(json.dumps(self.state))
            return {"ok": True}
        return {"state": self.state.get(address, {})}

    def submit(self, sid, text):
        """True when this lane owns the turn's reply."""
        if self.gallery and (drawn := gallery_board(text)):
            address, reply, board = drawn
            self.boards[address] = board
            self.fixture.complete(sid, reply)
            return True
        if text == "fixture genui app":
            self.boards[APP_BOARD] = {"version": 2, "blocks": [BILL]}
            self.fixture.complete(sid, f'Here is a bill splitter.\n\n::blocks{{id="{APP_BOARD}"}}')
            return True
        if text == "fixture genui charts":
            self.boards[CHART_BOARD] = {"blocks": LINE}
            self.fixture.complete(sid, f'Your week, against the one before.\n\n::blocks{{id="{CHART_BOARD}"}}')
            return True
        for prompt, address, blocks, words in (
                ("fixture genui parts", PARTS_BOARD, PARTS, "The quarter, and where it went."),
                ("fixture genui kinds", KINDS_BOARD, KINDS, "Where the hours went, and price against range."),
                ("fixture genui stacks", STACKS_BOARD, STACKS, "The energy mix, and the team's week.")):
            if text == prompt:
                self.boards[address] = {"blocks": blocks}
                self.fixture.complete(sid, f'{words}\n\n::blocks{{id="{address}"}}')
                return True
        return False
