"""One case's page folder on 127.0.0.1, with the endpoint the page posts to."""

from __future__ import annotations

from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import socketserver
import threading


class Handler(SimpleHTTPRequestHandler):
    extensions_map = {**SimpleHTTPRequestHandler.extensions_map, ".wasm": "application/wasm"}

    def address_string(self) -> str:      # the default asks reverse DNS, which can stall here
        return self.client_address[0]

    def log_message(self, *_) -> None:
        pass

    def end_headers(self) -> None:
        self.send_header("cache-control", "no-store")
        super().end_headers()

    def do_POST(self) -> None:
        length = int(self.headers.get("content-length") or 0)
        if self.path != "/collect" or not 0 < length <= 65536:
            self.send_error(404)
            return
        self.server.posted.append(json.loads(self.rfile.read(length)))
        self.server.arrived.set()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", "11")
        self.end_headers()
        self.wfile.write(b'{"ok":true}')


class Server(ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, folder: Path, port: int = 0):
        self.posted: list[dict] = []
        self.arrived = threading.Event()
        super().__init__(("127.0.0.1", port), partial(Handler, directory=str(folder)))

    def server_bind(self) -> None:        # skips HTTPServer's reverse DNS lookup
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = "127.0.0.1", self.server_address[1]

    @property
    def url(self) -> str:
        return f"http://127.0.0.1:{self.server_port}/"
