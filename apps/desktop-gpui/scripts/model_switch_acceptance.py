"""Verify guarded model changes and the compact-before-send sequence in GPUI."""

import json


def journey(window, out, log):
    draft = "Continue with the new model"
    window.click("model-pill")
    window.state(overlay="model-picker")
    window.click("model-option-Mock Model")
    window.state(overlay=None, composerModel="mock-model")
    window.click("draft")
    window.ids.type_ascii("Seed a conversation for model switching")
    window.ids.key("Return")
    window.wait(lambda f: f["state"]["session"] and not f["state"]["running"] and not f["state"]["draft"],
                "conversation did not settle")
    window.click("draft")
    window.ids.type_ascii(draft)
    window.state(draft=draft)

    def choose(label):
        window.click("model-pill")
        window.state(overlay="model-picker")
        window.click("model-option-" + label)
        window.wait(lambda f: "model-confirmation" in f["anchors"], f"{label} warning did not appear")
        window.state(draft=draft, composerModel="mock-model")

    def calls():
        return [json.loads(line) for line in log.with_name("composer-calls.jsonl").read_text().splitlines()]

    choose("Wide Model")
    window.png(out / "model-switch-uncached-warning.png")
    window.click("model-confirm-cancel")
    window.wait(lambda f: "model-confirmation" not in f["anchors"], "cancel did not close the warning")

    choose("Second Model")
    window.wait(lambda f: all("model-confirm-" + action in f["anchors"] for action in ("cancel", "send", "compact")),
                "the warning did not show all three actions")
    window.png(out / "model-switch-context-warning.png")
    gate = log.with_name("model-compaction.hold")
    gate.touch()
    try:
        window.click("model-confirm-compact")
        window.wait(lambda f: "model-compacting" in f["anchors"], "compression progress did not appear")
        window.state(draft=draft, composerModel="mock-model")
        window.png(out / "model-switch-compacting.png")
        window.ids.key("Return")
        assert not any(call.get("text") == draft for call in calls()), "prompt escaped the compression gate"
    finally:
        gate.unlink()
    window.wait(lambda f: "model-confirmation" not in f["anchors"] and "composer-notice" in f["anchors"],
                "failed compression did not show an error")
    window.state(draft=draft, composerModel="mock-model")
    window.png(out / "model-switch-compaction-failed.png")
    assert not any(call.get("text") == draft for call in calls()), "failed compression sent the draft"

    choose("Second Model")
    window.click("model-confirm-compact")
    window.state(draft="", composerModel="second-model")
    window.wait(lambda f: not f["state"]["running"] and any(call.get("text") == draft for call in calls()),
                "compressed draft did not send and settle")
    relevant = [call for call in calls() if call.get("operation") in ("model", "compress")
                or call.get("text") == draft]
    assert [(call.get("operation"), call.get("model")) for call in relevant] == [
        ("model", "wide-model"), ("model", "second-model"), ("compress", None),
        ("model", "second-model"), ("compress", None), ("model", "second-model"),
        (None, "second-model"),
    ], relevant
    print("GPUI model-switch confirmation, compression failure and compact-before-send verified", flush=True)
