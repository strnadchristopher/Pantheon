"""Real-pair step: the agent's browser in the screen view (``real_pair_acceptance.py``), on a real Xvfb,
Chrome and x11vnc. It starts as the agent's does, with no window, which is a black screen.

*pair* is the running journey module: its waits and screenshots."""
import contextlib
import shutil
import subprocess
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from parity_driver import apply_rect

SIZE = (1920, 1080)
CDP_PORT = 9222
PAGE = b"""<!doctype html><title>Agent page</title><style>*{margin:0;font:60px sans-serif}
button,input{position:fixed;left:0;width:100vw;height:50vh}button{top:0;background:#9fd}input{top:50vh}</style>
<button onclick="fetch('/clicked')">Press me</button>
<input placeholder="Type here" oninput="fetch('/typed?'+encodeURIComponent(this.value))">"""


@contextlib.contextmanager
def _agent_browser(home):
    """The agent's page server and its windowless Chrome on a virtual screen; yields (port, requests)."""
    asked = []

    class Page(BaseHTTPRequestHandler):
        def do_GET(self):
            asked.append(self.path)
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write(PAGE)

        def log_message(self, *_args):
            pass

    chrome = next(filter(None, map(shutil.which, ("google-chrome-stable", "chromium"))))
    server = ThreadingHTTPServer(("127.0.0.1", 0), Page)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    procs = [subprocess.Popen(["Xvfb", ":88", "-screen", "0", f"{SIZE[0]}x{SIZE[1]}x24", "-nolisten", "tcp"])]
    try:
        time.sleep(1)
        procs.append(subprocess.Popen(
            [chrome, f"--user-data-dir={home}", f"--remote-debugging-port={CDP_PORT}", "--ozone-platform=x11",
             "--no-startup-window", "--no-first-run", "--disable-gpu", "--password-store=basic"],
            env={"PATH": "/usr/bin", "HOME": str(home), "DISPLAY": ":88"}))
        yield server.server_port, asked
    finally:
        for proc in reversed(procs):
            proc.terminate()
            proc.wait(10)
        server.shutdown()


def agent_screen(j, check, pair):
    """With no window it says so and offers one; then a real page is seen, clicked and typed in."""
    w = j.window
    home = j.out / "tmp" / "agent-chrome"
    home.mkdir(parents=True)
    screen = lambda f: f["state"]["screen"]
    with _agent_browser(home) as (port, asked), open(j.backend.home / "config.yaml", "a", encoding="utf-8") as config:
        config.write(f"browser:\n  cdp_url: http://127.0.0.1:{CDP_PORT}\n")
        config.flush()

        def point(x, y):
            left, top, right, bottom = apply_rect(w.read()["anchors"]["screen-image"])
            w.ids.move_in_client(w.window, round(left + (right - left) * x), round(top + (bottom - top) * y))
            w.ids.button(True)
            time.sleep(.05)
            w.ids.button(False)
            time.sleep(.5)

        def until(accept):
            return pair.soft_wait(w, lambda _: accept()) is not None

        w.click("screen-toggle")
        closed = pair.soft_wait(w, lambda f: "screen-open-browser" in f["anchors"])
        check("no window: says so instead of showing black", closed and not screen(closed)["frame"], screen(w.read()))
        pair.shot(w, j.out, "agent-screen-closed")
        w.click("screen-open-browser")
        shown = pair.soft_wait(w, lambda f: screen(f)["frame"] and "screen-take-over" in f["anchors"])
        check("Open browser shows the whole screen", shown and tuple(screen(shown)["size"]) == SIZE, screen(w.read()))
        time.sleep(3)
        pair.shot(w, j.out, "agent-screen-open")
        w.click("screen-take-over")
        check("control is taken", pair.soft_wait(w, lambda f: screen(f)["driving"]), screen(w.read()))
        point(.3, .06)  # the address bar
        w.ids.type_ascii(f"127.0.0.1:{port}/page")
        w.ids.key("Return")
        check("an address typed in the viewer opens", until(lambda: "/page" in asked), asked)
        time.sleep(1)
        point(.5, .3)
        check("a click reaches the page", until(lambda: "/clicked" in asked), asked)
        point(.5, .8)
        for char in "hello Pantheon":  # at a person's pace: GPUI merges key releases that arrive together
            w.ids.type_ascii(char)
            time.sleep(.06)
        check("typing reaches the page", until(lambda: "/typed?hello%20Pantheon" in asked), asked)
        pair.shot(w, j.out, "agent-screen-page", park=False)
        w.ids.key("w", "Control_L")
        check("closing the last tab says so again",
              pair.soft_wait(w, lambda f: "screen-open-browser" in f["anchors"] and not screen(f)["frame"]),
              screen(w.read()))
        pair.shot(w, j.out, "agent-screen-closed-again")
        w.click("screen-hand-back")
        check("control goes back to the agent", pair.soft_wait(w, lambda f: screen(f)["holder"] == "agent"), screen(w.read()))
        w.click("screen-close")
