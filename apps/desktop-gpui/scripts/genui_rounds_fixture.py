"""Synthetic GenUI recommendation rounds (`PARITY_GENUI_ROUNDS_ONLY=1`).

All content is synthetic. `fixture rounds first` draws board 3830a5e7 (v1) and
pastes its tag. `fixture rounds update` writes v2 to the SAME address (an
update in place) and streams a reply that pastes the same tag, then holds the
turn open until a `genui-rounds-stage` file beside the private quota log says
`release`. `fixture rounds fresh` draws a different round on a NEW address.
Every board read is appended to `genui-rounds-reads.json`: a `/state` read
only happens when the client (re)loads a board, never on its timed poll.
"""
import json
import time

ROUNDS_FIRST = "3830a5e7"
ROUNDS_FRESH = "4b7e1c20"
ROUNDS = {
    "v1": ["Dispatch", "Atrium", "Inbox"],
    "v2": ["The Threshold", "Black Atrium", "Kadath"],
    "fresh": ["Carcosa", "Leng", "Ulthar"],
}


def rounds_board(title, names, version=None):
    answer = {"blocks": [{"type": "heading", "text": title},
                         {"type": "tiles", "items": [{"title": n, "note": "Synthetic suggestion"} for n in names]}]}
    if version:
        answer["version"] = version
    return answer


class GenUiRoundsLane:
    def __init__(self, fixture, quota_log):
        self.fixture = fixture
        self.stage = quota_log.with_name("genui-rounds-stage") if quota_log else None
        self.reads = quota_log.with_name("genui-rounds-reads.json") if quota_log else None
        self.boards = {}
        self.held = None
        self.phase = ""

    def read(self, path):
        """The board a GenUI REST path answers, or None when it is not this lane's."""
        address = path.removeprefix("/blocks/").removesuffix("/state")
        if address not in self.boards:
            return None
        if self.reads is not None:
            log = json.loads(self.reads.read_text()) if self.reads.exists() else []
            log.append({"path": path, "at": time.time(), "version": self.boards[address].get("version", 1)})
            self.reads.write_text(json.dumps(log))
        return {"state": {}} if path.endswith("/state") else self.boards[address]

    def submit(self, sid, text):
        """True when this lane owns the turn's reply."""
        if text == "fixture rounds first":
            self.boards[ROUNDS_FIRST] = rounds_board("Name ideas", ROUNDS["v1"])
            self.fixture.complete(sid, f'Three names for the room.\n\n::blocks{{id="{ROUNDS_FIRST}"}}')
            return True
        if text == "fixture rounds update":
            self.boards[ROUNDS_FIRST] = rounds_board("Lovecraftian name ideas", ROUNDS["v2"], version=2)
            part = f'Updated the same board with Lovecraftian names.\n\n::blocks{{id="{ROUNDS_FIRST}"}}\n'
            self.fixture.event(sid, "message.delta", {"text": part, "offset": 0})
            self.held = sid, part
            return True
        if text == "fixture rounds fresh":
            self.boards[ROUNDS_FRESH] = rounds_board("Another round", ROUNDS["fresh"])
            self.fixture.complete(sid, f'A different round, on its own board.\n\n::blocks{{id="{ROUNDS_FRESH}"}}')
            return True
        return False

    def tick(self):
        if not self.stage or not self.stage.exists():
            return
        phase = self.stage.read_text().strip()
        if phase == self.phase:
            return
        self.phase = phase
        if phase == "release" and self.held:
            (sid, part), self.held = self.held, None
            rest = "Tap a tile to keep it."
            self.fixture.event(sid, "message.delta", {"text": rest, "offset": len(part)})
            row = self.fixture.append_message(sid, "assistant", part + rest)
            self.fixture.finish_reply(sid, part + rest, "complete", row)
