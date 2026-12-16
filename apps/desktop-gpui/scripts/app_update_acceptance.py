"""Update app end to end against a loopback feed and a disposable install root.

`archie.sh accept PARITY_APP_UPDATE_ONLY=1`. The backend fixture only offers its release until
Update backend checks and downloads it, then refuses the first restart because work is running
(the card names it), fails the first cutover and succeeds on the retry. The app feed first offers
an archive whose checksum is wrong (the run stops at Downloading and is retried), then a real one:
Checking → Downloading → Installing → Restart needed. Fixture runs never switch or relaunch.
"""
import hashlib
import io
import json
import os
import shutil
import tarfile
import tempfile
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
from threading import Thread
from unittest.mock import patch

BUILD = "20990101.1200-aaaaaaaaaaaa"
COMMIT = "a" * 40


def _archive():
    data = io.BytesIO()
    identity = json.dumps({"buildId": BUILD, "commit": COMMIT, "builtAt": "x"}).encode()
    with tarfile.open(fileobj=data, mode="w:gz") as tar:
        for name, body, mode in (("fork-build.json", identity, 0o644),
                                 ("hermes-desktop-gpui", b"#!/bin/sh\nexit 0\n", 0o755)):
            info = tarfile.TarInfo(name)
            info.size, info.mode = len(body), mode
            tar.addfile(info, io.BytesIO(body))
    return data.getvalue()


def _commits():
    """The fork's commit list as GitHub returns it, newest first (the fixture build has no base)."""
    def commit(sha, message, parents=1):
        return {"sha": sha * 40, "parents": [{}] * parents,
                "commit": {"message": message, "committer": {"date": "2026-12-15T18:00:00Z"}}}
    return [commit("c", "feat(gpui): settings gets an Updates page with patch notes"),
            commit("d", "Merge pull request #99 from strnadchristopher/feat/x", 2),
            commit("e", "fix(gpui): the update key downloads instead of the background watch"),
            commit("f", "Use OS-owned locks for the release root")]


def exercise(parent, out):
    archive = _archive()
    served = {"corrupt": True}
    requests = []

    class Feed(BaseHTTPRequestHandler):
        def log_message(self, format: str, *args: object) -> None:
            pass

        def do_GET(self):
            requests.append(self.path)
            if self.path.startswith("/commits"):
                body = json.dumps(_commits()).encode()
            elif self.path.endswith(".tar.gz"):
                body = archive
            else:
                digest = hashlib.sha256(archive).hexdigest()
                body = json.dumps({"buildId": BUILD, "commit": COMMIT, "assets": {"linux-x64-gpui": {
                    "name": f"Hermes-gpui-{BUILD}-linux-x64.tar.gz",
                    "url": f"http://127.0.0.1:{port}/app.tar.gz",
                    "size": len(archive), "sha256": "0" * 64 if served["corrupt"] else digest,
                }}}).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    root = Path(tempfile.mkdtemp(prefix="gpui-update-root-"))
    env = {"PANTHEON_GPUI_ROOT": str(root), "PARITY_UPDATE_STAGE_MS": "1500",
           "PARITY_BACKEND_UNSTAGED": "1", "PARITY_BACKEND_BUSY": "1"}
    with HTTPServer(("127.0.0.1", 0), Feed) as server, patch.dict(os.environ, env):
        port = server.server_port
        os.environ["PANTHEON_PATCH_NOTES_URL"] = f"http://127.0.0.1:{port}/commits"
        # health: allow HX012 -- a loopback HTTP feed thread in a test harness; no profile scope
        worker = Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            with type(parent)(parent.runner, feed=f"http://127.0.0.1:{port}/latest.json") as window:
                window.ready()
                backend_journey(window, out)
                journey(window, out, served, requests, root)
        finally:
            server.shutdown()
            worker.join()
            shutil.rmtree(root, ignore_errors=True)


def _anchors(window):
    return window.read()["anchors"].keys()


def _wait(window, anchor, reason):
    try:
        return window.wait(lambda f: anchor in f["anchors"], reason)
    except Exception:
        shown = sorted(a for a in _anchors(window) if a.startswith("update-"))
        print(f"{reason}; update anchors: {shown}", flush=True)
        raise


def _shot(window, out, name):
    time.sleep(0.35)
    window.png(out / f"app-update-{name}.png")


UPDATES_TAB = 5


def _open_updates(window):
    """Settings → Updates without the sidebar key (which downloads)."""
    window.ids.key("comma", "Control_L")
    window.state(overlay="appearance")
    window.click(f"settings-tab-{UPDATES_TAB}")
    window.state(settingsTab=UPDATES_TAB)


