"""Quiet notifications journey (`PARITY_NOTIFICATIONS_ONLY=1`), synthetic only.

Real pointer, real X11 focus and a real D-Bus notification service (`notification_service.py`) against
`notifications_fixture.py`. Focused: a toast at the bottom right and nothing in the system. Not focused: a
system notification and no toast. Both: one id shows once, Yes reaches exactly its notification, an answer
that came too late says so, a clear from elsewhere removes it, and a finished turn shows nothing.
"""
import json
import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import Path

from parity_driver import apply_rect, eventually, require
from shell_acceptance import set_appearance
from slow_answers import hold, release

CHAT = "notice-chat"
YES_NO = [{"id": "yes", "label": "Yes"}, {"id": "no", "label": "No"}]


def note(nid, kind="needs_you", body="Merge PR #131 into beta?", answers=True, session="another-chat"):
    lead = "Needs You" if kind == "needs_you" else "Done"
    return {"id": nid, "kind": kind, "session_id": session, "routine_id": None, "session_name": "Usage hold",
            "title": f"{lead}: Usage hold", "body": body, "answers": YES_NO if answers else [],
            "created_at": time.time(), "state": "open", "cleared_reason": None}


class Scene:
    def __init__(self, window, out, log):
        self.window, self.out, self.log = window, out, log
        self.folder = Path(log).with_name("notice-service")
        self.folder.mkdir()
        self.other = None

    @contextmanager
    def service(self):
        """The person's notification service, on this run's private session bus."""
        running = subprocess.Popen([sys.executable, str(Path(__file__).with_name("notification_service.py")),
                                    str(self.folder)])
        try:
            eventually((self.folder / "shown.json").exists, bool, "the notification service did not start")
            yield
        finally:
            running.terminate()
            running.wait(timeout=5)

    def send(self, *steps):
        path = self.log.with_name("notice-steps.json")
        pending = path.with_suffix(".writing")
        pending.write_text(json.dumps(steps), encoding="utf-8")
        pending.replace(path)
        eventually(path.exists, lambda there: not there, "the fixture did not send the step")

    def calls(self, method):
        path = self.log.with_name("notice-calls.json")
        try:
            said = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            return []
        return [call for call in said if call["method"] == f"notifications.{method}"]

    def answered(self, nid):
        return [call for call in self.calls("answer") if call["id"] == nid]

    def cleared(self, nid, reason):
        return any(nid in call["ids"] and call["reason"] == reason for call in self.calls("clear"))

    def system(self):
        return json.loads((self.folder / "shown.json").read_text(encoding="utf-8"))

    def press(self, number, **what):
        pending = self.folder / "press.writing"
        pending.write_text(json.dumps({"number": number, **what}), encoding="utf-8")
        pending.replace(self.folder / "press.json")

    def shows(self, toasts, system, reason):
        return self.window.wait(lambda f: [n["id"] for n in f["state"]["notices"]["toasts"]] == toasts
                                and [n["id"] for n in f["state"]["notices"]["system"]] == system, reason)

    def stays(self, toasts, system, reason, seconds=1.0):
        time.sleep(seconds)
        self.shows(toasts, system, reason)

    def focus(self, wanted):
        ids, lib = self.window.ids, self.window.ids.lib
        if self.other is None:  # another app's window, in the corner
            self.other = lib.XCreateSimpleWindow(ids.display, lib.XDefaultRootWindow(ids.display), 0, 0, 20, 20, 0, 0, 0)
            lib.XMapRaised.argtypes = lib.XRaiseWindow.argtypes
            lib.XMapRaised(ids.display, self.other)
            lib.XSync(ids.display, 0)
            time.sleep(0.5)
        if wanted:
            lib.XDestroyWindow(ids.display, self.other)
            self.other = None
            lib.XRaiseWindow(ids.display, self.window.window)
        lib.XSetInputFocus(ids.display, self.window.window if wanted else self.other, 2, 0)
        lib.XSync(ids.display, 0)
        self.window.wait(lambda f: f["state"]["notices"]["focused"] is wanted, f"the window did not learn focus={wanted}")

    def shot(self, name):
        self.window.ids.move_in_client(self.window.window, 4, 4)
        time.sleep(0.3)
        self.window.png(self.out / f"notices-{name}.png")


