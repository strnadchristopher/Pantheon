"""Oracle overview journey (`PARITY_ORACLE_OVERVIEW_ONLY=1`), synthetic only.

Real XTest pointer and keys against the synthetic `home-overview-v1` fixture: Oracle opens as
its conversation with the overview pane on the right; Needs you lists a project's waiting
threads (the project named quietly) and Oracle's own thread that asked; Working shows Oracle's
loose thread with its latest step and the project with threads running; Projects lists every
project with count chips. A card opens its thread in the pane and Back (or Escape) returns to
the overview; `overview_changed` re-reads it at once; the pane hides to a dot while something
needs the person; the divider resizes and resets; the sidebar's sash resizes with no chat
tiled; a project note in the conversation and a
project row open the project view, whose conversation labels Oracle's message as Oracle's; a
failed refresh keeps the last answer; the empty overview says so calmly; and the narrow window
slides the pane over the conversation.
"""
import json
import subprocess
import time

from frame_capture import CaptureError
from parity_driver import Unavailable, apply_rect, require

HOME = "fixture-shared-home"
PROJECT = "Gimme"
MANAGER = "pm-p_gimme"
ICONS = "Choose the icon set"
VENUE = "Book the offsite venue"
NEWSLETTER = "Draft the March newsletter"
STEP = "web search · community highlights"
NEXT_STEP = "edit file · newsletter/march.md"
NOTE = "oracle-card/pm-p_gimme/3"  # the fourth seeded row
HANDOFF = "Keep the release to Friday. Anything that slips moves to the next one."


def oracle(frame):
    return frame["state"]["oracle"]


def board(frame):
    return frame["state"]["board"]


def rect(frame, name):
    return apply_rect(frame["anchors"][name])


def need(frame, title):
    return next((item for item in oracle(frame)["needs"] if item.get("title") == title), None)


def work(frame, title):
    return next((item for item in oracle(frame)["working"]
                 if item.get("title") == title or item.get("name") == title), None)


def project(frame, name):
    return next((item for item in oracle(frame)["projects"] if item["name"] == name), None)


def rest_pointer(window):
    """Park the pointer on the conversation's empty margin, so no tooltip or hover is in the shot."""
    frame = window.read()
    left, top, _, _ = rect(frame, "oracle-stage")
    window.ids.move_in_client(window.window, round(left + 6), round(top + 60))


def shot(window, out, name, settle=0.35):
    rest_pointer(window)
    time.sleep(settle)
    window.png(out / f"{name}.png")
    (out / f"{name}.json").write_text(json.dumps(window.read()), encoding="utf-8")


def overview_shown(frame):
    state = oracle(frame)
    return (state["view"] and state["loaded"] and state["paneProgress"] == 1 and state["thread"] is None
            and state["threadProgress"] == 0 and "oracle-pane" in frame["anchors"]
            and "oracle-stage" in frame["anchors"] and "oracle-thread" not in frame["anchors"])


def thread_open(frame, session):
    state = oracle(frame)
    return ((state["thread"] or {}).get("session") == session and state["threadProgress"] == 1
            and "oracle-thread" in frame["anchors"] and frame["state"]["session"] == session)


def back_on_oracle(frame):
    return overview_shown(frame) and frame["state"]["session"] == HOME and frame["state"]["home"]


