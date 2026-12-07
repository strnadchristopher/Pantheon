"""Loopback WebSocket fixture with a held reconnect and in-memory sessions."""
import json
import os
from pathlib import Path
import socket
import sys
import time

from websockets.exceptions import ConnectionClosed
from websockets.sync.server import serve

import fixture


def main(directory):
    os.environ["HERMES_GPUI_PARITY_FIXTURE"] = "1"
    gateway = fixture.Fixture(first_run=False)
    dials = 0
    opened = 0

    def handshake(connection, request):
        nonlocal dials
        dials += 1
        if dials > 1:
            (directory / "dial-held").touch()
            deadline = time.monotonic() + 15
            while not (directory / "release").exists() and time.monotonic() < deadline:
                time.sleep(0.03)

    def handle(connection):
        nonlocal opened
        opened += 1
        this_socket = opened
        (directory / f"connected-{this_socket}").touch()
        frames = []
        fixture.write = frames.append
        try:
            while True:
                if this_socket == 1 and (directory / "drop").exists():
                    connection.socket.shutdown(socket.SHUT_RDWR)
                    (directory / "dropped").touch()
                    return
                try:
                    request = connection.recv(timeout=0.05)
                except TimeoutError:
                    continue
                fixture.dispatch(gateway, json.loads(request))
                for frame in frames:
                    connection.send(json.dumps(frame))
                frames.clear()
        except ConnectionClosed:
            return

    with serve(handle, "127.0.0.1", 0, process_request=handshake, close_timeout=1) as server:
        (directory / "port").write_text(str(server.socket.getsockname()[1]))
        server.serve_forever()


if __name__ == "__main__":
    main(Path(sys.argv[1]))