def focused(scene):
    window = scene.window
    scene.send({"open": note("n1")})
    frame = scene.shows(["n1"], [], "a focused window did not show a toast")
    left, top, right, bottom = apply_rect(window.wait(lambda f: "notice/n1" in f["anchors"], "no toast painted")
                                          ["anchors"]["notice/n1"])
    width, height = frame["viewport"]
    require(0 < width - right <= 24 and 0 < height - bottom <= 64 and left > width / 2 and top > height / 2,
            f"the toast is not at the bottom right: {(left, top, right, bottom)}")
    scene.shot("toast-dark")
    scene.send({"replay": "n1"})
    scene.stays(["n1"], [], "a replayed event showed again")
    window.click("draft")
    window.state(draftFocused=True)
    window.click("notice-yes/n1")
    scene.shows([], [], "the answered toast stayed")
    require([call["answer"] for call in scene.answered("n1")] == ["yes"], "Yes did not reach its notification once")
    window.state(draftFocused=True)  # a toast never takes the keyboard from what he is typing

    scene.send({"open": note("n2")}, {"ended": "n2", "outcome": "already_answered"})
    window.click("notice-no/n2")
    window.wait(lambda f: [(n["body"], n["answers"]) for n in f["state"]["notices"]["toasts"]]
                == [("Already answered on another device. Nothing was done.", 0)], "a late answer did not say so")
    scene.shot("toast-late")
    window.click("notice-close/n2")
    scene.shows([], [], "the closed toast stayed")

    scene.send({"open": note("n3")})
    scene.shows(["n3"], [], "no toast for the third")
    scene.send({"clear": "n3"})
    scene.shows([], [], "answering on another device left the toast here")

    scene.send({"busy": 1}, {"open": note("n4")})
    window.click("notice-yes/n4")
    scene.shows([], [], "an answer to a busy gateway was not sent again")
    taps = [call["request_id"] for call in scene.answered("n4")]
    require(len(taps) == 2 and taps[0] == taps[1], f"the retry was not the same tap: {taps}")

    hold(Path(scene.log))
    scene.send({"open": note("n6")})
    window.click("notice-yes/n6")
    window.wait(lambda f: f["state"]["notices"]["showing"] == [] and f["state"]["notices"]["sending"] == 1
                and "notice/n6" not in f["anchors"], "the answered toast waited for the gateway")
    release(Path(scene.log))
    scene.shows([], [], "the slow answer did not land")

    scene.send({"open": note("n5", answers=False, body="Pick a name for the release.")})
    scene.shows(["n5"], [], "no toast for the fifth")
    window.click("notice-close/n5")
    scene.shows([], [], "the dismissed toast stayed")
    eventually(lambda: scene.cleared("n5", "dismissed"), bool, "closing the toast was not told to the gateway")
    require(not scene.answered("n5"), "closing a toast answered it")

    before = len(window.read()["state"]["messages"])
    window.click("draft")
    window.ids.type_ascii("say when you are finished")
    window.state(draft="say when you are finished")
    window.ids.key("Return")
    window.wait(lambda f: len(f["state"]["messages"]) >= before + 2 and not f["state"]["running"],
                "the turn did not finish")
    scene.stays([], [], "a finished turn notified")
    require(not scene.system()["notified"], "a focused window used the system's notifications")


