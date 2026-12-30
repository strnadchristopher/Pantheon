"""PARITY_VOICEUX_ONLY=1: Settings → Voice speech-to-text rows, no past-prompt ghost text in
the composer, dictation's live words, a refused transcription's reason, Talk taking the mic from
dictation, and the Live voice meter.

Synthetic fixture only (`voiceux_fixture.py`, `voice_fixture.py`): the microphone is the fixture
recorder's steady tone and the live words are the fixture's growing partials, so this proves the
wiring and the visuals, never real speech recognition.
"""
import time

from parity_driver import apply_rect, require

READY = ["Gemini Transcribe 1", "Local Whisper"]
NOT_READY = ["Groq Whisper", "Nous Subscription", "OpenAI Whisper", "Parity Scribe (plugin)"]


def ghost(frame):
    painted = (frame["anchors"].get("composer-ghost") or {}).get("text") or {}
    return painted.get("text"), painted.get("takeable")


def attached(frame):
    """The voice bar stands on the text box: same sides, only the 1 px border between them."""
    bar, box = (apply_rect(frame["anchors"][name]) for name in ("voice-bar", "composer-input-surface"))
    require(abs(bar[0] - box[0]) <= 1 and abs(bar[2] - box[2]) <= 1 and abs(bar[3] - box[1]) <= 1,
            f"the voice bar is not attached to the text box: {bar} over {box}")


