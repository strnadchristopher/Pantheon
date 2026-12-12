"""Opt-in legacy service policy for mocked provider contracts."""
import pytest


@pytest.fixture
def legacy_nous_policy(monkeypatch):
    """Enable the inherited client only for a test using mocked Portal behavior."""
    from hermes_cli import auth_nous

    monkeypatch.setattr(auth_nous, "NOUS_DISTRIBUTION_POLICY", auth_nous.NousDistributionPolicy(
        oauth_client_ids=frozenset({auth_nous.DEFAULT_NOUS_CLIENT_ID}),
        allow_guests=True,
        portal_inference=True,
    ))
