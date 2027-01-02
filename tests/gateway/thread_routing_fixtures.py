"""An isolated subscription fixture for gateway ingress tests; never probe an account."""
import json
from types import SimpleNamespace

from hermes_cli import fork_subscriptions as subscriptions


def seed_thread_subscription(home, monkeypatch):
    seat = 'claude-1'
    path = home / seat
    path.mkdir()
    config_path = home / 'config.yaml'
    original = config_path.read_text() if config_path.is_file() else '{}'
    config = {'fork_subscriptions': {'enabled': True, 'accounts': {
        seat: {'directory': str(path), 'identity_sha256': subscriptions.identity_hash(seat)},
    }}}
    # Ingress fixtures execute a stub, but still exercise the canonical routing and receipt.
    config_path.write_text(json.dumps(config))
    # These gateway fixtures stub the config loader; let its real consumers see the test binding.
    from gateway import run
    load = run._load_gateway_config
    enabled = True

    def load_bound(*args, **kwargs):
        loaded = load(*args, **kwargs)
        return {**loaded, **config} if enabled else loaded

    monkeypatch.setattr(run, '_load_gateway_config', load_bound)
    offered = {seat: ['claude-sonnet-5-6[1m]', subscriptions.OPUS + '[1m]']}
    monkeypatch.setattr(subscriptions, '_cached_catalog', lambda *args, **kwargs: SimpleNamespace(verified_models=offered))
    row = subscriptions._row(seat, 1000, subscriptions._window(10), subscriptions._window(10))
    row['extra_usage_enabled'] = False
    data = subscriptions._with_age({'accounts': [row]}, 1000)
    monkeypatch.setattr(subscriptions, 'summary', lambda cfg, **kwargs: subscriptions.QuotaSummary(data, subscriptions.bindings(cfg)))

    def restore():
        nonlocal enabled
        enabled = False
        config_path.write_text(original)

    return restore
