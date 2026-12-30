#!/usr/bin/env python3
"""Serves web/dist on this computer only, with the headers of web/_headers as Cloudflare does."""
import functools, http.server, pathlib, sys

HERE = pathlib.Path(__file__).resolve().parent
HEADERS = [l.strip().split(": ", 1) for l in (HERE / "_headers").read_text().splitlines() if l.startswith("  ")]


class Handler(http.server.SimpleHTTPRequestHandler):
    def end_headers(self):
        for k, v in HEADERS:
            self.send_header(k, v)
        self.send_header("Cache-Control", "no-cache")
        super().end_headers()

    def log_message(self, *a):
        pass


port = int(sys.argv[1]) if len(sys.argv) > 1 else 8123
print(f"http://localhost:{port}")
http.server.ThreadingHTTPServer(("127.0.0.1", port), functools.partial(Handler, directory=HERE / "dist")).serve_forever()