def backend_journey(window, out):
    _open_updates(window)
    _wait(window, "update-backend-state-available", "the backend check did not offer its release")
    assert not any(a.startswith("update-backend-stage-") for a in _anchors(window)), "bar before the click"
    _shot(window, out, "backend-available")
    window.click("update-backend")
    window.click("update-backend")
    _wait(window, "update-backend-stage-0-active", "backend Downloading never started")
    _shot(window, out, "backend-downloading")
    _wait(window, "update-backend-stage-1-active", "backend Installing never started")
    _wait(window, "update-backend-stage-0-done", "backend Downloading was not marked done")
    _shot(window, out, "backend-installing")
    _wait(window, "update-backend-state-ready", "the backend release never became ready")
    _wait(window, "update-backend-stage-2-done", "backend Restart needed was not reached")
    _shot(window, out, "backend-restart-needed")
    # Restart backend: work is running, so it waits and names that work instead of cutting over.
    window.click("update-backend")
    _wait(window, "update-backend-state-waiting", "the busy backend restarted anyway")
    _wait(window, "update-backend-active", "the waiting card did not name the running work")
    _shot(window, out, "backend-waiting")
    # The work finishes; the retried request cuts over. The fixture fails the first cutover.
    _wait(window, "update-backend-state-failed", "the first cutover did not fail")
    _wait(window, "update-backend-stage-2-failed", "the bar did not mark the restart as failed")
    _shot(window, out, "backend-restart-failed")
    window.click("update-backend")
    _wait(window, "update-backend-state-up-to-date", "the retried restart did not finish")
    _shot(window, out, "backend-updated")
    window.ids.key("Escape")
    window.state(overlay=None)
    print("backend update: checked, downloaded, installed, waited for work, failed, retried, current",
          flush=True)


def journey(window, out, served, requests, root):
    _open_updates(window)
    # The background check only offers the release; nothing downloads before the click.
    _wait(window, "update-app-state-available", "the background check did not offer the release")
    assert not any(path.endswith(".tar.gz") for path in requests), "downloaded before Update app"
    _wait(window, "updates-page", "Updates is not a Settings page")
    _wait(window, "update-patch-notes", "the patch notes column did not paint")
    for _ in range(50):
        if any(path.startswith("/commits") for path in requests):
            break
        time.sleep(0.2)
    else:
        raise AssertionError("patch notes were never requested")
    time.sleep(0.5)
    _shot(window, out, "available")

    checks = sum(path.endswith("latest.json") for path in requests)
    # The sidebar's update key checks the channel first, then downloads, and shows the page.
    window.ids.key("Escape")
    window.state(overlay=None)
    window.click("sidebar-update")
    window.state(overlay="appearance", settingsTab=UPDATES_TAB)
    # A second press while it checks starts nothing new.
    window.click("update-app")
    _wait(window, "update-app-stage-0-active", "Downloading never started")
    assert sum(path.endswith("latest.json") for path in requests) == checks + 1, "click did not re-check"
    _shot(window, out, "downloading-corrupt")
    _wait(window, "update-app-state-failed", "the corrupt archive did not fail")
    _wait(window, "update-app-stage-0-failed", "the bar did not mark Downloading as failed")
    assert not list(root.glob(".stage-*")), "a failed download left its staging tree"
    assert not (root / "releases" / BUILD).exists(), "a failed download left a release"
    window.click("update-app-details")
    _shot(window, out, "failed")

    # The feed is fixed; Try again checks again and runs through every stage.
    served["corrupt"] = False
    window.click("update-app")
    _wait(window, "update-app-stage-0-active", "retry did not download")
    _shot(window, out, "downloading")
    _wait(window, "update-app-stage-1-active", "Installing never started")
    _wait(window, "update-app-stage-0-done", "Downloading was not marked done")
    _shot(window, out, "installing")
    _wait(window, "update-app-state-ready", "the update never became ready")
    _wait(window, "update-app-stage-2-done", "Restart needed was not reached")
    _shot(window, out, "restart-needed")
    # A ready update waits, verified, in one staging tree; restart moves it into releases/.
    staged = list(root.glob(".stage-*/unpacked/hermes-desktop-gpui"))
    assert len(staged) == 1, f"expected one verified staged release, saw {staged}"
    assert not (root / "current").exists(), "a fixture switched the install"
    downloads = sum(path.endswith(".tar.gz") for path in requests)
    assert downloads == 2, f"expected one download per attempt, saw {downloads}"

    # Theme-aware: the finished bar in the light theme.
    window.ids.key("Escape")
    window.state(overlay=None)
    window.ids.key("comma", "Control_L")
    window.state(overlay="appearance")
    window.click("appearance-light")
    window.wait(lambda f: f["state"]["shell"].get("appearance") == "Light", "Light did not apply")
    window.click(f"settings-tab-{UPDATES_TAB}")
    window.state(settingsTab=UPDATES_TAB)
    _wait(window, "update-app-stage-2-done", "light theme lost the ready bar")
    _shot(window, out, "restart-needed-light")
    print(f"app update: available, failed at downloading, retried, ready; downloads={downloads}", flush=True)
