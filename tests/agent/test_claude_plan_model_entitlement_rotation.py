"""A Claude plan that lacks the requested model moves the turn to a login whose plan has it.

Fable on a Team standard seat (or Pro) with no usage credits comes back as a 429 "Usage credits are
required for this model". That is a plan property, not a throttle: retrying the same login only
repeats it. It must bench (login, model) and hand the turn to the next pooled login, while other
models keep using the first login.
"""
import json
import time
import types
from unittest.mock import MagicMock

import pytest

from agent.agent_runtime_helpers import recover_with_credential_pool
from agent.error_classifier import FailoverReason, classify_api_error

PROVIDER = "claude-subscription-directsdk-experimental"
MODEL = "claude-fable-5-2[1m]"
OTHER_MODEL = "claude-opus-5-5[1m]"
LOGINS = ("claude-config-dir:/home/u/.claude-team", "claude-config-dir:/home/u/.claude-max")
# The plugin's ClaudeAPIError text, verbatim from a live refusal (request id shortened).
REFUSAL = ("Incomplete upstream response (first upstream attempt: status 429, capture incomplete, native retries "
           "denied: 0, upstream said: Usage credits are required for this model.): You're out of usage credits. "
           "Switch to another model to continue. (request_id=req_x)")


class _Err(Exception):
    def __init__(self, status, message):
        self.status_code = status
        self.body = None
        super().__init__(message)


@pytest.fixture
def pool(tmp_path, monkeypatch):
    root = tmp_path / "hermes-root"
    root.mkdir()
    (tmp_path / "fakehome").mkdir()
    monkeypatch.setenv("HOME", str(tmp_path / "fakehome"))
    monkeypatch.setenv("HERMES_HOME", str(root))
    import hermes_constants
    hermes_constants._default_hermes_root_memo = None  # type: ignore[attr-defined]
    (root / "auth.json").write_text(json.dumps({"credential_pool": {PROVIDER: [
        {"id": f"cred-{i}", "label": f"login-{i}", "auth_type": "api_key", "priority": i,
         "source": "manual:claude_config_dir", "access_token": key}
        for i, key in enumerate(LOGINS)
    ]}}))
    from agent.credential_pool import load_pool
    return load_pool(PROVIDER)


@pytest.mark.parametrize("status", [429, 400])
def test_usage_credits_refusal_is_model_entitlement(status):
    verdict = classify_api_error(_Err(status, REFUSAL), provider=PROVIDER, model=MODEL)
    assert verdict.reason == FailoverReason.model_entitlement
    assert verdict.should_rotate_credential and not verdict.retryable


def test_plain_claude_throttle_stays_rate_limit():
    verdict = classify_api_error(_Err(429, "Rate limit exceeded, please slow down"), provider=PROVIDER, model=MODEL)
    assert verdict.reason == FailoverReason.rate_limit


def test_refusal_moves_only_that_model_to_the_next_login(pool):
    verdict = classify_api_error(_Err(429, REFUSAL), provider=PROVIDER, model=MODEL)
    assert pool.select(model=MODEL).id == "cred-0"
    agent = types.SimpleNamespace(
        provider=PROVIDER, model=MODEL, base_url=f"process://{PROVIDER}",
        api_key=LOGINS[0], _credential_pool=pool, _credential_pool_entry_id="cred-0",
        _swap_credential=MagicMock(return_value=True),
    )
    assert recover_with_credential_pool(
        agent, status_code=429, has_retried_429=False, classified_reason=verdict.reason,
    ) == (True, False)
    agent._swap_credential.assert_called_once()
    assert agent._swap_credential.call_args.args[0].id == "cred-1"
    first = pool.entries()[0]
    assert first.last_status is None  # the first login stays healthy for every other model
    assert set(first.model_cooldowns) == {MODEL}
    assert first.model_cooldowns[MODEL] > time.time() + 24 * 3600
    assert pool.select(model=MODEL).id == "cred-1"
    assert pool.select(model=OTHER_MODEL).id == "cred-0"
