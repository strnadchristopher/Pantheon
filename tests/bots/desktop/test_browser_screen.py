"""The viewer opens the X display an attached CDP browser is really on, and only that screen's input is fenced."""

from __future__ import annotations

import json
import os
import shutil
import socket
import subprocess
import sys
import threading
import time

import pytest

from bots.desktop import browser_screen, lease, runtime
from tests.bot_desktop_lease import reset_lease

CLIENT = """
import socket, sys, time
x = socket.socket(socket.AF_UNIX); x.connect(sys.argv[1])
x.sendall(b"l\\0\\x0b\\0\\0\\0\\0\\0\\0\\0\\0\\0"); x.recv(8)
s = socket.socket(); s.bind(("127.0.0.1", 0)); s.listen()
print(s.getsockname()[1], flush=True); time.sleep(120)
"""


@pytest.fixture(autouse=True)
def _fresh(monkeypatch):
    reset_lease()
    browser_screen._cache.clear()
    browser_screen._tabs.clear()
    monkeypatch.setattr(runtime, "published_env", lambda: {"DISPLAY": ":20"})
    yield
    reset_lease()


def _attach(monkeypatch, url: str) -> None:
    from browser import session_cdp
    monkeypatch.setattr(session_cdp, "get_cdp_override_raw", lambda: url)


def _on_screen(monkeypatch, display: str = ":99", port: int = 9222) -> browser_screen.BrowserScreen:
    screen = browser_screen.BrowserScreen(display, port, size=(1920, 1080))
    _attach(monkeypatch, f"http://127.0.0.1:{port}")
    monkeypatch.setattr(browser_screen, "_probe", lambda port: screen)
    return screen


@pytest.mark.skipif(not all(map(shutil.which, ("Xvfb", "ss"))), reason="needs Xvfb and ss")
def test_finds_the_display_the_cdp_listener_is_connected_to(monkeypatch):
    read, write = os.pipe()
    xvfb = subprocess.Popen(["Xvfb", "-displayfd", str(write), "-screen", "0", "320x240x24", "-nolisten", "tcp", "-ac"],
                            pass_fds=(write,), stderr=subprocess.DEVNULL)
    os.close(write)
    client = None
    try:
        with os.fdopen(read) as pipe:
            number = pipe.readline().strip()
        client = subprocess.Popen([sys.executable, "-c", CLIENT, f"/tmp/.X11-unix/X{number}"],
                                  stdout=subprocess.PIPE, text=True)
        port = int(client.stdout.readline())
        _attach(monkeypatch, f"http://127.0.0.1:{port}")
        found = browser_screen.resolve()
        assert found is not None and (found.display, found.port, found.size) == (f":{number}", port, (320, 240))
        if shutil.which("x11vnc"):
            sock, proc = browser_screen.open_stream(found)
            with sock:
                sock.settimeout(20)
                assert sock.recv(12).startswith(b"RFB 003")
            assert proc.wait(20) is not None
            assert xvfb.poll() is None, "the viewer's end must not take the X server with it"
    finally:
        for proc in (client, xvfb):
            if proc is not None:
                proc.kill()
                proc.wait()


@pytest.mark.parametrize("url", ["", "http://192.168.1.9:9222", "wss://cloud.example/devtools", "http://127.0.0.1:bad"])
def test_a_browser_elsewhere_has_no_screen_here(monkeypatch, url):
    _attach(monkeypatch, url)
    monkeypatch.setattr(browser_screen, "_probe", lambda port: pytest.fail("probed a remote browser"))
    assert browser_screen.resolve() is None


def test_a_browser_on_a_physical_display_is_never_shown():
    line = 'u_str ESTAB 0 0 {} {} * {} users:(("{}",pid={},fd=3))'
    chrome = line.format("*", 10, 11, "chrome", 500)
    assert browser_screen._display_of(500, [chrome, line.format("@/tmp/.X11-unix/X0", 11, 10, "Xorg", 1)]) is None
    assert browser_screen._display_of(500, [chrome, line.format("@/tmp/.X11-unix/X9", 11, 10, "Xvfb", 2)]) == ("9", 2)


def test_the_agents_browser_is_offered_first_and_only_when_it_is_elsewhere(monkeypatch):
    _on_screen(monkeypatch)
    assert [row["id"] for row in browser_screen.screens(True, ":20")] == ["browser", "desktop"]
    _on_screen(monkeypatch, ":20")
    browser_screen._cache.clear()
    assert [row["id"] for row in browser_screen.screens(True, ":20")] == ["desktop"]
    assert browser_screen.viewable(), "still one the human can take over"


