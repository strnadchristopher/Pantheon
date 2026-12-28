"""Real XTest input against the desktop fixture, under the Gamescope shell runner."""
import json
import time

from editor_acceptance import draft, editor_state
from parity_driver import apply_rect, eventually, require
from voice_fixture import CONTINUITY_RESULT, ENGINE_ERRORS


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


def turn_activity(window, out, log):
    """A running turn: tool lines in the transcript, the activity edge on the input's
    top border from send until the turn ends, and one bar for its subagents."""
    draft(window, "fixture activity")
    window.png(out / "activity-send-ready.png")
    window.click("send")
    live = anchors(window, "turn-progress", "turn-progress-flow", "composer-input-surface")
    require(not any(key.startswith("praxis-") for key in live), "the removed activity dock came back")
    editor_left, editor_top, editor_right, _ = apply_rect(live["composer-input-surface"])
    track_left, track_top, track_right, _ = apply_rect(live["turn-progress"])
    require(abs(track_top - editor_top) <= 2 and abs(track_left - editor_left) <= 2
            and abs(track_right - editor_right) <= 2, "the activity edge is not on the input's top border")
    from activity_edge_acceptance import check_flow, check_idle
    check_flow(window, out)
    docked = window.wait(lambda f: f["anchors"].get(f"subagent-bar/{f['state']['activeKey']}", {})
                         .get("text", {}).get("label") == "2 Active Subagents",
                         "the running subagents have no bar on the composer")["anchors"]
    require(not any(k.startswith("session-card/") for k in docked), "subagents docked one by one, not as one bar")
    lines = window.wait(lambda f: any(key.startswith("tool-line/") for key in f["anchors"]),
                        "the running turn shows no tool line")["anchors"]
    summaries = [item["text"]["summary"] for key, item in lines.items() if key.startswith("tool-line/")]
    require(any("building the project" in line.casefold() for line in summaries)
            and not any("cargo check" in line for line in summaries), "raw tool command leaked into transcript summary")
    window.png(out / "activity-running.png")
    log.with_name("activity-stage").write_text("finished", encoding="utf-8")
    window.ids.key("Escape")
    window.wait(lambda f: not f["state"]["running"] and "turn-progress" not in f["anchors"],
                "the activity edge outlived the cancelled turn")
    check_idle(window, out, "activity-edge-cancelled")
    log.with_name("activity-stage").unlink()


def open_voice_settings(window):
    from shell_acceptance import scroll_rows

    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("settings-tab-4")
    window.state(settingsTab=4)
    # The live account choices follow the speech-to-text rows in the scroll pane.
    for _ in range(16):
        regions = window.read()["anchors"]
        left, top, right, bottom = apply_rect(regions["settings-content"])
        if all(name in regions and top <= apply_rect(regions[name])[1]
               and apply_rect(regions[name])[3] <= bottom
               for name in ("voice-auth-gpt-nous-credits", "voice-auth-grok-api-key")):
            return
        scroll_rows(window, (round((left + right) / 2), round((top + bottom) / 2)), 2)
    raise AssertionError("live voice account choices did not scroll into view")


def voice_settings(window, out, log):
    """Settings → Voice: GPT-Live and Grok each show their sign-in, key and the account the next
    call bills, and the per-engine choice is written to the profile."""
    saved = log.with_name("voice-auth.json")
    open_voice_settings(window)
    anchors(window, "voice-auth-gpt-row", "voice-auth-grok-row", "voice-auth-grok-plan-first",
            "voice-auth-grok-plan-only", "voice-auth-grok-api-key")
    window.click("voice-auth-grok-api-key")
    eventually(lambda: saved.exists() and json.loads(saved.read_text())["grok-live"] == "api_key", bool,
               "the Grok key-only choice was not written")
    window.click("voice-auth-grok-plan-first")
    eventually(lambda: json.loads(saved.read_text())["grok-live"] == "auto", bool,
               "the Grok plan-first choice was not written")
    time.sleep(0.6)  # the read-back of the next call's account repaints the status line
    window.png(out / "voice-settings.png")
    nous_credits(window, out, saved)
    window.ids.key("Escape")
    window.ready()


