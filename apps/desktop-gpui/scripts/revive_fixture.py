"""Synthetic producer for the composer's predicted next prompt (`PARITY_REVIVE_ONLY=1`). All content
is synthetic.

- `session.suggest_next`: one short guess per settled reply, echoing `after`. Flag files beside the
  private quota log: `suggest-unknown` answers as an owner without the method; `suggest-none` answers
  with no guess.

Every request it answers is appended to `revive-calls.jsonl` beside the quota log.
"""
import json
import os


class ReviveLane:
    def __init__(self, fixture, log_path):
        self.fixture = fixture
        self.on = os.environ.get("PARITY_REVIVE_ONLY") == "1"
        self.flags = log_path.parent if log_path else None
        self.calls = log_path.with_name("revive-calls.jsonl") if log_path else None

    def flag(self, name, keep=False):
        path = self.flags / name if self.flags else None
        if path is not None and path.exists():
            if not keep:
                path.unlink()
            return True
        return False

    def log(self, method, params):
        if self.calls is not None:
            with self.calls.open("a", encoding="utf-8") as stream:
                stream.write(json.dumps({"method": method, "params": params}) + "\n")

    def capabilities(self):
        return []

    def request(self, method, p):
        if not self.on or method != "session.suggest_next":
            return None
        self.log(method, p)
        return self.suggest(method, p)

    # ── next prompt ───────────────────────────────────────────────────────────────────────────

    def suggest(self, method, p):
        if self.flag("suggest-unknown", keep=True):
            # The owner's own verdict for a method it does not serve (gateway/session_controls.py).
            class UnknownMethod(ValueError):
                rpc_error: dict[str, object]

            error = UnknownMethod("unknown_method")
            error.rpc_error = {"code": -32601,
                               "message": f"unknown method: {method} — not available on this Hermes backend",
                               "data": {"reason": "unknown_method"}}
            raise error
        sid, after = p.get("session_id"), p.get("after")
        if not isinstance(after, str) or sid not in self.fixture.sessions:
            raise ValueError("invalid_params")
        guess = None if self.flag("suggest-none") else "Ship the synthetic notes"
        return {"session_id": sid, "after": after, "suggestion": guess}
