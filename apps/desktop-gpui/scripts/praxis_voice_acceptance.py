"""Real XTest input against the desktop fixture, under the Gamescope shell runner."""
import json

from editor_acceptance import draft, editor_state
from parity_driver import apply_rect, eventually, require


def anchors(window, *names):
    return window.wait(lambda frame: all(name in frame["anchors"] for name in names),
                       f"missing fixture controls {names}")["anchors"]


def events(path):
    return [json.loads(line) for line in path.read_text(encoding="utf-8-sig").splitlines()
            if line.strip()] if path.exists() else []


def wait_event(log, kind, **fields):
    return eventually(
        lambda: next((row for row in reversed(events(log)) if row["kind"] == kind
                      and all(row.get(key) == value for key, value in fields.items())), None),
        bool, f"voice fixture did not record {kind} {fields}",
    )


def wrapped_up(window):
    text = ("Words of noticeably different lengths wrap before the last character. " * 11).strip()
    draft(window, text)
    window.ids.key("End", "Control_L")
    window.wait(lambda f: f["anchors"]["editor-state/draft"]["text"]["caret"] == len(text),
                "editor did not reach the final wrapped row")
    rows = len(window.read()["anchors"]["draft"]["text"]["lineRects"])
    require(rows >= 4, f"fixture draft only wrapped to {rows} rows")
    prior = len(text)
    for _ in range(rows + 1):
        if prior == 0:
            break
        frame = editor_state(window)["frame"]
        window.ids.key("Up")
        window.wait(lambda f: f["anchors"]["editor-state/draft"]["text"]["frame"] > frame,
                    "Up did not repaint the wrapped draft")
        current = editor_state(window)["caret"]
        require(current < prior, f"Up stalled on a soft wrap at {prior}")
        prior = current
    require(prior == 0, "Up did not reach the first wrapped row and then the start")


def praxis(window, out, log):
    draft(window, "fixture activity")
    window.png(out / "praxis-send-ready.png")
    window.click("send")
    expanded = anchors(window, "praxis-dock", "praxis-dock-toggle", "composer-input-surface",
                       "praxis-progress-estimate")
    left, top, right, bottom = apply_rect(expanded["praxis-dock"])
    editor_left, editor_top, editor_right, _ = apply_rect(expanded["composer-input-surface"])
    require(abs(bottom - editor_top) <= 2 and abs(left - editor_left) <= 2
            and abs(right - editor_right) <= 2, "expanded Praxis is detached from the composer")
    summaries = [item["text"]["summary"] for key, item in expanded.items() if key.startswith("praxis-line/")]
    require(summaries and any("building the project" in line.casefold() for line in summaries)
            and not any("cargo check" in line for line in summaries), "raw tool command leaked into transcript summary")
    window.png(out / "praxis-expanded.png")
    window.click("praxis-dock-toggle")
    thin = anchors(window, "praxis-dock-thin", "praxis-progress", "praxis-progress-estimate")
    _, thin_top, _, thin_bottom = apply_rect(thin["praxis-dock-thin"])
    require(thin_bottom - thin_top < bottom - top, "collapsed Praxis did not shrink")
    track_left, track_top, track_right, _ = apply_rect(thin["praxis-progress"])
    estimate_left, estimate_top, estimate_right, _ = apply_rect(thin["praxis-progress-estimate"])
    require(abs(thin_bottom - track_top) <= 2 and estimate_top == track_top
            and estimate_left == track_left and estimate_right < track_right,
            "live estimate does not occupy part of the composer's top border")
    window.png(out / "praxis-collapsed.png")
    window.click("praxis-dock-toggle")
    window.wait(lambda f: "praxis-dock" in f["anchors"] and "praxis-dock-thin" not in f["anchors"],
                "Praxis did not expand again")
    log.with_name("activity-stage").write_text("finished", encoding="utf-8")
    window.ids.key("Escape")
    window.wait(lambda f: not f["state"]["running"] and "praxis-dock" not in f["anchors"],
                "finished Praxis remained docked")
    log.with_name("activity-stage").unlink()


