"""A gateway that is slow to take the person's answers, for the journeys that answer something.

While `answers-hold` exists beside the private quota log, every answer waits unanswered and all other requests are
served as usual, so a read made meanwhile still shows the question. Removing it lets the answers through, or loses
them when `answers-lost` exists. `answers-sent.json` lists each answer that reached the gateway.
"""
import json
import time

SLOW_ANSWERS = {"approval.respond", "clarify.respond", "home.attention.answer", "notifications.answer", "routines.action"}


class SlowAnswers:
    def __init__(self, log):
        self.log, self.waiting, self.sent = log, [], []

    def held(self, request):
        """True when this answer waits; `deliver` finishes it later."""
        if not self.log or request.get("method") not in SLOW_ANSWERS or request.pop("released", False):
            return False
        self.sent.append(request["method"])
        self.log.with_name("answers-sent.json").write_text(json.dumps(self.sent), encoding="utf-8")
        if not self.log.with_name("answers-hold").exists():
            return False
        self.waiting.append(request)
        return True

    def deliver(self, write, dispatch):
        """Once let go, each waiting answer is taken or lost."""
        if not self.waiting or self.log.with_name("answers-hold").exists():
            return
        lost = self.log.with_name("answers-lost")
        gone = lost.exists()
        lost.unlink(missing_ok=True)
        out, self.waiting = self.waiting, []
        for request in out:
            if gone:
                write({"jsonrpc": "2.0", "id": request["id"], "error": {"code": 4001, "message": "answer lost"}})
            else:
                dispatch({**request, "released": True})
