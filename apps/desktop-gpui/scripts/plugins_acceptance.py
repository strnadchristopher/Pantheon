"""Plugins lane acceptance: native controls, synthetic content, private display only."""
import time
from pathlib import Path
from parity_driver import require


def command(window, title, anchor):
    window.ids.key("k", "Control_L")
    window.state(overlay="palette")
    window.ids.type_ascii(title)
    window.wait(lambda f: anchor in f["anchors"], "plugin command missing: " + title)
    window.click(anchor)


def loaded(window, surface):
    return window.wait(lambda f: any(v["plugin"] == "hermes-genui" and v["surface"] == surface
                                    and not v["loading"] and not v["error"] for v in f["state"]["nativePlugins"]),
                       "GenUI did not load " + surface)


def plugins_journey(window, out, log):
    from shell_acceptance import set_appearance
    set_appearance(window)
    stage = log.with_name("plugins-stage")
    stage.write_text("ready")
    window.resize("wide")
    window.ids.key("h", "Control_L", "Shift_L")
    window.state(overlay="history")
    time.sleep(.1)
    window.ids.type_ascii("Native plugin fixture")
    window.ids.key("Return")
    window.click("stored:fixture-seed", from_edge=(18, 20))
    loaded(window, "blocks")
    # Refresh to pick up the focused board even if the directive was cached earlier.
    window.click("plugin-control/refresh-board")
    loaded(window, "blocks")
    time.sleep(.2)
    window.png(out / "plugins-genui-blocks.png")
    # A three-tile layout also keeps the native block controls usable.
    for _ in range(2):
        window.ids.key("Return", "Control_L", "Alt_L")
    time.sleep(.2)
    window.png(out / "plugins-genui-blocks-three-tiles.png")
    for _ in range(2):
        window.ids.key("w", "Control_L", "Alt_L")
    window.wait(lambda f: f["state"]["session"] == "fixture-seed", "fixture tile did not regain focus")

    command(window, "Open Today", "native-nav/hermes-genui/open-today")
    loaded(window, "today")
    window.png(out / "plugins-genui-today.png")
    window.ids.key("Escape")
    window.ready()
    command(window, "Open board pane", "native-nav/hermes-genui/open-pane")
    loaded(window, "board")
    window.wait(lambda f: "native-pane/hermes-genui/board" in f["anchors"], "board pane absent")
    window.png(out / "plugins-genui-board.png")
    stage.write_text("fail")
    window.click("plugin-control/refresh-board")
    window.wait(lambda f: any(v["surface"] == "board" and v["error"] for v in f["state"]["nativePlugins"]), "failure missing")
    window.png(out / "plugins-genui-error-retry.png")
    stage.write_text("ready")
    window.click("plugin-control/retry-plugin")
    loaded(window, "board")
    window.png(out / "plugins-genui-recovered.png")
    window.click("native-pane-close")
    set_appearance(window, "Walglass", True)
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
