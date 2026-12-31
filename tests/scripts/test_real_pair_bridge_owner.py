"""The real-pair run's gateway is the journey's: the client never starts another while it is down."""
import os
from pathlib import Path
import subprocess
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "apps/desktop-gpui/scripts"


@pytest.mark.platforms("linux")
def test_the_bridge_sees_an_owned_gateway_during_an_outage(tmp_path):
    bridge = tmp_path / "bridge.py"
    real = (SCRIPTS / "gateway_bridge.py").read_text().split('if __name__ == "__main__":')[0]
    bridge.write_text(real + "\nimport os\nprint(sys.argv[1:], unmanaged(Path(os.environ['HERMES_HOME'])))\n")
    home = tmp_path / "home"
    home.mkdir()
    fixture = b"pass\n"
    env = {**os.environ, "HOME": str(tmp_path), "HERMES_HOME": str(home), "REAL_PAIR_PYTHON": sys.executable,
           "REAL_PAIR_TREE": os.pathsep.join((str(ROOT), str(SCRIPTS))), "REAL_PAIR_BRIDGE": str(bridge)}
    env.pop("REAL_PAIR_WIRE_DIR", None)
    ran = subprocess.run([sys.executable, str(SCRIPTS / "real_pair_bridge.py"), "-c", f"read({len(fixture)})"],
                         input=fixture, capture_output=True, env=env, timeout=60, check=False)
    assert ran.stdout.decode().strip() == "['--attach'] False", ran.stderr.decode()
