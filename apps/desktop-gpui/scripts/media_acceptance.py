"""Picker and paste coverage for real synthetic media and a model's pre-send fallback."""
import json
import subprocess
import sys
import wave

from parity_driver import require


def journey(window, out, log):
    private = window.observe.parent
    audio = private / "Launch cue.wav"
    video = private / "Build preview.mp4"
    with wave.open(str(audio), "wb") as wav:
        wav.setparams((1, 2, 16000, 0, "NONE", "not compressed"))
        wav.writeframes(bytes(2 * 16000 * 2))
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-f", "lavfi", "-i",
                    "color=c=0x526d82:s=160x90:r=10:d=2", "-pix_fmt", "yuv420p", str(video)],
                   check=True, timeout=15)

    def chips(frame):
        return frame["state"]["composerAttachments"]

    (private / "composer-files.json").write_text(json.dumps([str(video)]), encoding="utf-8")
    window.click("composer-attach")
    frame = window.wait(lambda f: len(chips(f)) == 1 and chips(f)[0]["ready"]
                        and "composer-media-guidance" in f["anchors"],
                        "video did not stage and warn about the fallback before sending")
    require(chips(frame)[0]["thumbnail"] and chips(frame)[0]["duration_s"] == 2,
            f"video thumbnail or length is missing: {chips(frame)}")

    owner = subprocess.Popen([sys.executable, "-B", __file__, "--clipboard"],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        owner.stdin.write(audio.as_uri().encode())
        owner.stdin.close()
        require(owner.stdout.readline() == b"ready\n", "the private clipboard owner did not start")
        window.click("draft")
        window.ids.key("v", "Control_L")
        frame = window.wait(lambda f: len(chips(f)) == 2 and all(c["ready"] for c in chips(f)),
                            "pasting a local file URI did not stage audio")
        require(chips(frame)[1]["duration_s"] == 2, "audio duration is missing")
    finally:
        owner.terminate()
        owner.wait(timeout=5)

    # A hostile attachment cannot hide an empty payload behind a media extension.
    empty = private / "Empty clip.mp4"
    empty.touch()
    (private / "composer-files.json").write_text(json.dumps([str(empty)]), encoding="utf-8")
    window.click("composer-attach")
    frame = window.wait(lambda f: len(chips(f)) == 3 and chips(f)[-1]["error"],
                        "an empty file did not report a local error")
    failed = chips(frame)[-1]
    window.click(f"composer-attachment-remove/{failed['tile']}-{failed['id']}")
    window.wait(lambda f: len(chips(f)) == 2 and all(c["ready"] for c in chips(f)),
                "a bad attachment could not be removed without losing the ready ones")
    window.png(out / "media-composer.png")
    window.resize("narrow")
    window.png(out / "media-composer-narrow.png")
    window.click("draft")
    window.ids.type_ascii("Review these clips")
    window.ids.key("Return")
    sent = log.with_name("sent-media.json")
    window.wait(lambda _: sent.exists(), "the media prompt did not reach the fixture gateway")
    attachments = json.loads(sent.read_text(encoding="utf-8"))
    require({item["mime"] for item in attachments} == {"audio/wav", "video/mp4"},
            f"the prompt lost its media attachment types: {attachments}")


if __name__ == "__main__" and sys.argv[1:] == ["--clipboard"]:
    from pane_paste_acceptance import clipboard_bytes
    clipboard_bytes("UTF8_STRING")