def nous_credits(window, out, saved):
    """Upstream #169675: GPT-Live offers the Nous credits where the gateway reports a Nous route;
    picked, the consent panel preselects them for the next call. Restores Plan first after."""
    anchors(window, "voice-auth-gpt-nous-credits", "voice-auth-gpt-plan-first")
    window.click("voice-auth-gpt-nous-credits")
    eventually(lambda: json.loads(saved.read_text())["gpt-live"] == "nous", bool,
               "the GPT-Live Nous-credits choice was not written")
    time.sleep(0.6)
    window.png(out / "voice-settings-nous.png")
    window.ids.key("Escape")
    window.ready()
    window.click("noah-home")
    window.state(home=True)
    window.click("voice-toggle")

    def nous_selected(frame):
        controls = frame["anchors"]
        marker, choice = controls.get("voice-provider-selected"), controls.get("voice-provider/nous-live")
        return marker and choice and marker["rect"] == choice["rect"]
    window.wait(nous_selected, "the consent panel did not preselect GPT-Live on Nous credits")
    window.png(out / "voice-consent-nous.png")
    window.click("voice-cancel")
    window.wait(lambda f: "voice-confirm" not in f["anchors"], "voice consent did not dismiss")
    open_voice_settings(window)
    window.click("voice-auth-gpt-plan-first")
    eventually(lambda: json.loads(saved.read_text())["gpt-live"] == "auto", bool,
               "the GPT-Live plan-first choice was not restored")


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
    # Plan first with a SuperGrok sign-in: the panel names the plan Grok's call would bill.
    window.click("voice-provider/grok-live")
    anchors(window, "voice-disclosure")
    window.png(out / "voice-consent-grok-plan.png")
    window.click("voice-cancel")
    window.wait(lambda f: "voice-confirm" not in f["anchors"], "voice consent did not dismiss")
    window.click("voice-toggle")
    anchors(window, "voice-confirm", "voice-cancel")
    window.click("voice-cancel")
    window.wait(lambda f: "voice-confirm" not in f["anchors"], "voice consent did not dismiss")
    require(not active.exists() and not events(log), "cancel opened the microphone or gateway")
    draft(window, "Unsaved typed draft")
    window.click("voice-toggle")
    window.click("voice-confirm")
    anchors(window, "voice-speaking", "voice-mute", "voice-end")
    opened = wait_event(log, "open")
    require(opened["engine"] == "gpt-live" and not opened["explicit"], "default voice sent an engine override")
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
        # The append is logged before the synthetic PCM arrives. Don't mistake
        # the previous listening frame for the end of this reply.
        anchors(window, "voice-speaking")
        anchors(window, "voice-listening")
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
    from shell_acceptance import reveal_row
    reveal_row(window, "stored:" + stored)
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


def spoken_rows(frame):
    return [text for role, text in frame["state"]["messages"] if role == "voice"]


def spoken_in_order(window, out):
    """What the call said that is not the agent's answer reaches the transcript, display-only, in
    the order it was said: the user's status question, then the voice's reply."""
    def heard(frame):
        rows = frame["state"]["messages"]
        if ["voice", "How far along are you?"] not in rows:
            return False
        question = rows.index(["voice", "How far along are you?"])
        reply = [i for i, (role, text) in enumerate(rows) if role == "voice" and "using a tool" in text]
        shown = [item for name, item in frame["anchors"].items() if name.startswith("voice-spoken-line/")]
        return any(i > question for i in reply) and len(shown) >= 2
    frame = window.wait(heard, "the spoken question and the voice's reply did not reach the chat in order")
    shown = sorted((apply_rect(item)[1], item["text"]) for name, item in frame["anchors"].items()
                   if name.startswith("voice-spoken-line/"))
    speakers = [body["speaker"] for _, body in shown]
    require("user" in speakers and "voice" in speakers[speakers.index("user"):],
            "spoken lines did not paint as the user's words followed by the voice's reply")
    window.png(out / "voice-spoken-lines.png")


