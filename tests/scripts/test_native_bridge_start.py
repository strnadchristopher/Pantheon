"""The desktop bridge starts a missing gateway, but never one a service manager owns."""
import importlib.util
from pathlib import Path
from types import SimpleNamespace

import pytest

from hermes_cli import gateway_runtime_attach, gateway_runtime_service

BRIDGE = Path(__file__).resolve().parents[2] / "apps/desktop-gpui/scripts/gateway_bridge.py"


@pytest.mark.parametrize("state, service, starts", [
    ("absent", None, [False, True]),
    ("absent", "installed", [False]),
    ("absent", gateway_runtime_service.RuntimeStartError("service_masked"), [False]),
    ("starting", None, [False]),
])
def test_attach_starts_only_an_absent_unmanaged_gateway(monkeypatch, tmp_path, state, service, starts):
    monkeypatch.syspath_prepend(str(BRIDGE.parent))
    spec = importlib.util.spec_from_file_location("bridge_under_test", BRIDGE)
    bridge = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bridge)
    seen = []

    def attach_gateway(home, *, start, timeout):
        seen.append(start)
        return SimpleNamespace(ticket="t" if start else None, receipt=SimpleNamespace(state=state))

    def discover(home, *, deadline):
        if isinstance(service, Exception):
            raise service
        return service

    monkeypatch.setattr(gateway_runtime_attach, "attach_gateway", attach_gateway)
    monkeypatch.setattr(gateway_runtime_service, "discover_existing_gateway_service", discover)
    bridge.attach(tmp_path, False)
    assert seen == starts
