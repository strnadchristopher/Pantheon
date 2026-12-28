"""The user's Windows computer: its driver takes named pipes and drive paths, Git Bash takes ``/c/...``."""
import pytest

from tools.computer_use.cua_backend_device import DeviceCuaBackend


class _Shell:
    """The user's computer's shell: records each script and answers as a driver that is already up."""

    def __init__(self):
        self.scripts = []

    def execute(self, script, **kwargs):
        self.scripts.append((script, kwargs["cwd"]))
        return {"output": "{}", "returncode": 0}

    def can_run_unasked(self):
        return True

    def fetch_file(self, remote_path, local_dest, *, max_bytes):
        self.fetched = remote_path
        local_dest.write_bytes(b"")


@pytest.mark.parametrize(("device_os", "temp", "socket", "shots"), [
    ("windows", "/c/Users/me/AppData/Local/Temp", "\\\\.\\pipe\\hcua-", "C:/Users/me/AppData/Local/Temp/"),
    ("linux", "/var/me", "/var/me/hcua-", "/var/me/"),
])
def test_the_driver_gets_the_socket_and_paths_its_system_takes(device_os, temp, socket, shots):
    shell = _Shell()
    session = DeviceCuaBackend(lambda: shell, temp, "standard", device_os)._session
    session.start()
    session.call_tool("get_window_state", {"pid": 1, "window_id": 2})
    drives = [script for script, _ in shell.scripts if "cua-driver" in script]
    assert drives and all(f"--socket {q}{socket}" in s for s in drives for q in ["'" if device_os == "windows" else ""])
    assert shell.fetched.startswith(shots)
    # The heartbeat and log are the shell's files, never beside a pipe.
    assert f"touch {temp}/hcua-" in shell.scripts[0][0]
