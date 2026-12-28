"""Synthetic vault, password managers and API keys (`PARITY_CREDENTIALS_ONLY=1`). Every value is invented.

Speaks `vault.*` (tui_gateway/methods_vault.py) and `/api/env` (hermes_cli/web_routers/config_env.py). A write
is checked against what the journey says it typed and answered with metadata; the values are kept in memory
only. The `credentials` file beside the quota log makes the next calls fail (`refuse`) or answer as a gateway
without a vault (`older`).
"""
import os

# The journey types these; `check_nothing_kept` looks for them in everything the app and fixture wrote.
PASSWORD = "fake-pass-canary-1"
NEW_PASSWORD = "fake-pass-canary-2"
MASTER = "fake-master-canary-3"
API_KEY = "fake-key-canary-4"
STORED_KEY = "fake-stored-canary-5"
CARD = "4000000000000002"
SECRETS = (PASSWORD, NEW_PASSWORD, MASTER, API_KEY, STORED_KEY, CARD)


def credentials_enabled():
    return os.environ.get("PARITY_CREDENTIALS_ONLY") == "1"


class CredentialsLane:
    def __init__(self, quota_log):
        self.on = credentials_enabled()
        self.fault = quota_log.with_name("credentials") if quota_log else None
        self.next = 1
        self.items = {}
        self.sources = {"onepassword": {"display_name": "1Password", "enabled": True, "unlocked": False, "installed": True},
                        "bitwarden": {"display_name": "Bitwarden", "enabled": False, "unlocked": False, "installed": False}}
        self.keys = {"SYNTHETIC_SEARCH_API_KEY": STORED_KEY}

    def refuse(self, method):
        fault = self.fault.read_text() if self.fault and self.fault.exists() else ""
        if fault == "older" and method.startswith("vault."):
            error = ValueError("unknown_method")
            error.rpc_error = {"code": -32601, "message": f"unknown method: {method}", "data": {"reason": "unknown_method"}}
            raise error
        if fault == "refuse":
            raise ValueError("vault_unavailable")

    def request(self, method, p):
        if not self.on or not method.startswith("vault."):
            return None
        self.refuse(method)
        return getattr(self, method.replace("vault.", "vault_").replace(".", "_"))(p)

    def vault_list(self, p):
        rows = [{key: value for key, value in item.items() if key != "secret"} for item in self.items.values()]
        if self.sources["onepassword"]["unlocked"]:
            rows.append({"id": "op_1", "kind": "login", "label": "Synthetic bank", "origin": "https://bank.example.test",
                         "identifier": "sam@example.test", "identifier_type": "email", "created_at": "", "backend": "onepassword"})
        return {"items": rows}

    def vault_sources(self, p):
        local = {"name": "local", "display_name": "Hermes vault", "enabled": True, "needs_unlock": False,
                 "unlocked": True, "installed": True}
        return {"sources": [local, *({"name": name, "needs_unlock": True, **row} for name, row in self.sources.items())]}

    def save(self, item_id, p, kind, stored):
        secret = {key: value for key, value in {**stored, **p["secret"]}.items() if value}
        item = {"id": item_id, "kind": kind, "label": p["label"], "origin": p["origin"], "created_at": "2026-01-01",
                "backend": "local", "secret": secret}
        if kind == "login":
            item.update(identifier=secret["identifier"], identifier_type=secret["identifier_type"],
                        has_otp="otp_secret" in secret)
        self.items[item_id] = item
        return {"id": item_id}

    def vault_add(self, p):
        if set(p) != {"kind", "label", "origin", "secret"}:
            raise ValueError("invalid_params")
        expected = {"login": ("password", PASSWORD), "payment": ("card_number", CARD)}.get(p["kind"])
        if expected and p["secret"][expected[0]] != expected[1]:
            raise ValueError("invalid_params")
        self.next += 1
        return self.save(f"vault_{self.next}", p, p["kind"], {})

    def vault_update(self, p):
        if set(p) != {"id", "label", "origin", "secret"} or p["secret"].get("password", NEW_PASSWORD) != NEW_PASSWORD:
            raise ValueError("invalid_params")
        item = self.items[p["id"]]
        return self.save(p["id"], p, item["kind"], item["secret"])

    def vault_remove(self, p):
        return {"removed": self.items.pop(p["id"], None) is not None}

    def vault_source_set(self, p):
        self.sources[p["name"]].update(enabled=p["enabled"], unlocked=False)
        return {"name": p["name"], "enabled": p["enabled"]}

    def vault_unlock(self, p):
        if p["password"] != MASTER:
            raise ValueError("unlock_failed")
        self.sources[p["name"]]["unlocked"] = True
        return {"name": p["name"], "unlocked": True}

    def vault_lock(self, p):
        self.sources[p["name"]]["unlocked"] = False
        return {"locked": True}

    def http(self, verb, route, p):
        """An `/api/env` answer, or None when the request isn't one."""
        if not self.on or not route.startswith("/api/env"):
            return None
        self.refuse(route)
        if verb == "http_get":
            known = {"SYNTHETIC_SEARCH_API_KEY": "Web search", "SYNTHETIC_IMAGE_API_KEY": "Image generation"}
            return {name: {"is_set": name in self.keys, "redacted_value": None, "description": known.get(name, ""),
                           "category": "tool", "channel_managed": False} for name in {**known, **self.keys}}
        if verb == "http_put":
            if p["value"] != API_KEY:
                raise ValueError("http_400")
            self.keys[p["key"]] = p["value"]
            return {"ok": True}
        if verb == "http_delete":
            self.keys.pop(p["key"])
            return {"ok": True, "found": True}
        return {"key": p["key"], "value": self.keys[p["key"]]}
