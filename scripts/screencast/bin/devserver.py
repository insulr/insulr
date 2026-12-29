"""The recipe-box dev server that the screencast's `pnpm dev` runs: the
app's page, its JSON API and the API's reference, on port 5173 of the
sandbox's own loopback. The page has the colors of the project's own styles,
and hears of a change to them, as Vite's pages do.

    python3 devserver.py SITE PROJECT
"""

import http.server
import json
import socket
import sys
import time

site, project = sys.argv[1:]
PAGES = {"/": ("index.html", "text/html; charset=utf-8"), "/api/docs": ("docs.html", "text/html; charset=utf-8"),
         "/favicon.svg": ("favicon.svg", "image/svg+xml")}


def styles():
    with open(f"{project}/src/style.css") as f:
        return f.read()


class Handler(http.server.BaseHTTPRequestHandler):
    def send(self, status, kind, body):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path = self.path.split("?")[0].rstrip("/") or "/"
        if path in PAGES:
            name, kind = PAGES[path]
            with open(f"{site}/{name}", "rb") as f:
                return self.send(200, kind, f.read())
        if path == "/src/style.css":
            # Answers at once, or with ?wait once they've changed.
            now = styles()
            while "wait" in self.path and styles() == now:
                time.sleep(0.05)
            return self.send(200, "text/css; charset=utf-8", styles().encode())
        if path.startswith("/api/recipes"):
            with open(f"{project}/src/api/recipes.json") as f:
                recipes = json.load(f)
            rest = path.removeprefix("/api/recipes").strip("/")
            if not rest:
                return self.send(200, "application/json", json.dumps(recipes).encode())
            found = [r for r in recipes if str(r["id"]) == rest]
            if found:
                return self.send(200, "application/json", json.dumps(found[0]).encode())
            return self.send(404, "application/json", b'{"error":"no such recipe"}')
        self.send(404, "text/plain", b"not found")

    def handle(self):
        try:
            super().handle()
        except ConnectionError:
            pass  # A page that has gone, which isn't for the terminal.

    def log_message(self, *args):
        pass


class Server(http.server.ThreadingHTTPServer):
    address_family = socket.AF_INET6
    daemon_threads = True

    def server_bind(self):
        self.socket.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 0)
        super().server_bind()


Server(("::", 5173), Handler).serve_forever()
