#!/usr/bin/env python3
"""Stand-in for the GitHub release endpoints used by the e2e stack (scripts/e2e-stack.sh).

  GET /repo/releases?per_page=N    release list (JSON, with an ETag; 304 on If-None-Match)
  GET /download/v<ver>/compose.yaml and .sha256   the release asset the updater downloads

Usage: e2e-mock-releases.py <port>
"""
import hashlib
import json
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

COMPOSE = b"name: e2e\n# compose.yaml of the mocked release 9.9.9\n"

# Release notes with every Markdown construct the UI renders, plus markup that must stay text.
BODY = """## What's new

- **Faster** waterfall with `zero-copy` frames
- Fixed [the changelog](https://github.com/BxnnyG/superhet/releases) link
- Do not trust <img src=x onerror="window.__pwned=1"> or <script>window.__pwned=1</script>

Plain paragraph with a [bad link](javascript:window.__pwned=1) that must not become a link.
"""

RELEASES = [
    {
        "tag_name": "v9.9.9",
        "name": "Superhet 9.9.9",
        "body": BODY,
        "prerelease": False,
        "draft": False,
        "published_at": "2030-01-01T00:00:00Z",
    },
    {
        "tag_name": "v0.0.9",
        "name": "Old release",
        "body": "Nothing to see.",
        "prerelease": False,
        "draft": False,
        "published_at": "2020-01-01T00:00:00Z",
    },
]
LIST = json.dumps(RELEASES).encode()
ETAG = '"' + hashlib.sha256(LIST).hexdigest()[:16] + '"'


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):  # keep the test output quiet
        pass

    def send(self, code, body=b"", ctype="application/json", extra=None):
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/repo/releases":
            if self.headers.get("If-None-Match") == ETAG:
                self.send(304, extra={"ETag": ETAG})
            else:
                self.send(200, LIST, extra={"ETag": ETAG})
        elif path == "/download/v9.9.9/compose.yaml":
            self.send(200, COMPOSE, "text/plain")
        elif path == "/download/v9.9.9/compose.yaml.sha256":
            digest = hashlib.sha256(COMPOSE).hexdigest()
            self.send(200, f"{digest}  compose.yaml\n".encode(), "text/plain")
        else:
            self.send(404, b"{}")


if __name__ == "__main__":
    HTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
