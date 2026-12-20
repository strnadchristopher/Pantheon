"""PARITY_GENUI_APP_ONLY=1: a model-authored tool that the reader plays with, and charts the reader can touch.

Synthetic fixture only (`genui_app_fixture.py`). Reply one draws a bill splitter (`app` block). The journey steps
the people stepper, picks a tip, flips the round-up toggle, steps people again from the keyboard and types a new
bill, checking the worked-out results each time; the board's saved state carries the new numbers and a reload reads
them back. Later replies draw a line chart, a bar chart beside a donut, horizontal bars beside a scatter, and stacked
bars beside a pie: a click on a point, bar, segment or slice lights it with its readout, and Esc or a click on empty
plot space lets it go.
"""
import json
import time

from genui_app_fixture import APP_BOARD, CHART_BOARD, KINDS_BOARD, PARTS_BOARD, STACKS_BOARD
from parity_driver import apply_rect, require


def journey(window, out, log):
    saved = log.with_name("genui-app-state.json")
    saved.unlink(missing_ok=True)

    def view(frame, address):
        return next((row for row in frame["state"].get("nativePlugins") or []
                     if row["plugin"] == "hermes-genui" and row["resource"] == address and not row["loading"]), None)

    def says(frame, address, text):
        row = view(frame, address)
        return row is not None and any(n["text"] == text for n in row["nodes"])

    def shot(name, settle=0.5):
        window.ids.move(0, 0)
        time.sleep(settle)  # results tick and marks ease to rest before the capture
        window.png(out / name)

    def send(text):
        window.click("draft")
        window.ids.type_ascii(text)
        window.state(draft=text)
        window.ids.key("Return")

    def click(name):
        frame = window.wait(lambda f: name in f["anchors"], f"{name} was not painted")
        top, bottom = apply_rect(frame["anchors"][name])[1::2]
        require(0 <= top and bottom <= frame["viewport"][1], f"{name} is outside the window: {top}-{bottom}")
        window.click(name)

    def each_pays(text, why):
        return window.wait(lambda f: says(f, APP_BOARD, f"Each pays: {text}"), why)

    # The tool as the model wrote it.
    send("fixture genui app")
    window.wait(lambda f: says(f, APP_BOARD, "Each pays: $33.98") and not f["state"]["running"],
                "the bill splitter did not draw its starting result")
    frame = window.read()
    require(says(frame, APP_BOARD, "Tip: $15.55") and says(frame, APP_BOARD, "3 people, 18% tip."),
            "the starting results or text are wrong")
    shot("genui-app-default.png")

    # A stepper, a choice and a toggle; each result follows.
    click("plugin-control/0/control/1/up")
    each_pays("$25.49", "the people stepper did not change the result")
    click("plugin-control/0/control/2/option/2")
    each_pays("$25.92", "the tip choice did not change the result")
    window.wait(lambda f: says(f, APP_BOARD, "Total: $103.68"), "the 20% tip did not reach the total")
    click("plugin-control/0/control/3")
    each_pays("$26.00", "rounding up did not apply")
    # The keyboard steps a focused stepper.
    click("plugin-control/0/control/1")
    window.ids.key("Right")
    each_pays("$21.00", "the Right key did not step people from 4 to 5")
    # A typed bill.
    click("plugin-control/0/control/0/input")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii("120")
    each_pays("$29.00", "the typed bill did not reach the result")
    window.wait(lambda f: says(f, APP_BOARD, "5 people, 20% tip."), "the text did not follow the state")
    shot("genui-app-changed.png")

    # The new numbers are saved with the board, and a reload reads them back.
    window.wait(lambda f: saved.exists() and any(
        slot.endswith("~app") and value.get("people") == 5 and value.get("total") == 120
        for slot, value in json.loads(saved.read_text()).get(APP_BOARD, {}).items()), "the app state was not saved")
    click("plugin-control/refresh-board")
    each_pays("$29.00", "a reload lost the reader's numbers")
    click("plugin-control/0/action/0")
    each_pays("$47.20", "Reset did not set people, tip and rounding back")

    def draw(prompt, address, what):
        send(prompt)
        window.wait(lambda f: view(f, address) is not None and not f["state"]["running"], f"{what} did not draw")

    def pin(mark, chart, what, from_edge=None):
        window.wait(lambda f: f"chart-readout/{chart}" not in f["anchors"], f"{what}: an earlier pin is still lit")
        if from_edge:
            window.click(mark, from_edge=from_edge)
        else:
            click(mark)
        window.wait(lambda f: f"chart-readout/{chart}" in f["anchors"], f"a clicked {what} showed no readout")

    def let_go(chart, what):
        window.wait(lambda f: f"chart-readout/{chart}" not in f["anchors"], f"{what} was not let go")

    def press_beside(mark, dx, dy):
        """A click on plot space next to a mark, where nothing is drawn."""
        left, top, right, _ = apply_rect(window.read()["anchors"][mark])
        window.ids.move_in_client(window.window, round((right if dx > 0 else left) + dx), round(top + dy))
        window.ids.button(True)
        window.ids.button(False)

    # A line chart: a point lights with its readout; Esc lets it go.
    draw("fixture genui charts", CHART_BOARD, "the line chart")
    pin("chart-mark/0/chart/0/5", "0/chart", "point")
    shot("genui-chart-selected.png")
    window.ids.key("Escape")
    let_go("0/chart", "Esc: the point")

    # A bar and a donut slice; Esc lets the focused donut go, a click on empty plot space the bar.
    draw("fixture genui parts", PARTS_BOARD, "the bar and donut")
    pin("chart-mark/0.children.0/chart/0/2", "0.children.0/chart", "bar")
    pin("chart-mark/0.children.1/chart/0/1", "0.children.1/chart", "donut slice")
    shot("genui-chart-bar-donut-selected.png")
    window.ids.key("Escape")
    let_go("0.children.1/chart", "Esc: the slice")
    press_beside("chart-mark/0.children.0/chart/0/2", 8, 6)
    let_go("0.children.0/chart", "a click on empty plot space: the bar")

    # Horizontal bars and a scatter, then stacked bars and a pie, its slice found by where the click lands.
    draw("fixture genui kinds", KINDS_BOARD, "the horizontal bars and scatter")
    pin("chart-mark/0.children.0/chart/0/1", "0.children.0/chart", "horizontal bar")
    pin("chart-mark/0.children.1/chart/0/4", "0.children.1/chart", "scatter point")
    shot("genui-chart-hbar-scatter-selected.png")
    window.ids.key("Escape")
    let_go("0.children.1/chart", "Esc: the scatter point")
    press_beside("chart-mark/0.children.0/chart/0/1", -40, 4)
    let_go("0.children.0/chart", "a click beside the horizontal bar")
    draw("fixture genui stacks", STACKS_BOARD, "the stacked bars and pie")
    pin("chart-mark/0.children.0/chart/1/3", "0.children.0/chart", "stack segment")
    # 30 px right of the disc's centre line, 30 px down from its top: inside the first slice (Build, 59%).
    pin("chart-mark/0.children.1/chart/disc", "0.children.1/chart", "pie slice", from_edge=(114, 30))
    shot("genui-chart-stacked-pie-selected.png")
