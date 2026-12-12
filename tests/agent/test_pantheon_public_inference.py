"""Public inference has no portal recovery or billing fallback."""
from types import SimpleNamespace

import pytest


class TestNousTagsScoping:
    @pytest.mark.usefixtures("legacy_nous_policy")
    def test_tags_injected_when_provider_is_nous(self):
        import agent.auxiliary_client as aux

        kwargs = aux._build_call_kwargs(
            provider="nous",
            model="hermes-4",
            messages=[{"role": "user", "content": "hi"}],
        )

        assert kwargs["extra_body"]["tags"] == aux._nous_portal_tags()

    def test_tags_not_injected_for_non_nous_provider_when_main_is_nous(self):
        import agent.auxiliary_client as aux

        with aux.scoped_runtime_main({
            "provider": "nous", "model": "Hermes-4",
            "base_url": "https://inference-api.nousresearch.com/v1", "api_key": "nous-key",
        }):
            kwargs = aux._build_call_kwargs(
                provider="gemini",
                model="gemini-2.5-flash",
                messages=[{"role": "user", "content": "hi"}],
            )

        assert "extra_body" not in kwargs


@pytest.mark.parametrize("provider", ["nous", "auto", "custom"])
@pytest.mark.parametrize("reason", ["model_not_found", "billing", "auth"])
def test_public_nous_failure_never_recovers_through_portal(monkeypatch, provider, reason):
    from agent import auxiliary_client as aux
    from agent.auxiliary_error_policy import Failure
    from agent.error_classifier import ClassifiedError, FailoverReason
    from hermes_cli.auth_constants import DEFAULT_NOUS_INFERENCE_URL

    def unexpected_portal_recovery(*args, **kwargs):
        pytest.fail("Public API failure entered Portal recovery")

    for name in ("_refresh_nous_recommended_model", "_nous_portal_account_has_fresh_paid_access",
                 "_refresh_nous_auxiliary_client", "_refresh_provider_credentials", "_recover_provider_pool"):
        monkeypatch.setattr(aux, name, unexpected_portal_recovery)
    # The provider fallback stage is independently exercised. Keep this request on its original route.
    monkeypatch.setattr(aux, "_ladder_provider_fallback", lambda *a, **k: iter(()))
    client = SimpleNamespace(base_url=DEFAULT_NOUS_INFERENCE_URL, api_key="fixture-public-key")
    error = RuntimeError("public request failed")
    failure = Failure(error, ClassifiedError(FailoverReason(reason), should_rotate_credential=True), client=client)
    ladder = aux._aux_recovery_ladder(
        failure, client=client, kwargs={"model": "selected/model"}, task=None, async_mode=False,
        base_info=client.base_url, resolved_provider=provider, resolved_model="selected/model",
        resolved_base_url=None, resolved_api_key=None, resolved_api_mode=None, final_model="selected/model",
        max_tokens=None, main_runtime={}, route_info=None,
    )

    with pytest.raises(RuntimeError) as exc:
        next(ladder)
    assert exc.value is error


def test_explicit_public_nous_uses_selected_model_and_public_key_only(monkeypatch):
    from agent import auxiliary_client as aux
    from hermes_cli.auth_constants import DEFAULT_NOUS_INFERENCE_URL

    def unexpected_portal_read(*args, **kwargs):
        pytest.fail("Public API resolution read the Portal")

    monkeypatch.setattr(aux, "_read_nous_auth", unexpected_portal_read)
    monkeypatch.setattr(aux, "_resolve_nous_pool_runtime_api", unexpected_portal_read)
    monkeypatch.setattr(aux, "_get_aux_model_for_provider", unexpected_portal_read)

    assert "nous" not in [label for label, _ in aux._get_provider_chain()]
    assert "nous" not in aux._vision_auto_provider_order()
    with aux.aux_probe_mode():
        client, model = aux.resolve_provider_client(
            "nous", "anthropic/selected-model", explicit_api_key="fixture-public-key",
        )
        assert model == "anthropic/selected-model"
        assert client.api_key == "fixture-public-key"
        assert client.base_url == DEFAULT_NOUS_INFERENCE_URL
        assert aux.resolve_provider_client("nous") == (None, None)