def open_oracle(window, out):
    window.resize("wide")
    window.state(boot="ready", overlay=None)
    frame = window.wait(lambda f: overview_shown(f) and f["state"]["home"] and f["state"]["session"] == HOME,
                        "Oracle did not open with its overview beside it")
    state = oracle(frame)
    require(state["supported"] and state["beside"] and state["paneOpen"], f"the overview is not beside Oracle: {state}")
    stage, pane = rect(frame, "oracle-stage"), rect(frame, "oracle-pane")
    require(stage[2] <= pane[0] + 1, f"the conversation is not left of the overview: {stage} {pane}")
    require(abs((pane[2] - pane[0]) - state["paneWidth"]) <= 2, "the pane is not the width the split gives it")
    require("oracle-pane-toggle" in frame["anchors"] and "oracle-pane-dot" not in frame["anchors"],
            "the open pane's toggle is missing or carries a dot")
    # Needs you: the project's waiting threads, named quietly, and Oracle's own thread that asked.
    icons = need(frame, ICONS)
    require(icons and icons["project"] == PROJECT and icons["detail"] == "Which icon set should ship?"
            and icons["session"] == "board-icons", f"the project's waiting thread is not a card: {icons}")
    venue = need(frame, VENUE)
    require(venue and venue["project"] is None and "harbour hall" in venue["detail"],
            f"Oracle's own waiting thread is not a card: {venue}")
    for name in (f"oracle-need:{ICONS}", f"oracle-need-detail:{ICONS}", f"oracle-need:{VENUE}",
                 "oracle-section:needs", "oracle-section:working", "oracle-section:projects"):
        require(name in frame["anchors"], f"{name} did not paint")
    require(state["attention"] == 3, f"attention counts every wait: {state['attention']}")
    # Working: Oracle's loose thread with its step, and the project with threads running.
    letter = work(frame, NEWSLETTER)
    require(letter and letter["step"] == STEP, f"the loose thread does not show its step: {letter}")
    gimme = work(frame, PROJECT)
    require(gimme and gimme["running"] == 2, f"the running project is not in Working: {gimme}")
    require(f"oracle-working-step:{NEWSLETTER}" in frame["anchors"]
            and f"oracle-working-project:{PROJECT}" in frame["anchors"], "Working did not paint")
    # Projects: every project, what needs the person first, with its counts as chips.
    names = [item["name"] for item in state["projects"]]
    require(names[0] == PROJECT and "Finances" in names, f"project order: {names}")
    chips = dict((chip, count) for chip, count in project(frame, PROJECT)["chips"])
    require(chips == {"needs_you": 2, "running": 2, "pr_open": 1, "todo": 2}, f"Gimme's chips: {chips}")
    require(project(frame, "Finances")["chips"] == [], "a quiet project shows counts")
    require(f"oracle-chip:{PROJECT}:needs_you" in frame["anchors"] and "oracle-project:Finances" in frame["anchors"],
            "the project rows did not paint")
    # With room to spare, each chip says what it counts, and the row stays inside the pane.
    for chip in chips:
        require(f"oracle-chip-label:{PROJECT}:{chip}" in frame["anchors"], f"Gimme's {chip} chip has no label")
    require(rect(frame, f"oracle-chip:{PROJECT}:todo")[2] <= pane[2], "Gimme's chips spill out of the pane")
    shot(window, out, "oracle-default")


def check_note(window, out):
    from shared_home_acceptance import reveal_in_transcript
    reveal_in_transcript(window, NOTE)
    frame = window.read()
    require(frame["anchors"][NOTE]["text"]["status"] == "Needs you", "the project note does not say it needs you")
    note, stage = rect(frame, NOTE), rect(frame, "oracle-stage")
    require(note[2] <= stage[2] + 1, "the project note spills out of the conversation")
    shot(window, out, "oracle-project-note")


def check_refresh(window, log):
    seen = oracle(window.read())["reads"]
    log.with_name("oracle-overview-change").touch()
    window.wait(lambda f: oracle(f)["reads"] > seen and (work(f, NEWSLETTER) or {}).get("step") == NEXT_STEP
                and f"oracle-working-step:{NEWSLETTER}" in f["anchors"],
                "overview_changed did not re-read the overview")


def check_threads(window, out):
    frame = window.read()
    before = rect(frame, "oracle-section:projects")
    window.click(f"oracle-need:{ICONS}")
    frame = window.wait(lambda f: thread_open(f, "board-icons"), "a needs-you card did not open its thread in the pane")
    for name in ("oracle-thread-back", "oracle-thread-title", "oracle-thread-context", "oracle-thread-status"):
        require(name in frame["anchors"], f"the thread header has no {name}")
    require(oracle(frame)["thread"]["context"] == PROJECT, "the thread does not say which project it is from")
    thread, stage = rect(frame, "oracle-thread"), rect(frame, "oracle-stage")
    require(thread[0] >= stage[2] - 1, "the thread did not open in the pane")
    require(oracle(frame)["stageKey"] == oracle(frame)["homeKey"], "Oracle left the stage")
    shot(window, out, "oracle-thread-open")
    window.click("oracle-thread-back")
    frame = window.wait(back_on_oracle, "Back did not return to the overview with the keys on Oracle")
    require(rect(frame, "oracle-section:projects") == before, "the overview did not come back where it was")

    # Oracle's own thread at work opens the same way; Escape goes back.
    window.click(f"oracle-working:{NEWSLETTER}")
    frame = window.wait(lambda f: thread_open(f, "oracle-newsletter"), "a working thread did not open in the pane")
    require(oracle(frame)["thread"]["context"] == "Oracle", "Oracle's own thread is not marked as Oracle's")
    window.ids.key("Escape")
    window.wait(back_on_oracle, "Escape did not return to the overview")


