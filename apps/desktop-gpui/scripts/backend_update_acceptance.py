"""The backend update bar against a loopback status server, through every state of the contract.

`archie.sh accept PARITY_BACKEND_UPDATE_ONLY=1`. The bar shows only on positive evidence, holds while
nobody answers, sits flush on the textbox at its full width, covers no message, never moves the
textbox, and a failure can be dismissed.
"""
import json
import os
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread
from unittest.mock import patch

from parity_driver import require

BAR = "backend-update"
STEPS = ("waiting", "checking", "stopping", "starting", "verifying")


def _payload(state, step="waiting", label="Waiting for chats to finish", run="run-1", **fields):
    index = STEPS.index(step)
    return {"schema": 1, "state": state, "run_id": run, "step": step, "step_label": label,
            "step_index": index + 1, "step_total": 5, "progress": index / 5, "detail": None,
            "error": None, "hold_s": 4, **fields}


def exercise(parent, out):
    served = {"status": 200, "body": {"schema": 1, "state": "idle"}, "hits": 0}

    class Status(BaseHTTPRequestHandler):
        def log_message(self, *_args):
            pass

        def do_GET(self):
            known = self.path == "/api/backend-update"
            served["hits"] += known
            body = json.dumps(served["body"]).encode()
            self.send_response(served["status"] if known else 404)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with HTTPServer(("127.0.0.1", 0), Status) as server:
        # health: allow HX012 -- a loopback HTTP status thread in a test harness; no profile scope
        worker = Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            with patch.dict(os.environ, {"PARITY_BACKEND_UPDATE_ORIGIN": f"http://127.0.0.1:{server.server_port}"}), \
                    type(parent)(parent.runner) as window:
                window.ready()
                journey(window, out, served)
        finally:
            server.shutdown()
            worker.join()


def journey(window, out, served):
    def answer(body=None, status=200):
        served.update(status=status, body=body or {})

    def says(title, text):
        def shown(frame):
            bar = (frame["anchors"].get(BAR) or {}).get("text") or {}
            return bar.get("title") == title and bar.get("text") == text
        return window.wait(shown, f"the bar never said {title!r} / {text!r}")

    def gone(reason):
        return window.wait(lambda f: BAR not in f["anchors"], reason)

    def heard(count=2):
        target = served["hits"] + count
        window.wait(lambda _f: served["hits"] >= target, "the client stopped asking")

    def shot(name):
        time.sleep(0.6)
        window.png(out / f"backend-update-{name}.png")

    def layout(frame):
        # Lines and times tick by themselves; the update bar is what is under test.
        return {name: anchor["rect"] for name, anchor in frame["anchors"].items()
                if name in ("composer", "composer-input-surface", "draft") or name.startswith("message/")}

    def flush(frame):
        # Full width, no gap: the segments' lower edge is the textbox's upper edge.
        anchors = frame["anchors"]
        box, bar = anchors["composer-input-surface"]["rect"], anchors[BAR]["rect"]
        steps = anchors["backend-update-segments"]["rect"]
        print("bar", bar, "segments", steps, "textbox", box, flush=True)
        for name, rect in (("bar", bar), ("segments", steps)):
            require(abs(rect[0] - box[0]) < 0.5 and abs(rect[2] - box[2]) < 0.5, f"the {name} is not as wide as the textbox")
            # Rects are in 1/64 px, and the textbox reports itself inside its own 1 px top border.
            require(0 <= box[1] - rect[3] <= 64, f"there is a gap between the {name} and the textbox")

    # A silent backend with no update behind it is never called an update.
    heard()
    answer(status=502)
    heard()
    require(BAR not in window.read()["anchors"], "an unanswered request was shown as an update")

    window.click("draft")
    window.ids.type_ascii("Fixture message")
    window.ids.key("Return")
    window.wait(lambda f: not f["state"]["running"] and f["state"]["draft"] == "", "the turn did not settle")
    time.sleep(1)
    before = layout(window.read())
    require("composer-input-surface" in before, f"no composer to measure: {sorted(before)}")

    answer(_payload("running", detail="3 chats still running"))
    frame = says("Backend update in progress", "3 chats still running")
    for name in ("composer-input-surface", "draft"):
        require(layout(frame)[name] == before[name], f"the bar moved {name}")
    flush(frame)
    shot("waiting")

    answer(_payload("running", "stopping", "Stopping the backend"))
    says("Backend update in progress", "Stopping the backend")
    shot("stopping")
    # Nobody answers: still the update, until the hold runs out.
    answer(status=502)
    heard()
    says("Backend update in progress", "Stopping the backend")
    gone("the bar outlived its hold")

    answer(_payload("stalled", "starting", "Starting the new version",
                    error={"code": "step_timeout", "message": "This step is taking longer than it should."}))
    says("Backend update stalled", "Starting the new version")
    shot("stalled")
    answer(_payload("succeeded", "verifying", "Making sure it works", progress=1.0))
    frame = gone("a finished update kept its bar")
    require(layout(frame) == before, "clearing the bar moved the chat")

    reason = "The new version didn't start properly. The previous version is back."
    failed = {"error": {"code": "unhealthy", "message": reason}}
    answer(_payload("failed", "starting", "Starting the new version", **failed))
    says("Backend update failed", reason)
    shot("failed")
    window.resize("narrow")
    shot("failed-narrow")
    flush(window.read())
    window.click("backend-update-dismiss")
    gone("the failure could not be dismissed")
    heard()
    require(BAR not in window.read()["anchors"], "a dismissed failure came back")
    answer(_payload("running", "checking", "Checking the new version", run="run-2"))
    says("Backend update in progress", "Checking the new version")
    shot("narrow")
    answer({"detail": "Not Found"}, status=404)
    gone("an older backend kept the bar")
    print("backend update bar: idle, waiting, held, dropped, stalled, cleared, failed, dismissed, next run",
          flush=True)