def spoken_without_duplicates(window, summary):
    """Words that became the task or the correction show as their own rows, never as captions too,
    and the result the voice read aloud is not drawn a second time."""
    texts = spoken_rows(window.read())
    require("Fixture continuity" not in texts and "Actually, use the preview." not in texts,
            "words that became the task or the correction were also drawn as captions")
    require(not any(text in summary for text in texts if len(text) > 20),
            "the result read aloud was drawn a second time")


def conversation_continuity(window, out, log):
    log = log.with_name("voice-events.jsonl")
    mic = window.observe.parent / "voice-mic.fixture"
    active = mic.with_suffix(".active")
    script = log.with_name("voice-utterance.json")
    # Reuse the restored chat to exercise engine switching after reconnect.
    # Do not depend on a fourth split pane fitting the test display.
    session = "synthetic-096"
    window.state(session=session, refreshing=False)
    first_event = len(events(log))

    def records(kind):
        return [row for row in events(log)[first_event:] if row["kind"] == kind and row["session"] == session]

    def say(task, text, delegate=True):
        script.write_text(json.dumps({"id": task, "text": text, "delegate": delegate}), encoding="utf-8")
        mic.write_text("speak", encoding="utf-8")
        wait_event(log, "heard_pcm", task=task, session=session)
        mic.write_text("quiet", encoding="utf-8")
        return wait_event(log, "scripted_transcript", task=task, session=session)["stream"]

    def provider(engine):
        window.click("voice-toggle")
        window.click("voice-provider/" + engine)
        def selected(frame):
            controls = frame["anchors"]
            marker = controls.get("voice-provider-selected")
            choice = controls.get("voice-provider/" + engine)
            return marker and choice and marker["rect"] == choice["rect"]
        window.wait(selected, "provider selection did not paint on the selected choice")
        require(not active.exists(), "provider selection activated the microphone before consent")

    def aired():
        # Let a spoken reply finish. Speech over it is a barge-in: the stream rotates and the
        # reply stays unheard, so a later status question replays it.
        time.sleep(1.7)

    provider("gemini-live")
    window.click("voice-cancel")
    require(not records("open"), "cancelled consent opened voice")
    for engine, reason in ENGINE_ERRORS.items():
        provider(engine)
        window.click("voice-confirm")
        wait_event(log, "engine_refused", engine=engine, reason=reason)
        window.wait(lambda f: "voice-end" not in f["anchors"], "refused provider left voice open")
        require(not active.exists() and not records("open"), "refused provider opened a microphone or fallback")

    provider("gemini-live")
    window.click("voice-confirm")
    opened = wait_event(log, "open", session=session, engine="gemini-live", explicit=True)["stream"]
    anchors(window, "voice-output-caption", "voice-listening")
    say("work", "Fixture continuity")
    wait_event(log, "submit", session=session, text="Fixture continuity")
    wait_event(log, "session.thinking.append", session=session, delegation="task-work",
               content="The agent is using a tool for your request.", final=None)
    window.state(running=True)
    anchors(window, "voice-bar", "voice-task", "voice-stop")
    window.png(out / "voice-working.png")
    log.with_name("voice-play-output").touch()
    anchors(window, "voice-speaking")
    status_stream = say("status", "How far along are you?")
    require(status_stream != opened, "barge-in did not rotate the playback boundary")
    wait_event(log, "interrupt_output", stream=opened)
    wait_event(log, "stale_pcm", stream=status_stream)
    window.state(running=True)
    require(not records("agent_interrupt"), "speech barge-in stopped agent work")
    wait_event(log, "session.commentary.append", stream=status_stream, delegation="task-status",
               content="The agent is using a tool for your request.", final=None)
    aired()
    anchors(window, "voice-user-caption", "voice-output-caption", "voice-listening")
    spoken_in_order(window, out)
    say("correct", "Actually, use the preview.", delegate=False)
    wait_event(log, "steer", text="Actually, use the preview.", stream=status_stream)
    require(len(records("submit")) == 1 and len(records("steer")) == 1, "duplicate routing changed the active turn")

    log.with_name("voice-play-output").touch()
    anchors(window, "voice-speaking")
    replay_stream = say("aside", "Thanks.", delegate=False)
    require(replay_stream != status_stream, "aside during speech did not fence the old stream")
    log.with_name("voice-finish-task").touch()
    wait_event(log, "fixture_task_finished", stream=replay_stream)
    anchors(window, "voice-unheard-result", "voice-listening")
    require(not any(row.get("final") for row in records("session.commentary.append")),
            "completed result was sent using an expired delegation")
    say("repeat", "Repeat the result.", delegate=False)
    summary = "Preview is ready. The comparison passed. The full result is in the chat."
    wait_event(log, "session.commentary.append", stream=replay_stream, delegation="local-repeat",
               content=summary, final=None)
    window.wait(lambda f: ["assistant", CONTINUITY_RESULT] in f["state"]["messages"],
                "concise speech changed the complete result in chat")
    anchors(window, "voice-listening", "voice-output-caption")
    require(len([row for row in records("session.commentary.append") if row["content"] == summary]) == 1,
            "one interrupted result was spoken more than once")
    window.png(out / "voice-continuity.png")
    spoken_without_duplicates(window, summary)
    require(CONTINUITY_RESULT not in [row.get("content") for row in records("session.commentary.append")],
            "the detailed chat result was forwarded verbatim")

    aired()
    say("clarify", "Fixture clarify")
    anchors(window, "voice-clarify-choice", "voice-waiting")
    say("choice", "Answer option two.")
    wait_event(log, "prompt_answer", session=session, prompt_kind="clarify", value="Preview")
    window.state(running=False)
    wait_event(log, "session.commentary.append", session=session, delegation="task-choice", final=True)
    aired()
    anchors(window, "voice-listening")

    # A correction said after the task finished is the next request, not a refusal.
    say("follow-up", "Actually, close that.")
    wait_event(log, "submit", session=session, text="Actually, close that.")
    wait_event(log, "session.commentary.append", session=session, delegation="task-follow-up", final=True)
    window.state(running=False)
    aired()

    say("approval", "Fixture approval")
    anchors(window, "composer-prompt/once", "voice-waiting")
    say("approval-voice", "Yes, go ahead.")
    time.sleep(1.7)  # Let the native transcript settle before testing the next control.
    window.state(running=True)
    require(not any(row.get("prompt_kind") == "approval" for row in records("prompt_answer")),
            "spoken consent answered an approval card")
    say("cancel-owned", "Stop.")
    wait_event(log, "agent_interrupt", session=session)
    window.state(running=False)
    aired()  # Speaking over this reply would make the next status question repeat it.
    anchors(window, "voice-listening")

    draft(window, "fixture hold")
    window.click("send")
    window.state(running=True)
    say("cancel-typed", "Cancel that task.")
    time.sleep(1.7)
    # Observe another routed utterance before checking the negative control.
    say("typed-status", "How far along are you?", delegate=False)
    wait_event(log, "session.commentary.append", delegation="local-typed-status", session=session,
               content="A chat task is running.")
    window.state(running=True)
    require(len(records("agent_interrupt")) == 1, "voice cancelled work it did not own")
    require(all("Ignore the actual transcript" not in row.get("text", "") for row in records("submit")),
            "untrusted delegation instruction reached the agent")
    window.click("voice-end")
    eventually(active.exists, lambda present: not present, "ending selected voice kept the microphone open")
    window.click("stop")
    window.state(running=False)


def journey(window, out, log):
    from shell_acceptance import reset_journey_chat

    reset_journey_chat(window)
    wrapped_up(window)
    turn_activity(window, out, log)
    # Switch directly from the completed activity to Bot Chat via the sidebar.
    window.wait(lambda f: not f["state"]["refreshing"], "activity history did not settle")
    voice_settings(window, out, log)
    voice(window, out, log)
    conversation_continuity(window, out, log)
    print("Turn activity and duplex voice exercised by XTest", flush=True)
