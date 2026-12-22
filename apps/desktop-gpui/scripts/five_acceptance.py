"""PARITY_FIVE_ONLY=1: context use and quota, recovery checkpoints and the upstream review, against
the synthetic `five_fixture.py` lane. Every step drives real GPUI controls
through XTest and checks the probe state; each `five-*.png` pairs with `five-*.json` (the frame's
observation) in the output directory. Adversarial steps (a failed quota read,
newer intent hiding an offer, an unknown context window, a moved checkout) run beside the happy path.
"""
import json
import time

from parity_driver import apply_rect, require

# What `fork_quota_stage` answers, as the popup words it.
QUOTA = [["Claude Max · 5h", "62%", "Resets in 2h 14m"], ["Claude Max · Week", "41%", "Resets in 2d 3h"],
         ["OpenAI · 5h", "—", "Not available"], ["OpenAI · Week", "18%", "Resets in 4d 6h"],
         ["Claude 2 · 5h", "35%", "Stale"], ["Claude 2 · Week", "?", "Unknown"]]


def journey(window, out, log):
    flags = log.parent
    wait_for = window.wait

    def need(condition, reason):
        """`window.wait` that reports what the frame showed when it gives up."""
        try:
            return wait_for(condition, reason)
        except Exception as error:
            state = window.read()["state"]
            seen = {key: state.get(key) for key in ("checkpoint", "contextUse", "upstream", "session",
                                                    "running", "draft", "overlay")}
            raise AssertionError(f"{reason}; observed {json.dumps(seen)[:6000]}") from error

    def shot(name, settle=0.3):
        window.ids.move(0, 0)
        time.sleep(settle)
        frame = window.read()
        window.png(out / f"five-{name}.png")
        (out / f"five-{name}.json").write_text(json.dumps(
            {key: frame["state"].get(key) for key in ("checkpoint", "contextUse", "upstream", "session")},
            indent=2, sort_keys=True))
        return frame

    def send(text):
        window.click("draft")
        window.ids.type_ascii(text)
        window.state(draft=text)
        window.ids.key("Return")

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

    # ── 1. Context use and quota ──────────────────────────────────────────────────────────────
    open_row("stored:synthetic-096")
    need(lambda f: f["state"].get("session") == "synthetic-096", "release chat not open")
    send("fixture usage")
    need(lambda f: context(f).get("chip") == "Context 75%" and not f["state"]["running"],
         "the turn did not update this chat's reading")
    stage = log.with_name("fork-quota-stage")
    try:
        stage.write_text("accounts")
        window.click("composer-context")
        frame = need(lambda f: "context-popover" in f["anchors"] and not context(f).get("loading")
                     and context(f).get("quota") == QUOTA, "the ring's popup did not show the quota rows")
        require(context(frame)["amount"] == "150,000 / 200,000", f"amount observed as {context(frame)}")
        require(context(frame)["error"] is None and "context-error" not in frame["anchors"],
                f"unexpected error {context(frame)}")
        inside(frame, "context-popover")
        rings = [f"quota-ring-{index}-{span}" for index in range(3) for span in ("5h", "week")]
        for name in ("context-bar", *rings):
            inside(frame, name, "context-popover")
        shot("context-popover")
        window.click("composer-context")
        need(lambda f: "context-popover" not in f["anchors"], "a second click did not close the popup")
        # 0% and 100% fit their rings.
        stage.write_text("limits")
        window.click("composer-context")
        need(lambda f: [row[1] for row in context(f).get("quota") or []] == ["100%", "0%", "—", "4%"],
             "the limit figures did not show")
        shot("context-limits")
        window.click("composer-context")
        need(lambda f: "context-popover" not in f["anchors"], "the popup did not close")
        stage.write_text("accounts")
        window.click("composer-context")
        need(lambda f: context(f).get("quota") == QUOTA, "the figures did not come back")
        window.click("composer-context")
        need(lambda f: "context-popover" not in f["anchors"], "the popup did not close")
        # Adversarial: a failed read keeps the last figures and says so in one line.
        stage.write_text("fail")
        window.click("composer-context")
        frame = need(lambda f: context(f).get("error") == "Quota unavailable" and "context-error" in f["anchors"],
                     "a failed quota read showed nothing")
        require(context(frame)["quota"] == QUOTA, "a failed read dropped the last figures")
        shot("context-quota-failed")
        window.click("draft")
        need(lambda f: "context-popover" not in f["anchors"], "a click outside did not close the popup")
        # Adversarial: a model whose window size is unknown stays unknown, and quota still shows.
        stage.write_text("accounts")
        (flags / "context-unknown").write_text("1")
        time.sleep(0.6)  # past the half second in which the closing press may not reopen the popup
        window.click("composer-context")
        frame = need(lambda f: context(f).get("chip") == "Context —" and not context(f).get("loading")
                     and context(f).get("error") is None, "an unknown window was shown as a number")
        require(context(frame)["amount"] == "—" and context(frame)["quota"] == QUOTA,
                f"unknown observed as {context(frame)}")
        shot("context-unknown")
        window.click("draft")
    finally:
        stage.unlink(missing_ok=True)
    # The status-bar chip is off until chosen, and opens the same popup.
    require(not context(window.read()).get("enabled") and "context-chip" not in window.read()["anchors"],
            "context use must be off until chosen")
    window.right_click("status-bar")
    window.click("Context use")
    need(lambda f: "context-chip" in f["anchors"], "the chip did not appear")
    window.ids.key("Escape")
    window.click("context-chip")
    need(lambda f: "context-popover" in f["anchors"], "the chip did not open the popup")
    window.click("draft")
    window.right_click("status-bar")
    window.click("Context use")
    need(lambda f: "context-chip" not in f["anchors"] and not context(f).get("enabled"),
         "turning context use off left the chip")
    window.ids.key("Escape")

    # ── 2. Recovery checkpoints ───────────────────────────────────────────────────────────────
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

    # ── 3. Upstream review ────────────────────────────────────────────────────────────────────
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
    print("GPUI five features: context use, quota, recovery checkpoints and upstream evidence verified",
          flush=True)
