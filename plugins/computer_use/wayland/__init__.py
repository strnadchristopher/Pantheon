"""Built-in ``wayland`` computer-use provider: Hyprland, grim and virtual input (:mod:`tools.computer_use.wayland_backend`)."""

from __future__ import annotations

import shutil
import sys
from typing import Any

from tools.computer_use.backend import ComputerUseBackend, ComputerUseProvider


class WaylandProvider(ComputerUseProvider):
    name = "wayland"
    display_name = "Native Wayland (Hyprland)"

    @staticmethod
    def _config() -> dict[str, Any]:
        from hermes_cli.config import load_config_readonly
        return (load_config_readonly() or {}).get("computer_use") or {}

    def create_backend(self, *, permission_mode: str) -> ComputerUseBackend:
        config = self._config()
        wayland = config.get("wayland") or {}
        options = {"max_dimension": int(config.get("max_image_dimension", 1456)),
                   "stop_key": str(wayland.get("stop_key") or "SUPER+SHIFT+ESCAPE")}
        if host := str(wayland.get("host") or "").strip():
            from tools.computer_use.wayland_remote import RemoteWaylandBackend
            return RemoteWaylandBackend(host, **options)
        from tools.computer_use.wayland_backend import WaylandBackend
        return WaylandBackend(**options)

    def is_available(self) -> bool:
        if str((self._config().get("wayland") or {}).get("host") or "").strip():
            return shutil.which("ssh") is not None  # the host itself is only contacted when a call needs it
        if sys.platform != "linux":
            return False
        from tools.computer_use.wayland_backend import is_supported
        return is_supported()


def register(ctx):
    ctx.register_computer_use_provider(WaylandProvider())
