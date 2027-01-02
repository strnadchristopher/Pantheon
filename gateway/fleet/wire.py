"""What the hub and a helper say to each other: limits, the mutual proof, the output frame, and the states of a job."""
from __future__ import annotations

import hashlib
import hmac
import json
from pathlib import Path
import re
import secrets

PROTOCOL = (1, 1)  # oldest and newest version spoken here
PATH = '/fleet'
PORT = 8820
CHUNK = 256 * 1024
WINDOW = 1024 * 1024        # output of one stream that may be on its way unacknowledged
TO_HUB_MAX = 512 * 1024     # one frame
TO_HELPER_MAX = 6 * 1024 * 1024
STDIN_MAX = 4 * 1024 * 1024
HANDSHAKE_SECONDS = 5
HEARTBEAT_SECONDS = 10
SILENT_SECONDS = 30         # a peer quiet for this long is gone
STREAMS = ('out', 'err')
OPEN_STATES = frozenset({'pending', 'running', 'paused'})
FINAL_STATES = frozenset({'exited', 'cancelled', 'limit', 'failed', 'rejected', 'lost', 'abandoned'})
JOB_ID = re.compile(r'[a-z0-9-]{8,64}')
CLOSE_REFUSED, CLOSE_VERSION, CLOSE_REPLACED, CLOSE_GAP = 4401, 4406, 4409, 4410
# The files a machine gets. Their hash is the helper's version.
PAYLOAD = ('__init__.py', 'wire.py', 'metrics.py', 'supervisor.py', 'room.py', 'helper.py')


def version(folder=None):
    folder = Path(folder or Path(__file__).parent)
    digest = hashlib.sha256()
    for name in PAYLOAD:
        digest.update((folder / name).read_bytes())
    return digest.hexdigest()[:12]


def nonce():
    return secrets.token_hex(16)


def proof(secret, side, host, helper_nonce, hub_nonce, protocol):
    """Shows that *side* (``hub`` or ``helper``) holds the secret, for this one connection."""
    text = '\n'.join((side, host, helper_nonce, hub_nonce, str(protocol)))
    return hmac.new(bytes.fromhex(secret), text.encode(), hashlib.sha256).hexdigest()


def proven(given, expected):
    return isinstance(given, str) and hmac.compare_digest(given.encode(), expected.encode())


def agree(theirs):
    """The newest protocol both sides speak, or None."""
    low, high = theirs
    best = min(high, PROTOCOL[1])
    return best if best >= max(low, PROTOCOL[0]) else None


def pack_output(job, stream, offset, data):
    return json.dumps({'type': 'output', 'job': job, 'stream': stream, 'offset': offset}).encode() + b'\n' + data


def unpack_output(frame):
    header, _, data = frame.partition(b'\n')
    return json.loads(header), data
