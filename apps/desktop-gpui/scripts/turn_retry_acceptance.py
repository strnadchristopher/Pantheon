"""Failed text sends, explicit Yes/No, and repeated gestures on the retry control; a cold long chat's
held send with its Send anyway / Try compacting again choice and the compaction marker; a follow-up
sent mid-turn acknowledged with a 👍 on its own bubble, live and after the turn ends."""
import json

from parity_driver import require


def journey(window, out, log):
    def fail(text):
        window.click("draft")
        window.ids.type_ascii(text)
        window.ids.key("Return")
        return window.wait(lambda f: "turn-failure-sentence" in f["anchors"]
                           and "turn-retry-yes" in f["anchors"] and not f["state"]["running"],
                           "the spoken failure reason and retry offer did not arrive")

    fail("Check the fixture once")
    window.png(out / "turn-failure-retry.png")
    window.click("turn-retry-no")
    window.wait(lambda f: "turn-retry-yes" not in f["anchors"], "No did not dismiss the offer")
    window.resize("narrow")
    fail("Check the fixture again")
    window.png(out / "turn-failure-retry-narrow.png")
    window.click("draft")
    window.ids.type_ascii("Keep this unsent draft")
    window.click("turn-retry-yes")
    window.wait(lambda f: "turn-retry-yes" not in f["anchors"], "Yes did not settle the offer")
    window.state(draft="Keep this unsent draft")
    rows = [json.loads(line) for line in log.with_name("composer-calls.jsonl").read_text().splitlines()]
    require(sum(row["method"] == "prompt.retry_with" for row in rows) == 1, "retry was sent more than once")
    window.png(out / "turn-retry-settled.png")
    held(window, out, log)
    steer_reaction(window, out)


def held(window, out, log):
    def hold(text):
        window.click("draft")
        window.ids.key("a", "Control_L")  # the earlier step left its unsent draft in place
        window.ids.type_ascii(text)
        window.ids.key("Return")
        return window.wait(lambda f: "turn-retry-send" in f["anchors"] and "turn-retry-compact" in f["anchors"]
                           and not f["state"]["running"], "the held cold send did not offer its two choices")

    hold("Pick up the old chat where we left off")
    window.png(out / "compaction-held-narrow.png")
    window.click("turn-retry-compact")
    window.wait(lambda f: "compaction-marker" in f["anchors"] and "turn-retry-send" not in f["anchors"],
                "compacting again did not mark the message")
    window.png(out / "compaction-marker-narrow.png")
    window.resize("wide")
    hold("Pick up the old chat once more")
    window.png(out / "compaction-held-wide.png")
    window.click("turn-retry-send")
    window.wait(lambda f: "turn-retry-send" not in f["anchors"], "Send anyway did not settle the hold")
    window.png(out / "compaction-sent-wide.png")
    rows = [json.loads(line) for line in log.with_name("composer-calls.jsonl").read_text().splitlines()]
    choices = [row.get("cold_compaction") for row in rows if row["method"] == "prompt.retry_with"]
    require(choices[-2:] == ["compact", "send"], f"held sends went out as {choices}")


def steer_reaction(window, out):
    thumbs = "/\U0001F44D"

    def reaction(live):
        return lambda f: any(name.startswith("message-reaction/") and name.endswith(thumbs)
                             and name.startswith("message-reaction/live") == live for name in f["anchors"])

    window.wait(lambda f: not f["state"]["running"], "the earlier turn did not settle")
    window.click("draft")
    window.ids.key("a", "Control_L")
    window.ids.type_ascii("Start the long refactor of the parser")
    window.ids.key("Return")
    window.wait(lambda f: f["state"]["running"] and f["state"]["draft"] == ""
                and ["user", "Start the long refactor of the parser"] in [list(m) for m in f["state"]["messages"]],
                "the long turn did not start")
    window.ids.type_ascii("oh and rename the module too")
    window.ids.key("Return")
    window.wait(reaction(live=True), "the follow-up was not acknowledged on its own bubble")
    window.png(out / "steer-reaction-live-wide.png")
    window.wait(lambda f: not f["state"]["running"] and reaction(live=False)(f),
                "the stored reaction did not survive the turn's end")
    messages = window.read()["state"]["messages"]
    require([text for role, text in messages if role == "user"][-1] == "oh and rename the module too",
            f"the follow-up is not the newest user message: {messages[-3:]}")
    window.png(out / "steer-reaction-stored-wide.png")
    window.resize("narrow")
    window.wait(reaction(live=False), "the reaction did not survive the narrow window")
    window.png(out / "steer-reaction-stored-narrow.png")
    # Light theme: the chip, the compaction divider and the held panel's surface read on a light page.
    window.ids.key("comma", "Control_L")
    window.state(overlay="appearance")
    window.click("appearance-light")
    window.wait(lambda f: f["state"]["shell"].get("appearance") == "Light", "Light did not apply")
    window.ids.key("Escape")
    window.ready()
    window.wait(reaction(live=False), "the reaction did not survive the light theme")
    window.png(out / "steer-reaction-light-narrow.png")
