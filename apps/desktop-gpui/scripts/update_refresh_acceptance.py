"""Exercise both update checks with a local manifest and synthetic backend."""
import json
import os
from http.server import BaseHTTPRequestHandler, HTTPServer
from threading import Thread
from unittest.mock import patch

from parity_driver import eventually


def exercise(parent, out):
    backend = out / "backend-checks"
    requests = []
    build = "20990101.1200-aaaaaaaaaaaa"
    manifest = json.dumps({
        "buildId": build, "commit": "a" * 40,
        "assets": {"linux-x64-gpui": {
            "name": f"Hermes-gpui-{build}-linux-x64.tar.gz",
            "url": "https://example.invalid/app.tar.gz", "size": 7, "sha256": "a" * 64,
        }},
    }).encode()

    class Feed(BaseHTTPRequestHandler):
        def do_GET(self):
            requests.append(self.path)
            self.send_response(200)
            self.send_header("Content-Length", str(len(manifest)))
            self.end_headers()
            self.wfile.write(manifest)

    def counts():
        return len(requests), len(backend.read_text(encoding="utf-8").splitlines()) if backend.exists() else 0

    with HTTPServer(("127.0.0.1", 0), Feed) as server, patch.dict(os.environ, PARITY_REFRESH_LOG=str(backend)):
        worker = Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            with type(parent)(parent.runner, feed=f"http://127.0.0.1:{server.server_port}/latest.json") as window:
                window.ready()
                eventually(counts, lambda n: n[0] == 1, "initial app check missing")
                for control in ("sidebar-update", "update-recheck"):
                    app, host = counts()
                    window.click(control)
                    eventually(counts, lambda n: n == (app + 1, host + 1), f"{control} did not refresh both")
                    window.wait(lambda f: {"update-app", "update-backend"} <= f["anchors"].keys(), "missing offers")
                    print(control, "app/backend requests:", counts(), flush=True)
        finally:
            server.shutdown()
            worker.join()