def check_pane(window, out):
    window.click("oracle-pane-toggle")
    frame = window.wait(lambda f: not oracle(f)["paneOpen"] and oracle(f)["paneProgress"] == 0
                        and "oracle-pane" not in f["anchors"] and "oracle-pane-dot" in f["anchors"],
                        "hiding the overview did not leave a dot for what needs you")
    require(oracle(frame)["dot"], "the probe reports no dot")
    shot(window, out, "oracle-pane-hidden-dot")
    window.click("oracle-pane-toggle")
    frame = window.wait(lambda f: oracle(f)["paneOpen"] and oracle(f)["paneProgress"] == 1
                        and "oracle-pane" in f["anchors"] and "oracle-pane-dot" not in f["anchors"],
                        "the overview did not come back")
    # The divider resizes the split both ways, keeps both minimums; a double-click resets it.
    from project_manager_acceptance import check_divider
    check_divider(window, "oracle-divider", "oracle-stage", "oracle-pane", oracle,
                  log=out / "oracle-divider.json")


def check_sidebar_sash(window):
    """With Oracle the only chat open there are no tiles to arrange: the sidebar's sash still
    resizes it both ways, and Ctrl+Alt+Arrow has nowhere to go."""
    from project_manager_acceptance import drag_divider
    chats = [tile["sid"] for tile in window.read()["state"]["pantheon"]["tiles"] if tile["sid"] not in (None, HOME)]
    require(not chats, f"chats are open beside Oracle, so this proves nothing: {chats}")

    def shown(frame):
        left, _, right, _ = rect(frame, "sidebar")
        return right - left

    # The width stops at 280 and 380, so each way is measured from where it began.
    start = shown(window.read())
    drag_divider(window, "sidebar-sash", 60)
    wide = shown(window.wait(lambda f: shown(f) >= start + 30 and not f["state"].get("motion", {}).get("panes"),
                             "the sash did not widen the sidebar"))
    drag_divider(window, "sidebar-sash", -60)
    window.wait(lambda f: shown(f) <= wide - 50 and back_on_oracle(f), "the sash did not narrow the sidebar")
    for arrow in ("Right", "Down"):
        window.ids.key(arrow, "Control_L", "Alt_L")
    time.sleep(0.2)
    window.wait(back_on_oracle, "Ctrl+Alt+Arrow left Oracle")


def check_projects(window, out):
    """A project row opens the project view; Oracle's message there is labelled as Oracle's;
    Escape comes back to Oracle. The project note opens the same view."""
    window.click(f"oracle-project:{PROJECT}")
    window.wait(lambda f: board(f)["open"] and board(f)["settled"] and board(f)["project"] == "p_gimme"
                        and board(f)["manager"]["session"] == MANAGER and "pm-stage" in f["anchors"],
                        "the project row did not open the project view")
    handoff = window.wait(lambda f: any(name.startswith("oracle-handoff/") for name in f["anchors"]),
                          "Oracle's message to the Project Manager is not labelled")
    label = next(anchor for name, anchor in handoff["anchors"].items() if name.startswith("oracle-handoff/"))
    require(label["text"] == {"text": HANDOFF}, f"the handoff kept its preface: {label['text']}")
    window.png(out / "oracle-handoff.png")
    window.ids.key("Escape")
    window.wait(lambda f: not board(f)["open"] and board(f)["progress"] == 0 and back_on_oracle(f),
                "closing the project view did not return to Oracle")

    from shared_home_acceptance import reveal_in_transcript
    reveal_in_transcript(window, NOTE)
    window.click(NOTE, from_edge=(30, 14))
    window.wait(lambda f: board(f)["open"] and board(f)["project"] == "p_gimme" and "pm-stage" in f["anchors"],
                "the project note did not open its project")
    window.ids.key("Escape")
    window.wait(lambda f: not board(f)["open"] and back_on_oracle(f), "Escape did not return to Oracle")