def journey(window, out, log):
    from shell_acceptance import set_appearance, walglass_theme

    private = window.observe.parent
    refuse = log.with_name("transcribe-refuse")

    def shot(name):
        window.ids.move(0, 0)
        time.sleep(0.2)
        window.png(out / name)

    def composer_rect():
        return apply_rect(window.read()["anchors"]["composer"])

    def clear():
        window.click("draft")
        window.ids.key("a", "Control_L")
        window.ids.key("BackSpace")
        window.state(draft="")

    # Settings → Voice: the backend's rows, each ready or not with its reason; a pick writes through.
    frame = window.read()
    settings = "rail-settings" if "rail-settings" in frame["anchors"] else "sidebar-settings"
    window.click(settings)
    window.state(overlay="appearance")
    window.click("settings-tab-4")
    window.state(settingsTab=4)
    frame = window.wait(lambda f: "stt-provider/Parity Scribe (plugin)" in f["anchors"],
                        "Settings → Voice did not list the backend's STT providers")
    ready = sorted(key.split("/", 1)[1] for key in frame["anchors"] if key.startswith("stt-ready/"))
    not_ready = sorted(key.split("/", 1)[1] for key in frame["anchors"] if key.startswith("stt-not-ready/"))
    require((ready, not_ready) == (READY, NOT_READY), f"STT readiness observed as {ready} / {not_ready}")
    require("stt-default-note" in frame["anchors"], "the free-by-default note is missing")
    require("stt-provider-chosen" not in frame["anchors"], "an unset provider shows a row as chosen")
    shot("voice-settings-stt.png")
    window.click("stt-provider/Gemini Transcribe 1")
    window.wait(lambda f: "stt-provider-chosen" in f["anchors"]
                and f["anchors"]["stt-provider-chosen"]["rect"]
                == f["anchors"]["stt-provider/Gemini Transcribe 1"]["rect"],
                "picking Gemini Transcribe 1 did not mark it chosen")
    shot("voice-settings-stt-picked.png")
    window.ids.key("Escape")
    window.ready()

    # Past prompts never come back as ghost text: the fixture's shared history holds "Summarize…",
    # yet typing its start shows nothing after the draft and Right takes nothing.
    clear()
    resting = composer_rect()
    window.ids.type_ascii("Summ")
    window.state(draft="Summ")
    time.sleep(1.0)
    frame = window.read()
    require(ghost(frame) == (None, None), f"a past prompt came back as ghost text: {ghost(frame)}")
    require(apply_rect(frame["anchors"]["composer"]) == resting, "typing moved the composer")
    shot("composer-no-history-ghost.png")
    window.ids.key("Right")
    time.sleep(0.3)
    window.state(draft="Summ")
    clear()
    # Dictate on: the words arrive as dim, untakeable text while the mic is live; off: they land.
    (private / "composer-mic.fixture").touch()
    window.click("composer-mic")
    window.state(composerRecording=True)
    frame = window.wait(lambda f: ghost(f) == ("Synthetic dictated text", False),
                        "dictation's live words did not stream into the composer")
    require(window.read()["state"]["draft"] == "", "live words joined the draft before dictation ended")
    require(apply_rect(frame["anchors"]["composer"]) == resting, "live words moved the composer")
    shot("dictation-live-words.png")
    window.click("composer-mic")
    window.state(draft="Synthetic dictated text", composerRecording=False, composerTranscribing=False)
    window.wait(lambda f: ghost(f) == (None, None), "live words stayed after the transcript landed")
    shot("dictation-landed.png")
    clear()

    # A refused transcription says why, where the composer reports dictation.
    refuse.touch()
    try:
        window.click("composer-mic")
        window.state(composerRecording=True)
        time.sleep(0.6)
        window.click("composer-mic")
        window.wait(lambda f: "composer-notice" in f["anchors"] and not f["state"]["composerTranscribing"],
                    "a refused transcription showed no notice")
        require(window.read()["state"]["draft"] == "", "a refused transcription changed the draft")
        shot("dictation-refused.png")
    finally:
        refuse.unlink(missing_ok=True)

    # Talk while dictating lands its words and immediately starts a call.
    window.click("composer-mic")
    window.state(composerRecording=True)
    window.wait(lambda f: ghost(f)[0] is not None, "live words did not start before Talk")
    mic = private / "voice-mic.fixture"
    mic.write_text("speak", encoding="utf-8")
    (log.with_name("live-voice-refuse")).touch()
    window.click("voice-toggle")
    frame = window.wait(lambda f: "voice-retry" in f["anchors"], "one-click Talk did not report the refused call")
    require(frame["state"]["draft"] == "Synthetic dictated text" and not frame["state"]["composerRecording"],
            "Talk did not land the dictated words before the call")
    require("voice-confirm" not in frame["anchors"], "Talk offered another provider choice")
    gone = lambda f: "voice-bar" not in f["anchors"]

    def refused():
        (log.with_name("live-voice-refuse")).touch()
        window.click("voice-toggle")
        return window.wait(lambda f: "voice-retry" in f["anchors"], "the refused call made no offer")

    # Left alone it slides out, the pointer holds it, and the cross sends it off at once.
    window.ids.move(0, 0)
    time.sleep(11)
    window.wait(gone, "the reconnect offer stayed")
    left, top, _, bottom = apply_rect(refused()["anchors"]["voice-failure"])
    window.ids.move_in_client(window.window, round(left + 60), round((top + bottom) / 2))
    time.sleep(12)
    require("voice-retry" in window.read()["anchors"], "the offer left under the pointer")
    window.click("voice-dismiss")
    window.wait(gone, "Dismiss left the offer")

    looks = (("light", lambda: set_appearance(window, "Light")), ("glass", lambda: walglass_theme(window, out, True)),
             ("dark", lambda: walglass_theme(window, out, False)))
    for look, wear in looks:
        wear()
        frame = refused()
        shot(f"voice-connection-failure-{look}.png")
        attached(frame)
        if look != "dark":
            window.click("voice-dismiss")
            window.wait(gone, "Dismiss left the offer")

    # One press starts the engine picked by the gateway and the meter follows the microphone.
    window.click("voice-retry")
    window.wait(lambda f: "voice-mic-level" in f["anchors"] and "voice-end" in f["anchors"],
                "the Live voice panel has no microphone meter")
    for index, (look, wear) in enumerate(looks):
        if index:
            window.click("voice-toggle")
            window.wait(lambda f: "voice-mic-level" in f["anchors"], "Live voice did not start again")
        time.sleep(0.5)
        attached(window.read())
        shot(f"voice-call-meter-{looks[index - 1][0]}.png")
        window.click("voice-end")
        window.wait(gone, "hanging up left a bar")
        wear()
    walglass_theme(window, out, False)
    mic.write_text("quiet", encoding="utf-8")
    require(window.read()["state"]["draft"] == "Synthetic dictated text", "the call cleared the dictated draft")
    clear()
    # Up in an empty composer brings the last sent message back as real text, never as a ghost.
    window.ids.type_ascii("Summarize the fixture result")
    window.ids.key("Return")
    window.wait(lambda f: f["state"]["session"] and not f["state"]["running"]
                and not f["state"]["refreshing"] and f["state"]["draft"] == "",
                "the prompt used for the recall check did not settle")
    window.click("draft")
    window.ids.key("Up")
    window.state(draft="Summarize the fixture result")
    require(ghost(window.read()) == (None, None), "Up showed the earlier message as ghost text")
    clear()


    print("GPUI voice UX: STT rows, no past prompts, dictation hand-off, one-click voice, and retry passed", flush=True)
