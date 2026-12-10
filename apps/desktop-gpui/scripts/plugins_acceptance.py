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
    stage = log.with_name("plugins-stage")
    stage.write_text("ready")
    window.resize("wide")
    window.click("stored:fixture-seed", from_edge=(18, 20))
    loaded(window, "blocks")
    # Refresh to pick up the focused board even if the directive was cached earlier.
    window.click("plugin-control/refresh-board")
    loaded(window, "blocks")
    time.sleep(.2)
    window.png(out / "plugins-genui-blocks.png")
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
