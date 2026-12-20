"""Failed text sends, explicit Yes/No, and repeated gestures on the retry control."""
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