def unfocused(scene):
    window = scene.window
    scene.focus(False)
    scene.send({"open": note("s1", body="Merge <b>PR</b> #131 & ship?")})
    scene.shows([], ["s1"], "an unfocused window did not use the system's notifications")
    shown = eventually(lambda: scene.system()["notified"], bool, "the notification service heard nothing")
    require(shown == [{"number": 1, "title": "Needs You: Usage hold", "body": "Merge &lt;b&gt;PR&lt;/b&gt; #131 &amp; ship?",
                       "actions": ["default", "Open", "choice:yes", "Yes", "choice:no", "No"]}],
            f"the system notification is wrong: {shown}")
    scene.send({"replay": "s1"})
    scene.stays([], ["s1"], "a replay changed the system notification")
    require(len(scene.system()["notified"]) == 1, "a replayed event alerted twice")
    scene.press(1, action="choice:yes")
    scene.shows([], [], "the answered system notification stayed")
    require([call["answer"] for call in scene.answered("s1")] == ["yes"], "the system's Yes did not reach its notification")
    require(not scene.cleared("s1", "dismissed"), "pressing Yes also dismissed it")

    scene.send({"open": note("s2")})
    scene.shows([], ["s2"], "no second system notification")
    scene.send({"clear": "s2"})
    scene.shows([], [], "a clear from elsewhere left it here")
    eventually(lambda: 2 in scene.system()["closed"], bool, "the system notification was not withdrawn")

    scene.send({"open": note("s3")}, {"ended": "s3", "outcome": "expired"})
    eventually(lambda: len(scene.system()["notified"]), lambda n: n == 3, "no third system notification")
    scene.press(3, action="choice:no")
    said = eventually(lambda: scene.system()["notified"][3:], bool, "an expired answer did not say so")
    require(said[0]["body"] == "That question is no longer waiting. Nothing was done."
            and said[0]["actions"] == ["default", "Open"], f"the expired answer reads wrong: {said}")
    scene.press(said[0]["number"], close=2)
    scene.shows([], [], "the dismissed explanation stayed")

    before = len(scene.system()["notified"])
    scene.send({"event": "routines.needs_you", "payload": {"routine_id": "morning", "name": "Morning briefing",
                                                           "reason": "Needs review.", "needs_you_count": 1}},
               {"event": "home.attention.changed", "payload": {"profile_id": "synthetic-profile", "at": time.time()}})
    scene.stays([], [], "an event that is not a notification notified")
    require(len(scene.system()["notified"]) == before, "an event that is not a notification reached the system")

    scene.send({"open": note("s4", kind="done", body="The usage hold is live.", answers=False, session=CHAT)})
    shown = eventually(lambda: scene.system()["notified"][before:], bool, "Done was not shown")
    require(shown[0]["title"] == "Done: Usage hold", f"Done reads wrong: {shown}")
    scene.press(shown[0]["number"], action="default")
    window.wait(lambda f: any("The usage hold is ready." in text for _, text in f["state"]["messages"]),
                "clicking the notification did not open its chat")
    eventually(lambda: scene.cleared("s4", "opened"), bool, "opening it was not told to the gateway")
    scene.focus(True)


def on_screen(scene):
    before = len(scene.system()["notified"])
    scene.send({"open": note("v1", session=CHAT)})
    eventually(lambda: scene.cleared("v1", "opened"), bool, "a chat already on screen was not cleared as opened")
    scene.stays([], [], "a chat already on screen notified")
    require(len(scene.system()["notified"]) == before, "a chat already on screen reached the system")
    set_appearance(scene.window, "Light", False)
    scene.send({"open": note("v2")}, {"open": note("v3", kind="done", body="The export button is in beta.", answers=False)})
    scene.shows(["v2", "v3"], [], "two toasts did not stack")
    scene.shot("toast-light")


def journey(window, out, log):
    scene = Scene(window, out, Path(log))
    try:
        with scene.service():
            focused(scene)
            unfocused(scene)
            on_screen(scene)
    except Exception:
        (out / "notices-failure.json").write_text(json.dumps(window.read()), encoding="utf-8")
        window.png(out / "notices-failure.png")
        raise