def test_control_fences_and_drives_only_the_screen_it_was_taken_on(monkeypatch):
    from browser.session import run_fenced
    _on_screen(monkeypatch)
    attached = {"features": {"cdp_override": True}}
    local = {"features": {"local": True}}
    lease.acquire("me", screen="browser")
    assert lease.viewer_may_send_input("me", screen="browser") and not lease.viewer_may_send_input("me")
    assert run_fenced(attached, lambda: {"ran": True}).get("code") == "human_has_control"
    lease.acquire("me", screen="desktop")
    assert lease.viewer_may_send_input("me") and not lease.viewer_may_send_input("me", screen="browser")
    assert run_fenced(attached, lambda: {"ran": True}) == {"ran": True}
    assert run_fenced(local, lambda: {"ran": True}).get("code") == "human_has_control"


def test_observe_opens_the_agents_browser_on_this_chats_tab(monkeypatch):
    from hermes_cli.dashboard_auth import ws_tickets
    from tui_gateway import server
    _on_screen(monkeypatch)
    monkeypatch.setattr(browser_screen, "missing_binary", lambda: None)
    monkeypatch.setattr(runtime, "rfb_socket_path", lambda: None)
    monkeypatch.setattr(runtime, "sandbox_screen_running", lambda: False)
    monkeypatch.setitem(server._sessions, "live-1", {"session_key": "chat-1"})
    fronted = []
    monkeypatch.setattr(browser_screen, "show_tab", lambda screen, task: fronted.append(task))

    def observe(**params):
        return server.handle_request({"jsonrpc": "2.0", "id": 1, "method": "display.observe", "params": params})

    result = observe(session_id="live-1")["result"]
    assert result["screen"] == "browser" and fronted == ["chat-1"]
    assert ws_tickets.consume_ticket(result["ticket"])["screen"] == "browser"
    lease.acquire("someone", screen="browser")
    observe(session_id="live-1")
    assert fronted == ["chat-1"], "a tab was switched under the person in control"
    assert "error" in observe(screen="desktop"), "a stopped desktop is not silently replaced"


def test_the_viewer_fronts_the_chats_own_tab_then_the_latest(monkeypatch):
    import requests
    screen = _on_screen(monkeypatch)
    asked = []

    class Ok:
        ok = True

    monkeypatch.setattr(requests, "get", lambda url, **kw: asked.append(url.rsplit("/", 1)[1]) or Ok())
    assert not browser_screen.show_tab(screen, "chat-1")
    browser_screen.remember_tab("chat-1", "AAA")
    browser_screen.remember_tab("chat-2", "BBB")
    assert browser_screen.show_tab(screen, "chat-1") and browser_screen.show_tab(screen, "chat-3")
    assert asked == ["AAA", "BBB"]


def test_a_browser_without_a_window_is_said_to_be_closed_and_can_be_given_one(monkeypatch):
    from websockets.sync.server import serve
    from tui_gateway import server
    targets = [{"type": "service_worker"}]
    opened = []

    def cdp(ws):
        asked = json.loads(ws.recv())
        opened.append((asked["method"], asked["params"]))
        targets.append({"type": "page"})
        ws.send(json.dumps({"id": asked["id"], "result": {"targetId": "AAA"}}))

    class Reply:
        def __init__(self, body):
            self.json = lambda: body

    def call(method):
        return server.handle_request({"jsonrpc": "2.0", "id": 1, "method": method, "params": {}})["result"]["screens"]

    with serve(cdp, "127.0.0.1", 0) as chrome:
        threading.Thread(target=chrome.serve_forever, daemon=True).start()
        port = chrome.socket.getsockname()[1]
        _on_screen(monkeypatch, port=port)
        monkeypatch.setattr(browser_screen.requests, "get", lambda url, **kw: Reply(
            targets if url.endswith("/json/list") else {"webSocketDebuggerUrl": f"ws://127.0.0.1:{port}/"}))
        assert [row["open"] for row in call("display.status")] == [False]
        assert [row["open"] for row in call("display.openBrowser")] == [True]
        call("display.openBrowser")
    assert opened == [("Target.createTarget", {"url": "chrome://newtab/", "newWindow": True,
                                               "left": 0, "top": 0, "width": 1920, "height": 1080})]
