"""Plugins lane acceptance: native controls, synthetic content, private display only."""
import time
from parity_driver import require, apply_rect


def command(window, title, anchor):
    window.ids.key("p", "Control_L")
    window.state(overlay="palette")
    window.wait(lambda f: (f["anchors"].get("paletteInput", {}).get("ax") or {}).get("focused"), "palette did not focus")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii(title)
    window.wait(lambda f: anchor in f["anchors"]
                and (f["anchors"].get("paletteInput", {}).get("text") or {}).get("value") == title
                and 0 < apply_rect(f["anchors"][anchor])[1] < f["viewport"][1] - 40,
                "plugin command missing: " + title)
    time.sleep(.1)
    window.click(anchor)
    window.wait(lambda f: f["state"]["overlay"] != "palette", "plugin command did not open")
    time.sleep(.15)


def loaded(window, surface):
    frame = window.wait(lambda f: any(v["plugin"] == "hermes-genui" and v["surface"] == surface
                                    and not v["loading"] and not v["error"] for v in f["state"]["nativePlugins"]),
                       "GenUI did not load " + surface)
    time.sleep(.15)
    return frame


def quiet_board(window, log, surface, boards=1, seconds=12):
    """An unchanged board stays as drawn through its background polls (every 5 s): the Plan
    board on a project page reloaded on screen with a "Refreshing…" row on each one.
    Each of the `boards` on screen polls for itself, and the log does not say which one read."""
    reads = log.with_name("plugins-reads")

    def fetched():
        lines = reads.read_text(encoding="utf-8").splitlines() if reads.is_file() else []
        return sum(1 for line in lines if not line.endswith("/state"))

    def drawn():
        views = [v for v in window.read()["state"]["nativePlugins"] if v["surface"] == surface]
        return [[(n["key"], n["text"]) for n in v["nodes"]] for v in views]
    settled, before, end = drawn(), fetched(), time.time() + seconds
    while time.time() < end:
        now = drawn()
        require(not any(key == "refreshing" for view in now for key, _ in view),
                "a background poll showed Refreshing… on the board")
        require(now == settled, "an unchanged board redrew during a quiet period")
        time.sleep(.05)
    polls = fetched() - before
    require(boards <= polls <= boards * (seconds // 5 + 1), f"{polls} reads of {boards} boards in {seconds}s of quiet")
    print(f"quiet board ({surface}): unchanged for {seconds}s through {polls} polls")


def plugins_journey(window, out, log):
    from shell_acceptance import set_appearance
    set_appearance(window)
    stage = log.with_name("plugins-stage")
    stage.write_text("ready")
    window.resize("wide")
    window.ids.key("h", "Control_L", "Shift_L")
    window.state(overlay="history")
    time.sleep(.1)
    window.ids.key("a", "Control_L")
    window.ids.type_ascii("Native plugin fixture")
    window.ids.key("Return")
    window.click("stored:fixture-seed", from_edge=(18, 20))
    loaded(window, "blocks")
    # Refresh to pick up the focused board even if the directive was cached earlier.
    window.click("plugin-control/refresh-board")
    loaded(window, "blocks")
    time.sleep(.2)
    window.png(out / "plugins-genui-blocks.png")
    quiet_board(window, log, "blocks")
    # Keep the 320px tile floor while exercising side-by-side tiles.
    window.runner.contract["viewports"]["plugins-three"] = [1600, 900]
    window.resize("plugins-three")
    window.ids.key("Return", "Control_L", "Alt_L")
    window.click("layout-columns")
    window.wait(lambda f: f["state"]["layout"] == "columns", "column layout did not apply")
    time.sleep(.2)
    window.png(out / "plugins-genui-blocks-three-tiles.png")
    window.ids.key("w", "Control_L", "Alt_L")
    window.wait(lambda f: f["state"]["session"] == "fixture-seed", "fixture tile did not regain focus")
    window.click("layout-grid")
    window.wait(lambda f: f["state"]["layout"] == "grid", "grid layout did not restore")
    # Opening the stored chat replaced the lone empty tile, so it is the only one left.
    window.state(session="fixture-seed", tabs=1)
    window.resize("wide")


    command(window, "Open Today", "native-nav/hermes-genui/open-today")
    loaded(window, "today")
    window.png(out / "plugins-genui-today.png")
    window.ids.key("Escape")
    window.ready()
    command(window, "Open board pane", "native-nav/hermes-genui/open-pane")
    loaded(window, "board")
    window.wait(lambda f: "native-pane/hermes-genui/board" in f["anchors"], "board pane absent")
    frame = window.read()
    if "chat" in frame["anchors"]:
        require(apply_rect(frame["anchors"]["chat"])[2] <= apply_rect(frame["anchors"]["native-pane/hermes-genui/board"])[0] + 1,
                "native pane overlaps the chat")
    window.png(out / "plugins-genui-board.png")
    quiet_board(window, log, "board", boards=2)  # the chat still shows its own board beside the pane
    stage.write_text("fail")
    window.click("plugin-control/refresh-board")
    window.wait(lambda f: any(v["surface"] == "board" and v["error"] for v in f["state"]["nativePlugins"]), "failure missing")
    window.png(out / "plugins-genui-error-retry.png")
    stage.write_text("ready")
    window.click("plugin-control/retry-plugin")
    loaded(window, "board")
    window.png(out / "plugins-genui-recovered.png")
    window.click("native-pane-close")
    from shell_acceptance import walglass_theme
    walglass_theme(window, out, True)
    command(window, "Open Today", "native-nav/hermes-genui/open-today")
    loaded(window, "today")
    window.png(out / "plugins-genui-today-glass.png")
    window.ids.key("Escape")
    window.ready()
    set_appearance(window)
    stage.unlink()
    command(window, "Open Memory", "native-nav/hermes-memory-ui/open")
    window.wait(lambda f: any(v["plugin"] == "hermes-memory-ui" and v["surface"] == "page" and not v["loading"] and not v["error"]
                             for v in f["state"]["nativePlugins"]), "compiled Memory UI regressed")
    window.png(out / "plugins-memory-regression.png")
    window.ids.key("Escape")
    window.ready()
    python_plugins_journey(window, out, log)


def python_plugins_journey(window, out, log):
    from shell_acceptance import set_appearance
    def ready(surface, plugin="native-ui-example"):
        return window.wait(lambda f: any(v["plugin"] == plugin and v["surface"] == surface and not v["loading"] and not v["error"]
                                        for v in f["state"]["nativePlugins"]), "Python native surface did not load: " + surface)
    command(window, "Open Observatory", "native-nav/native-ui-example/open")
    ready("page")
    window.png(out / "plugins-python-example-page.png")
    window.click("plugin-control/record")
    window.wait(lambda f: any(v["plugin"] == "native-ui-example" and v["surface"] == "page"
        and any(n["key"] == "count" and n["text"] == "1 checks recorded" for n in v["nodes"]) for v in f["state"]["nativePlugins"]),
        "Python action did not update immediately")
    window.png(out / "plugins-python-example-action.png")
    ready("page")
    window.ids.key("Escape")
    window.ready()
    command(window, "Open Observatory pane", "native-nav/native-ui-example/open-pane")
    ready("pane")
    window.png(out / "plugins-python-example-pane.png")
    stage = log.with_name("python-plugins-stage")
    stage.write_text("fail")
    window.click("plugin-control/record")
    window.wait(lambda f: any(v["plugin"] == "native-ui-example" and v["surface"] == "pane" and v["error"]
                             for v in f["state"]["nativePlugins"]), "Python failure did not surface")
    window.png(out / "plugins-python-example-error.png")
    stage.unlink()
    window.click("plugin-control/retry-plugin")
    ready("pane")
    window.click("native-pane-close")
    command(window, "Observatory settings", "native-nav/native-ui-example/open-settings")
    ready("settings")
    window.click("plugin-control/quiet")
    ready("settings")
    window.png(out / "plugins-python-example-settings.png")
    window.ids.key("Escape")
    window.ready()
    command(window, "Python session appearance", "native-nav/native-session-appearance/open")
    ready("settings", "native-session-appearance")
    window.click("plugin-control/color/5")
    ready("settings", "native-session-appearance")
    window.png(out / "plugins-python-example-appearance-port.png")
    window.ids.key("Escape")
    window.ready()
    set_appearance(window, "Walglass", True)
    window.resize("narrow")
    command(window, "Open Observatory pane", "native-nav/native-ui-example/open-pane")
    ready("pane")
    window.png(out / "plugins-python-example-pane-glass-narrow.png")
    window.click("native-pane-close")
    set_appearance(window)
    window.resize("wide")
