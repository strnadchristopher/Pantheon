"""A cold Remote Config read of profile B from inside profile A's scope completes."""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

from .stub_plane import INSTANCE

REPO = Path(__file__).resolve().parents[3]
CROSS_PROFILE_READ = """
import os
from pathlib import Path

from agent.runtime_scope import bind_profile_scope
from hermes_cli import auth
from hermes_cli.config_backend import get_config_backend
from hermes_constants import get_hermes_home
from hermes_scope import current_scope
from plugins.config_backends.remote import client

home = Path(os.environ["HERMES_HOME"])
first, second = home / "profiles" / "a", home / "profiles" / "b"
seen = []

def resolve():
    return f"fixture-{get_hermes_home().name}"

def request(method, profile_home, profile, *, token, **kwargs):
    assert method == "GET" and token == f"fixture-{profile_home.name}"
    seen.append(profile_home)
    return client.Response(200, {"config": {}, "profileVersion": 0, "locks": []}, None, None)

auth.resolve_nous_access_token = resolve
client.request = request

with bind_profile_scope(first, hydrate_secrets=False):
    get_config_backend()._state(second)
    assert get_hermes_home() == first
assert second in seen
assert current_scope() is None
"""


def test_cold_read_of_another_profile_inside_a_bound_scope_completes(tmp_path):
    home = tmp_path / ".hermes"
    for name in ("a", "b"):
        (home / "profiles" / name).mkdir(parents=True)
    env = {k: v for k, v in os.environ.items() if k in {"PATH", "LANG", "TZ", "TMPDIR", "PYTHONHASHSEED"}}
    env.update(HOME=str(tmp_path), HERMES_HOME=str(home), PYTHONPATH=str(REPO), PYTHONDONTWRITEBYTECODE="1",
               HERMES_CONFIG_BACKEND="remote", HERMES_CONFIG_REMOTE_URL="https://plane.example.test",
               HERMES_CONFIG_INSTANCE_ID=INSTANCE)
    result = subprocess.run([sys.executable, "-c", CROSS_PROFILE_READ], cwd=REPO, env=env,
                            capture_output=True, text=True, timeout=60, check=False)
    assert result.returncode == 0, result.stderr
