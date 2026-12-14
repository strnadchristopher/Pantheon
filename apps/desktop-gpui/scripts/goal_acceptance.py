"""PARITY_GOAL_ONLY=1: the session's /goal on the status shelf, through a goal paused waiting on the user.

Synthetic fixture only (`goal_fixture.py`): the goal waits on the user, a reply re-checks the
blocker, the cleared check resumes it, its next turn counts, and finally the hold after three
missed checks. Each state is captured with the row collapsed; the two held states also expanded.
"""
import time

from parity_driver import require


def journey(window, out, log):
    stage = log.with_name("goal-stage")
    stage.unlink(missing_ok=True)

    def goal(frame):
        return (frame["state"].get("activityStack") or {}).get("goal") or {}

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
    require(goal(frame) == {"state": "waitingOnYou", "label": "Goal waiting on you", "turns": "3/20 turns"},
            f"waiting goal observed as {goal(frame)}")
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
    window.wait(lambda f: goal(f) == {"state": "active", "label": "Goal active", "turns": "4/20 turns"},
                "the resumed goal's next turn did not settle it as active")
    shot("goal-active.png")

    stage.write_text("gave-up")
    frame = window.wait(lambda f: goal(f).get("state") == "gaveUp", "three missed checks did not hold the goal")
    require(goal(frame)["label"] == "Still blocked after 3 checks", f"held goal observed as {goal(frame)}")
    shot("goal-gave-up.png")
    expanded("goal-gave-up-expanded.png")
    stage.unlink(missing_ok=True)
    print("GPUI goal shelf: waiting on you, checking, resumed, active and still-blocked states verified", flush=True)