def check_states(window, out, log):
    """A failed refresh keeps the last answer and offers Try again; an empty overview is calm."""
    log.with_name("oracle-overview-fail").touch()
    log.with_name("oracle-overview-change").touch()
    window.wait(lambda f: oracle(f)["error"] and oracle(f)["loaded"] and "oracle-refresh-failed" in f["anchors"]
                and f"oracle-need:{ICONS}" in f["anchors"], "a failed refresh did not keep the overview and say so")
    window.click("oracle-refresh-retry")
    window.wait(lambda f: not oracle(f)["error"] and "oracle-refresh-failed" not in f["anchors"],
                "Try again did not read the overview")

    empty = log.with_name("oracle-overview-empty")
    empty.touch()
    log.with_name("oracle-overview-change").touch()
    try:
        frame = window.wait(lambda f: oracle(f)["needs"] == [] and oracle(f)["projects"] == []
                            and "oracle-needs-calm" in f["anchors"] and "oracle-projects-calm" in f["anchors"]
                            and "oracle-section:working" not in f["anchors"], "the empty overview is not calm")
        require(oracle(frame)["attention"] == 0, "an empty overview still counts waits")
        shot(window, out, "oracle-empty")
        window.click("oracle-pane-toggle")
        window.wait(lambda f: oracle(f)["paneProgress"] == 0 and "oracle-pane-dot" not in f["anchors"],
                    "a hidden pane with nothing waiting carries a dot")
        window.click("oracle-pane-toggle")
        window.wait(lambda f: oracle(f)["paneProgress"] == 1, "the overview did not come back")
    finally:
        empty.unlink(missing_ok=True)
    log.with_name("oracle-overview-change").touch()
    window.wait(lambda f: need(f, ICONS) is not None, "the overview did not come back after the empty state")


def check_narrow(window, out):
    window.resize("narrow")
    frame = window.wait(lambda f: oracle(f)["view"] and oracle(f)["width"] > 0 and "oracle-stage" in f["anchors"]
                        and (oracle(f)["beside"] or oracle(f)["paneProgress"] == 0),
                        "the narrow view did not keep the conversation")
    if oracle(frame)["beside"]:
        # A narrow window with room to share keeps the pane beside the conversation.
        shot(window, out, "oracle-narrow")
    else:
        window.wait(lambda f: "oracle-pane-dot" in f["anchors"], "the narrow conversation has no dot")
        shot(window, out, "oracle-narrow")
        window.click("oracle-pane-toggle")
        frame = window.wait(lambda f: oracle(f)["paneProgress"] == 1 and "oracle-pane" in f["anchors"],
                            "the overview did not slide over the narrow conversation")
        pane = rect(frame, "oracle-pane")
        require(abs((pane[2] - pane[0]) - oracle(frame)["width"]) <= 2, "the narrow overview does not cover the view")
        window.png(out / "oracle-narrow-pane.png")
        window.click(f"oracle-need:{ICONS}")
        window.wait(lambda f: thread_open(f, "board-icons"), "a card did not open in the narrow pane")
        window.click("oracle-thread-back")
        window.wait(lambda f: oracle(f)["thread"] is None and oracle(f)["threadProgress"] == 0,
                    "Back did not return to the narrow overview")
        window.click("oracle-pane-toggle")
        window.wait(lambda f: oracle(f)["paneProgress"] == 0, "the narrow overview did not slide away")
    window.resize("wide")
    window.wait(lambda f: oracle(f)["beside"] and oracle(f)["paneProgress"] == 1, "the wide split did not return")


class Diagnosed:
    """A failed wait leaves the frame it stopped on: a screenshot and what Oracle reported."""

    def __init__(self, window, out):
        self.window, self.out = window, out
        self.inner = window.wait

    def __call__(self, condition, reason):
        try:
            return self.inner(condition, reason)
        except Unavailable:
            frame = self.window.read() or {}
            state = frame.get("state") or {}
            print("oracle-overview: last oracle state:", json.dumps(state.get("oracle")), flush=True)
            print("oracle-overview: session", state.get("session"), "home", state.get("home"),
                  "anchors", sorted(name for name in (frame.get("anchors") or {}) if "oracle" in name
                                    or name.startswith("pm-")), flush=True)
            try:
                self.window.png(self.out / "oracle-failed.png")
                (self.out / "oracle-failed.json").write_text(json.dumps(frame), encoding="utf-8")
            except (CaptureError, Unavailable, OSError, subprocess.SubprocessError) as error:
                # The original failure is what matters; a capture that fails only says so.
                print("oracle-overview: no failure capture:", error, flush=True)
            raise


def journey(window, out, log):
    window.wait = Diagnosed(window, out)
    open_oracle(window, out)
    check_note(window, out)
    check_refresh(window, log)
    check_threads(window, out)
    check_pane(window, out)
    check_sidebar_sash(window)
    check_projects(window, out)
    check_states(window, out, log)
    check_narrow(window, out)
    window.png(out / "shell-quota-refreshed.png")
    print("Oracle overview journey passed", flush=True)