def voice(window, out, log):
    window.click("noah-home")
    window.state(home=True)
    log = log.with_name("voice-events.jsonl")
    mic = window.observe.parent / "voice-mic.fixture"
    active = mic.with_suffix(".active")
    mic.write_text("quiet", encoding="utf-8")
    window.click("voice-toggle")
    anchors(window, "voice-confirm", "voice-cancel")
    require(not active.exists() and not events(log), "voice opened before consent")
    window.click("voice-cancel")
    window.wait(lambda f: "voice-confirm" not in f["anchors"], "voice consent did not dismiss")
    require(not active.exists() and not events(log), "cancel opened the microphone or gateway")
    draft(window, "Unsaved typed draft")
    window.click("voice-toggle")
    window.click("voice-confirm")
    anchors(window, "voice-speaking", "voice-mute", "voice-end")
    opened = wait_event(log, "open")
    wait_event(log, "pcm", stream=opened["stream"])
    require(active.exists(), "fixture microphone did not start")
    mic.write_text("speak", encoding="utf-8")
    resumed = wait_event(log, "barge_in", previous=opened["stream"], session=opened["session"])
    stream = resumed["stream"]
    require(stream != opened["stream"] and active.exists(), "barge-in did not preserve capture across the response boundary")
    wait_event(log, "partial", stream=stream, task="approval")
    mic.write_text("quiet", encoding="utf-8")
    anchors(window, "voice-listening")
    wait_event(log, "stale_pcm", stream=stream)
    wait_event(log, "correction_waiting", stream=stream)
    visible = window.read()["anchors"]
    require("voice-listening" in visible and "voice-speaking" not in visible,
            "local interruption left stale output playing")
    require(not any(row["kind"] == "submit" for row in events(log)), "delegation submitted before the delayed correction")
    log.with_name("voice-release-correction").touch()
    submitted = wait_event(log, "submit", stream=stream)
    require(submitted["session"] == opened["session"] and submitted["text"].casefold() == "fixture approval",
            "delegation did not use the open chat and timed speech fragments")
    require(submitted["interrupted"] and not submitted["route_override"] and "Release" in submitted["context"],
            "delegation lost its interruption, actual agent route, or same-profile projects")
    anchors(window, "composer-prompt/once")
    require(not any("Fixture response recorded" in event.get("content", "") for event in events(log)),
            "voice spoke a result before approval")
    window.png(out / "voice-approval.png")
    window.click("composer-prompt/once")
    window.wait(lambda f: not f["state"]["running"], "approved voice turn did not settle")
    wait_event(log, "session.commentary.append", stream=stream,
               delegation="task-approval", content="Fixture response recorded: once")
    anchors(window, "voice-speaking")
    for task, answer in (("terminal", "Voice receipt recovered."), ("following", "Fixture reply: Fixture following")):
        anchors(window, "voice-listening")
        mic.write_text("speak", encoding="utf-8")
        wait_event(log, "partial", stream=stream, task=task)
        mic.write_text("quiet", encoding="utf-8")
        wait_event(log, "submit", stream=stream, text=f"Fixture {task}")
        wait_event(log, "session.commentary.append", stream=stream, delegation=f"task-{task}", content=answer)
    require(not any(row["kind"] == "session.thinking.append" and not row["content"].strip()
                    for row in events(log)), "voice sent an empty thinking append")
    window.state(draft="Unsaved typed draft")
    window.click("voice-mute")
    anchors(window, "voice-muted")
    wait_event(log, "muted_pcm", stream=stream)
    window.click("voice-end")
    wait_event(log, "close", stream=stream)
    eventually(active.exists, lambda present: not present, "End voice did not release the microphone")

    # Open a seeded stored chat so reconnect has real fixture history to resume.
    stored = "synthetic-096"
    require(stored != opened["session"], "stored chat must differ from Bot Chat")
    window.click("stored:" + stored, from_edge=(18, 18))
    window.state(session=stored, refreshing=False)
    window.click("voice-toggle")
    window.click("voice-confirm")
    anchors(window, "voice-speaking")
    second = wait_event(log, "open", session=stored)
    require(second["stream"] != opened["stream"] and all(
        "Fixture approval" not in text for _, text in second["history"]
    ), "voice carried prior session history into the stored chat")
    log.with_name("voice-gateway-restart").touch()
    wait_event(log, "gateway_restart", stream=second["stream"])
    eventually(active.exists, lambda present: not present, "gateway disconnect kept the microphone open")
    window.ready()
    window.state(session=stored)
    require(len([row for row in events(log) if row["kind"] == "open"]) == 3,
            "gateway recovery reopened voice without consent")
    window.click("voice-toggle")
    window.click("voice-confirm")
    anchors(window, "voice-speaking")
    third = wait_event(log, "open", session=stored)
    require(third["stream"] != second["stream"], "recovery reused a stale voice stream")
    window.click("voice-end")
    wait_event(log, "close", stream=third["stream"])
    eventually(active.exists, lambda present: not present, "recovered call kept the microphone open")


def journey(window, out, log):
    from shell_acceptance import reset_journey_chat

    reset_journey_chat(window)
    wrapped_up(window)
    praxis(window, out, log)
    # Switch directly from the completed activity to Bot Chat via the sidebar.
    window.wait(lambda f: not f["state"]["refreshing"], "activity history did not settle")
    voice(window, out, log)
    print("Praxis and duplex voice exercised by XTest", flush=True)
