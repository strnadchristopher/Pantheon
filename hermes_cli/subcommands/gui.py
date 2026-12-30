"""``pantheon desktop`` (alias ``pantheon gui``) subcommand parser."""

from __future__ import annotations

import argparse
from typing import Callable


def build_gui_parser(subparsers, *, cmd_gui: Callable) -> None:
    """Attach the ``desktop`` subcommand to ``subparsers``."""
    gui_parser = subparsers.add_parser(
        "desktop", aliases=["gui"], help="Launch the installed Pantheon desktop client",
        description="Launch the installed Pantheon GPUI desktop client (~/.local/share/pantheon-gpui on "
            "Linux, %%LOCALAPPDATA%%\\Pantheon\\gpui on Windows). Install or update it with the "
            "install-gpui script from the fork's GitHub release; the client updates itself.")
    gui_parser.add_argument(
        "--print-path", action="store_true",
        help="Print the installed client's executable path and exit")
    gui_parser.add_argument(
        "client_args", nargs=argparse.REMAINDER,
        help="Arguments passed to the client after `--` (e.g. `pantheon desktop -- --python PATH`)")
    gui_parser.set_defaults(func=cmd_gui)
