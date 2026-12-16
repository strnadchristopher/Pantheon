"""PARITY_GOAL_ONLY=1: the session's /goal on the status shelf, through a goal paused waiting on the user.

Synthetic fixture only (`goal_fixture.py`): the goal waits on the user, a reply re-checks the
blocker, the cleared check resumes it, its next turn counts, and then the hold after three
missed checks. It then runs out of turns: the row offers Continue, which sends `/goal continue`
and runs another round. Finally its judge gives up and it sits idle for two days: the row offers
a one-click dismiss, which clears it. Each state is captured with the row collapsed; the two held
states and the out-of-turns state also expanded.
"""
import time

from parity_driver import require


def journey(window, out, log):
    stage = log.with_name("goal-stage")
    stage.unlink(missing_ok=True)

    def goal(frame):
        return (frame["state"].get("activityStack") or {}).get("goal") or {}

    def is_goal(frame, **expected):
        observed = goal(frame)
        return all(observed.get(key) == value for key, value in expected.items())

    def shot(name):
        window.ids.move(0, 0)
        time.sleep(0.15)
        window.png(out / name)

    def send(text):
        window.click("draft")
        window.ids.type_ascii(text)
        window.state(draft=text)
        window.ids.key("Return")

    def expanded(name):
        window.click("activity-goal")
        window.wait(lambda f: "goal" in f["state"]["activityStack"]["expanded"]
                    and "activity-goal-detail" in f["anchors"], "the goal row did not expand")
        shot(name)
        window.click("activity-goal")
        window.wait(lambda f: "goal" not in f["state"]["activityStack"]["expanded"], "the goal row did not collapse")

    send("fixture goal")
    frame = window.wait(lambda f: goal(f).get("state") == "waitingOnYou" and not f["state"]["running"]
                        and "activity-goal" in f["anchors"], "the goal did not wait on the user")
    require(is_goal(frame, state="waitingOnYou", label="Goal waiting on you", turns="3/250 turns",
                    continueTurns=None, dismiss=False), f"waiting goal observed as {goal(frame)}")
    shot("goal-waiting-on-you.png")
    expanded("goal-waiting-on-you-expanded.png")

    send("I signed in over VNC")
    window.wait(lambda f: goal(f).get("state") == "checking" and f["state"]["running"],
                "the reply did not re-check the blocker")
    shot("goal-checking.png")

    stage.write_text("resume")
    window.wait(lambda f: goal(f).get("state") == "resumed" and not f["state"]["running"],
                "a cleared blocker did not resume the goal")
    shot("goal-resumed.png")

    stage.write_text("next-turn")
    window.wait(lambda f: is_goal(f, state="active", label="Goal active", turns="4/250 turns"),
                "the resumed goal's next turn did not settle it as active")
    shot("goal-active.png")

    stage.write_text("gave-up")
    frame = window.wait(lambda f: goal(f).get("state") == "gaveUp", "three missed checks did not hold the goal")
    require(goal(frame)["label"] == "Still blocked after 3 checks", f"held goal observed as {goal(frame)}")
    shot("goal-gave-up.png")
    expanded("goal-gave-up-expanded.png")

    # Out of turns: Continue on the row runs another round of the goal's own budget.
    stage.write_text("budget")
    frame = window.wait(lambda f: is_goal(f, state="paused", turns="250/250 turns", continueTurns=250)
                        and "activity-goal-continue" in f["anchors"], "a goal out of turns offered no Continue")
    require(is_goal(frame, dismiss=False, meta="Goal paused · 250/250 turns"),
            f"out-of-turns goal observed as {goal(frame)}")
    shot("goal-out-of-turns.png")
    expanded("goal-out-of-turns-expanded.png")
    window.click("activity-goal-continue")
    frame = window.wait(lambda f: is_goal(f, state="active", turns="1/250 turns") and not f["state"]["running"]
                        and "activity-goal-continue" not in f["anchors"],
                        "Continue did not run another round of the goal")
    shot("goal-continued.png")

    # Stale: the judge gave up two days ago and nothing is running; one click dismisses it.
    stage.write_text("stale")
    frame = window.wait(lambda f: is_goal(f, state="paused", dismiss=True)
                        and "activity-goal-dismiss" in f["anchors"], "a stale goal offered no dismiss")
    require(is_goal(frame, meta="Goal paused · 1/250 turns · idle 2d", continueTurns=None),
            f"stale goal observed as {goal(frame)}")
    shot("goal-stale.png")
    window.click("activity-goal-dismiss")
    window.wait(lambda f: not goal(f) and "activity-goal" not in f["anchors"], "Dismiss did not clear the goal")
    shot("goal-dismissed.png")
    stage.unlink(missing_ok=True)
    print("GPUI goal shelf: waiting on you, checking, resumed, active, still-blocked, out-of-turns Continue "
          "and stale Dismiss verified", flush=True)
