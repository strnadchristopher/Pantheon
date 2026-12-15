"""PARITY_FIVE_ONLY=1: proof of work, project decisions, recovery checkpoints, context use and the
upstream review, against the synthetic `five_fixture.py` lane. Every step drives real GPUI controls
through XTest and checks the probe state; each `five-*.png` pairs with `five-*.json` (the frame's
observation) in the output directory. Adversarial steps (stale proof, a lost correction race,
newer intent hiding an offer, an unknown context window, a moved checkout) run beside the happy path.
"""
import json
import time

from parity_driver import apply_rect, require


def journey(window, out, log):
    flags = log.parent
    wait_for = window.wait

    def need(condition, reason):
        """`window.wait` that reports what the frame showed when it gives up."""
        try:
            return wait_for(condition, reason)
        except Exception as error:
            state = window.read()["state"]
            seen = {key: state.get(key) for key in ("evidence", "checkpoint", "contextUse", "upstream", "session",
                                                    "running", "draft", "overlay")}
            raise AssertionError(f"{reason}; observed {json.dumps(seen)[:6000]}") from error

    def shot(name, settle=0.3):
        window.ids.move(0, 0)
        time.sleep(settle)
        frame = window.read()
        window.png(out / f"five-{name}.png")
        (out / f"five-{name}.json").write_text(json.dumps(
            {key: frame["state"].get(key) for key in ("evidence", "checkpoint", "contextUse", "upstream", "session")},
            indent=2, sort_keys=True))
        return frame

    def send(text):
        window.click("draft")
        window.ids.type_ascii(text)
        window.state(draft=text)
        window.ids.key("Return")

    def evidence(frame):
        return frame["state"].get("evidence") or {}

    def inside(frame, inner, outer=None, vertical=True, slack=1.0):
        """`inner` is painted inside `outer` (the window when None): nothing overflows sideways,
        and with `vertical`, nothing below or above (scrolling lists check only across)."""
        left, top, right, bottom = apply_rect(frame["anchors"][inner])
        if outer is None:
            width, height = frame["viewport"]
            box = (0, 0, width, height)
        else:
            box = apply_rect(frame["anchors"][outer])
        across = left >= box[0] - slack and right <= box[2] + slack
        down = not vertical or (top >= box[1] - slack and bottom <= box[3] + slack)
        require(across and down, f"{inner} {(left, top, right, bottom)} overflows {outer or 'window'} {box}")

    def checkpoint(frame):
        return frame["state"].get("checkpoint") or {}

    def context(frame):
        return frame["state"].get("contextUse") or {}

    def open_row(name):
        """Scroll the sidebar list until the row is wholly inside it, then click it."""
        for _ in range(12):
            frame = window.read()
            _, top, _, bottom = apply_rect(frame["anchors"]["sidebar"])
            # The list scrolls under the sidebar's fixed head (search, Home and Projects included).
            heads = [apply_rect(frame["anchors"][name])[3]
                     for name in ("sidebar-search", "noah-home", "projects-menu") if name in frame["anchors"]]
            top = max(heads) + 6 if heads else top + 150
            if name in frame["anchors"]:
                row_top, row_bottom = apply_rect(frame["anchors"][name])[1::2]
                if row_top >= top and row_bottom <= bottom - 4:
                    window.click(name)
                    return
                button = 5 if row_bottom > bottom - 4 else 4
            else:
                button = 5
            left, _, right, _ = apply_rect(frame["anchors"]["sidebar"])
            window.ids.move_in_client(window.window, round((left + right) / 2), round(bottom - 120))
            for _ in range(2):
                window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, True, 0)
                window.ids.xtest.XTestFakeButtonEvent(window.ids.display, button, False, 0)
            window.ids.lib.XFlush(window.ids.display)
            time.sleep(0.25)
        raise AssertionError(f"{name} never scrolled into the sidebar")

    # ── 1. Proof of work ──────────────────────────────────────────────────────────────────────
    open_row("stored:synthetic-096")
    need(lambda f: f["state"].get("session") == "synthetic-096", "proof chat not open")
    send("fixture proof")
    frame = need(lambda f: len(evidence(f).get("checks", [])) == 2 and not f["state"]["running"],
                        "the proof turn's checks were not read from the transcript")
    if "rightbar-panel" not in frame["anchors"]:
        window.click("rightbar-toggle")
    frame = need(lambda f: "proof-toggle" in f["anchors"], "proof drawer missing")
    checks = evidence(frame)["checks"]
    require(checks[0]["command"] == "cargo test -p release_notes" and checks[0]["status"] == "Tests passed"
            and checks[0]["runs"] == 2 and checks[0]["editedAfter"], f"cargo check observed as {checks[0]}")
    require(checks[1]["status"] == "Tests · no recorded result",
            f"a check without an exit code must not pass: {checks[1]}")
    require(any("hasn't run since" in line for line in evidence(frame)["uncertain"]),
            "a pass before later edits was not flagged")
    shot("proof-collapsed")
    window.click("proof-toggle")
    frame = need(lambda f: "proof-body" in f["anchors"] and "proof-check-1" in f["anchors"], "proof drawer did not open")
    lines = [f"proof-uncertain-{i}" for i in range(len(evidence(frame)["uncertain"]))]
    require(lines and all(line in frame["anchors"] for line in lines), "the To verify lines were not painted")
    # Each line wraps inside the drawer; none runs past the panel's edge.
    for anchor in ("proof-toggle", "proof-body", "proof-check-0", "proof-check-1", "proof-uncertain", "proof-review", *lines):
        inside(frame, anchor, "rightbar-panel", vertical=False)
    shot("proof-open")
    window.click("proof-check-0")
    need(lambda f: "rightbar-preview" in f["anchors"], "a check's output did not open")
    shot("proof-check-output")
    # Back to the list: leaving the tab drops the preview; fold the drawer to make room.
    window.click("rightbar-changes")
    window.click("rightbar-artifacts")
    need(lambda f: "rightbar-preview" not in f["anchors"], "the preview did not close")
    window.click("proof-toggle")
    need(lambda f: "proof-body" not in f["anchors"], "the drawer did not fold")

    # ── 2. Project decisions (synthetic Gimme project) ────────────────────────────────────────
    frame = need(lambda f: "decisions" in f["anchors"] and evidence(f).get("decisionsProject") == "p_gimme"
                        and not evidence(f).get("decisionsLoading"), "project decisions did not load")
    require(evidence(frame)["decisions"] == [], "the synthetic ledger starts empty")
    shot("decisions-empty")
    window.click("decision-new")
    need(lambda f: "decision-text" in f["anchors"], "record form missing")
    # Adversarial: an empty decision cannot be saved.
    window.click("decision-save")
    time.sleep(0.3)
    require(evidence(window.read())["decisions"] == [], "an empty decision was saved")
    window.click("decision-text")
    window.ids.type_ascii("Keep release notes beside the code")
    window.click("decision-why")
    window.ids.type_ascii("Reviewers read them with the diff")

    def save_while_typing(field, suffix, typed):
        gate = flags / "decision-save-hold"
        gate.touch()
        try:
            window.click("decision-save")
            window.click(field)
            window.ids.key("End")
            window.ids.type_ascii(suffix)
            need(lambda f: evidence(f).get("decisionTyped") == typed, "typing during save was lost")
        finally:
            gate.unlink()

    original = ["Keep release notes beside the code", "Reviewers read them with the diff"]
    edited_text = [original[0] + " in docs", original[1]]
    edited_both = [edited_text[0], original[1] + " before merge"]
    save_while_typing("decision-text", " in docs", edited_text)
    frame = need(lambda f: len(evidence(f).get("decisions", [])) == 1, "the first save did not complete")
    saved = evidence(frame)["decisions"][0]
    require([saved["decision"], saved["rationale"]] == original and saved["revision"] == 1,
            f"the first request saved {saved}")
    require(evidence(frame)["decisionTyped"] == edited_text, "the first reply discarded the later decision text")

    save_while_typing("decision-why", " before merge", edited_both)
    frame = need(lambda f: evidence(f)["decisions"][0]["revision"] == 2, "the second save did not complete")
    corrected = evidence(frame)["decisions"][0]
    require(corrected["id"] == saved["id"] and [corrected["decision"], corrected["rationale"]] == edited_text,
            f"the second request saved {corrected}")
    require(evidence(frame)["decisionTyped"] == edited_both, "the second reply discarded the later rationale")

    window.click("decision-save")
    frame = need(lambda f: evidence(f)["decisionTyped"] is None and evidence(f)["decisions"][0]["revision"] == 3,
                 "the final correction did not save and close")
    rows = evidence(frame)["decisions"]
    require(len(rows) == 1 and rows[0]["id"] == saved["id"]
            and [rows[0]["decision"], rows[0]["rationale"]] == edited_both, f"the final request saved {rows}")
    for anchor in ("decisions", "decision-0", "decision-correct-0", "decision-dismiss-0", "decision-new"):
        inside(frame, anchor, "rightbar-panel", vertical=False)
    shot("decisions-recorded")
    # Adversarial: someone else corrects it first. The refusal says so, the text stays, the list reloads.
    (flags / "decision-conflict").write_text("1")
    window.click("decision-correct-0")
    need(lambda f: "decision-text" in f["anchors"], "correct form missing")
    window.click("decision-text")
    window.ids.key("End")
    window.ids.type_ascii(" now")
    window.click("decision-save")
    frame = need(lambda f: "changed elsewhere" in (evidence(f).get("decisionNotice") or "")
                        and "(edited elsewhere)" in (evidence(f).get("decisions") or [{}])[0].get("decision", ""),
                        "a lost race did not explain itself and reload")
    require(evidence(frame)["decisionForm"] is not None, "the person's text was dropped on a refusal")
    shot("decisions-conflict")
    window.click("decision-cancel")
    window.click("decision-dismiss-0")
    frame = need(lambda f: evidence(f).get("decisionDismissed") and not evidence(f).get("decisions"),
                        "dismiss did not hide the decision")
    shot("decisions-dismissed")
    window.click("decision-restore")
    need(lambda f: len(evidence(f).get("decisions", [])) == 1 and not evidence(f).get("decisionDismissed"),
                "restore did not bring the decision back")
    shot("decisions-restored")
    # Adversarial: a long decision wraps inside the panel instead of widening it.
    long_text = ("Ship the synthetic release notes only after the ordering tests, the docs build and the "
                 "changelog review have all run against the same commit, and record any skipped step here")
    window.click("decision-new")
    need(lambda f: "decision-text" in f["anchors"], "record form missing")
    window.ids.type_ascii(long_text)
    window.click("decision-save")
    frame = need(lambda f: len(evidence(f).get("decisions", [])) == 2 and evidence(f)["decisionForm"] is None,
                 "the long decision was not recorded")
    require(evidence(frame)["decisions"][0]["decision"] == long_text, "the newest decision is not listed first")
    inside(frame, "decision-0", "rightbar-panel", vertical=False)
    _, top, _, bottom = apply_rect(frame["anchors"]["decision-0"])
    require(bottom - top > 60, "a long decision did not wrap onto more lines")
    shot("decisions-long")

    # ── 3. Context use (opt-in) ───────────────────────────────────────────────────────────────
    require(not context(window.read()).get("enabled") and "context-chip" not in window.read()["anchors"],
            "context use must be off until chosen")
    window.right_click("status-bar")
    window.click("Context use")
    frame = need(lambda f: context(f).get("chip") == "Context 75%" and not context(f).get("loading"),
                        "the chip did not show this chat's reading")
    window.ids.key("Escape")
    window.click("context-chip")
    frame = need(lambda f: "context-popover" in f["anchors"] and context(f).get("split") == 4
                        and not context(f).get("loading"), "the context popover did not read its breakdown")
    require(context(frame)["source"] == "Measured by the provider", f"source observed as {context(frame)}")
    require(context(frame)["amount"] == "150,000 of 200,000 tokens", f"amount observed as {context(frame)}")
    inside(frame, "context-popover")
    shot("context-popover")
    send("fixture proof")
    frame = need(lambda f: context(f).get("chip") == "Context 80%" and context(f).get("olderSplit"),
                        "a later turn did not update the total and mark the split older")
    shot("context-after-turn")
    require("context-popover" not in window.read()["anchors"], "typing elsewhere must close the popover")
    window.click("context-chip")
    need(lambda f: "context-popover" in f["anchors"] and not context(f).get("olderSplit")
         and not context(f).get("loading"), "reopening did not read a fresh split")
    # Adversarial: a model whose window size is unknown stays unknown.
    (flags / "context-unknown").write_text("1")
    window.click("context-refresh")
    frame = need(lambda f: context(f).get("chip") == "Context —" and not context(f).get("loading"),
                        "an unknown window was shown as a number")
    require("No reading yet" in context(frame)["amount"], f"unknown observed as {context(frame)}")
    shot("context-unknown")
    window.click("context-close")
    window.right_click("status-bar")
    window.click("Context use")
    need(lambda f: "context-chip" not in f["anchors"] and not context(f).get("enabled"),
                "turning context use off left the chip")
    window.ids.key("Escape")

    # ── 4. Recovery checkpoints ───────────────────────────────────────────────────────────────
    open_row("stored:five-unanswered")
    need(lambda f: f["state"].get("session") == "five-unanswered", "unanswered chat not open")
    frame = need(lambda f: checkpoint(f).get("shown") == "Your last message has no reply",
                        "an unanswered message raised no checkpoint")
    require(not frame["state"]["running"], "a checkpoint must never start work by itself")
    shot("checkpoint-unanswered")
    # Newer intent: typing hides the offer; clearing the draft brings it back.
    window.click("draft")
    window.ids.type_ascii("x")
    need(lambda f: checkpoint(f).get("shown") is None and checkpoint(f).get("raised"),
                "a draft did not hide the offer")
    shot("checkpoint-hidden-by-draft")
    window.ids.key("BackSpace")
    need(lambda f: checkpoint(f).get("shown"), "the offer did not return after the draft cleared")
    window.click("checkpoint-resume")
    frame = need(lambda f: not f["state"]["running"] and checkpoint(f).get("raised") is None
                        and ["user", "Continue where you left off."] in f["state"]["messages"]
                        and f["state"]["messages"][-1][0] == "assistant", "Resume did not send one visible message")
    shot("checkpoint-resumed")
    send("fixture interrupt")
    frame = need(lambda f: checkpoint(f).get("shown") == "Stopped before it finished",
                        "an interruption nobody asked for raised no checkpoint")
    shot("checkpoint-interrupted")
    window.click("checkpoint-leave")
    need(lambda f: checkpoint(f).get("shown") is None, "Leave did not hide the offer")
    send("fixture stall")
    frame = need(lambda f: checkpoint(f).get("shown") == "No progress", "a stalled turn raised no checkpoint")
    require(frame["state"]["running"], "the stalled turn must still be running")
    inside(frame, "checkpoint")
    inside(frame, "checkpoint-stop", "checkpoint")
    inside(frame, "checkpoint-leave", "checkpoint")
    shot("checkpoint-stalled")
    window.click("checkpoint-stop")
    need(lambda f: not f["state"]["running"] and checkpoint(f).get("shown") == "Stopped before it finished",
                "stopping a stalled turn did not offer to resume it")
    shot("checkpoint-after-stop")
    window.click("checkpoint-leave")
    need(lambda f: checkpoint(f).get("shown") is None, "Leave did not hide the offer")
    # A Stop the person presses on an ordinary turn is their decision: no offer.
    send("fixture hold")
    need(lambda f: f["state"]["running"], "the held turn did not start")
    window.ids.key("Escape")
    window.click("stop")
    need(lambda f: not f["state"]["running"], "Stop did not end the held turn")
    time.sleep(0.4)
    require(checkpoint(window.read()).get("shown") is None, "the person's own Stop raised an offer")
    shot("checkpoint-own-stop")

    # ── 5. Upstream review ────────────────────────────────────────────────────────────────────
    # The sidebar's update key appears while undecided upstream groups wait.
    anchors = need(lambda f: "rail-updates" in f["anchors"] or "sidebar-update" in f["anchors"],
                   "no Updates entry point")["anchors"]
    window.click("rail-updates" if "rail-updates" in anchors else "sidebar-update")
    window.click("update-upstream")
    frame = need(lambda f: "upstream-briefing" in f["anchors"]
                        and (f["state"].get("upstream") or {}).get("groups"), "the briefing did not open")
    upstream = frame["state"]["upstream"]
    require(upstream["scanned"] == "Last scanned 2026-12-14 08:15 UTC" and upstream["moved"], f"header {upstream}")
    facts = {group["id"]: group["facts"] for group in upstream["groups"]}
    require(facts["0f9e8d7c6b5a"][0] == "Conflicts in tui_gateway/render.py", f"conflict facts {facts}")
    require("rescan" in facts["0f9e8d7c6b5a"][1], "a check against an older commit was not flagged")
    require(facts["a1b2c3d4e5f6"][1] == "Checked against the current checkout", f"clean facts {facts}")
    for group in facts:
        inside(frame, f"upstream-facts-{group}", "upstream-briefing", vertical=False)
    shot("upstream-briefing")
    # The briefing is taller than the default window: give it the whole output to reach Take.
    take = "upstream-take-a1b2c3d4e5f6"
    if "rightbar-close" in window.read()["anchors"]:
        window.click("rightbar-close")
    window.ids.resize(window.window, 1560, 1160)
    need(lambda f: apply_rect(f["anchors"][take])[3] < 1100, "Take did not come into view")
    time.sleep(0.3)
    window.click(take)
    frame = need(lambda f: any(g["state"] == "Taken" for g in (f["state"].get("upstream") or {}).get("groups", [])),
                        "Take did not record the decision")
    taken = next(g for g in frame["state"]["upstream"]["groups"] if g["id"] == "a1b2c3d4e5f6")
    require("Focused tests passed" in taken["facts"]
            and "bash scripts/run_tests.sh tests/agent/test_stream_retry.py" in taken["facts"], f"take facts {taken}")
    # Captures are taken at the runner's own viewport.
    window.ids.resize(window.window, *window.viewport)
    need(lambda f: tuple(f["viewport"]) == tuple(window.viewport), "the viewport did not come back")
    shot("upstream-taken")
    print("GPUI five features: proof, decisions, context use, recovery checkpoints and upstream evidence verified",
          flush=True)
