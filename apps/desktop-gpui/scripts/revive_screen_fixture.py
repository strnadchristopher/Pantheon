"""Loopback-only WebSocket/RFB peer for the revive journey. Pixels and input are synthetic."""

import base64
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import secrets
import select
import struct
import threading
import time
from urllib.parse import parse_qs, urlsplit
import zlib

SCREEN_WIDTH, SCREEN_HEIGHT = 1920, 1080
SCREEN_FORMAT = bytes((32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0))
SCREEN_COLORS = ((40, 64, 224), (82, 190, 52), (228, 115, 45), (38, 200, 220))


class SyntheticScreen:
    def __init__(self, lane):
        self.lane = lane
        self.lock = threading.RLock()
        self.tickets = {}
        server = ThreadingHTTPServer(("127.0.0.1", 0), SyntheticScreenSocket)
        server.screen = self
        self.origin = f"http://127.0.0.1:{server.server_port}"
        # health: allow HX012 -- stdlib subprocess fixture has no Hermes profile ContextVars
        threading.Thread(target=server.serve_forever, daemon=True).start()

    def ticket(self, viewer):
        with self.lock:
            now = time.monotonic()
            self.tickets = {key: item for key, item in self.tickets.items() if item[1] >= now}
            token = secrets.token_urlsafe(24)
            self.tickets[token] = viewer, now + 30
            return token

    def redeem(self, token):
        with self.lock:
            viewer, expires = self.tickets.pop(token, (None, 0))
            return viewer if time.monotonic() <= expires else None

    def revision(self):
        path = self.lane.flags / "screen-revision" if self.lane.flags else None
        return int(path.read_text(encoding="ascii")) if path and path.exists() else 0

    @staticmethod
    def frame(revision, zlib_stream):
        # Four unequal colors make a reflected, stretched or cropped render obvious.
        count_x, count_y = (SCREEN_WIDTH + 63) // 64, (SCREEN_HEIGHT + 63) // 64
        tiles = bytearray()
        for row in range(count_y):
            for col in range(count_x):
                quadrant = int(col >= count_x // 2) + 2 * int(row >= count_y // 2)
                tiles.extend((1, *SCREEN_COLORS[(quadrant + revision) % len(SCREEN_COLORS)]))
        compressed = zlib_stream.compress(tiles) + zlib_stream.flush(zlib.Z_SYNC_FLUSH)
        return struct.pack("!BBHHHHHiI", 0, 0, 1, 0, 0, SCREEN_WIDTH, SCREEN_HEIGHT, 16, len(compressed)) + compressed


class SyntheticScreenSocket(BaseHTTPRequestHandler):
    rbufsize = 0  # select() below must see every unread byte
    protocol_version = "HTTP/1.1"

    def log_message(self, *_args):
        pass  # No ticket URLs in acceptance logs.

    def do_GET(self):
        self.close_connection = True
        url = urlsplit(self.path)
        if url.path != "/api/display/ws" or self.headers.get("Upgrade", "").lower() != "websocket":
            self.send_error(404)
            return
        key = self.headers.get("Sec-WebSocket-Key")
        if not key:
            self.send_error(400)
            return
        accept = hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode("ascii"),
                              usedforsecurity=False).digest()
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", base64.b64encode(accept).decode("ascii"))
        self.end_headers()
        screen = self.server.screen
        viewer = screen.redeem(parse_qs(url.query).get("display_ticket", [""])[0])
        if viewer is None:
            self.send_frame(struct.pack("!H", 4401), opcode=8)
            return
        try:
            self.rfb(screen, viewer)
        except (ConnectionError, EOFError, OSError):
            pass  # An abnormal close keeps the lease.
        finally:
            screen.lane.log("fixture.screen.closed", {"viewer": viewer})

    def send_frame(self, data, opcode=2):
        head = bytes((0x80 | opcode, len(data))) if len(data) < 126 else struct.pack("!BBH", 0x80 | opcode, 126, len(data))
        self.wfile.write(head + data)

    def exact(self, length):
        data = bytearray()
        while len(data) < length:
            chunk = self.rfile.read(length - len(data))
            if not chunk:
                raise EOFError
            data.extend(chunk)
        return data

    def receive_frame(self):
        op, size = self.exact(2)
        if not size & 0x80 or not op & 0x80:
            raise ConnectionError("expected one masked client frame")
        size &= 0x7f
        if size == 126:
            size = struct.unpack("!H", self.exact(2))[0]
        if size == 127:
            raise ConnectionError("fixture frame too large")
        mask = self.exact(4)
        data = self.exact(size)
        return op & 0xf, bytes(byte ^ mask[index % 4] for index, byte in enumerate(data))

    def rfb(self, screen, viewer):
        lane = screen.lane
        for message, expected in (
            (b"RFB 003.008\n", b"RFB 003.008\n"),
            (b"\x01\x01", b"\x01"),
            (bytes(4), b"\x01"),
        ):
            self.send_frame(message)
            if self.receive_frame() != (2, expected):
                return
        self.send_frame(struct.pack("!HH", SCREEN_WIDTH, SCREEN_HEIGHT) + SCREEN_FORMAT
                        + struct.pack("!I", 9) + b"Synthetic")
        lane.log("fixture.screen.open", {"viewer": viewer})
        zlib_stream = zlib.compressobj()
        revision_sent = None
        update_requested = False
        while not lane.flag("screen-drop"):
            revision = screen.revision()
            if update_requested and revision != revision_sent:
                packet = screen.frame(revision, zlib_stream)
                # Cut through the RFB rectangle header.
                self.send_frame(packet[:11])
                self.send_frame(packet[11:])
                lane.log("fixture.screen.frame", {"revision": revision, "viewer": viewer})
                revision_sent, update_requested = revision, False
            if not select.select([self.connection], [], [], 0.05)[0]:
                continue
            opcode, data = self.receive_frame()
            if opcode == 8:
                # Do not release here: the native viewer must return control through its lease RPC.
                self.send_frame(data, opcode=8)
                return
            if opcode == 9:
                self.send_frame(data, opcode=10)
                continue
            if opcode != 2:
                return
            for kind, message in self.messages(data):
                if kind == 3:
                    update_requested = True
                if kind in (4, 5):
                    self.input(lane, viewer, kind, message)

    @staticmethod
    def messages(data):
        while data:
            kind = data[0]
            size = 4 + 4 * struct.unpack_from("!H", data, 2)[0] if kind == 2 else {0: 20, 3: 10, 4: 8, 5: 6}[kind]
            if len(data) < size:
                raise ConnectionError("partial client command")
            yield kind, data[:size]
            data = data[size:]

    @staticmethod
    def input(lane, viewer, kind, message):
        with lane.screen.lock:
            allowed = lane.holder == viewer
            if kind == 4:
                data = {"key": struct.unpack_from("!I", message, 4)[0], "down": bool(message[1])}
            else:
                x, y = struct.unpack_from("!HH", message, 2)
                data = {"x": x, "y": y, "buttons": message[1]}
            lane.log("fixture.screen.input", {"allowed": allowed, "viewer": viewer, **data})
