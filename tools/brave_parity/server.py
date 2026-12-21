"""The loopback server the probe page talks to.

It keeps request headers in the order they arrived, which http.server's own
parser does not promise, and reads the TLS ClientHello without answering it,
so no certificate has to be trusted.
"""

import json
from pathlib import Path
import re
import socket
import struct
import threading

PAGE = Path(__file__).parent / "page"
FILES = {
    "/": ("index.html", "text/html; charset=utf-8", "navigation"),
    "/probe.js": ("probe.js", "text/javascript", "script"),
    "/surface.js": ("surface.js", "text/javascript", None),
    "/worker.js": ("worker.js", "text/javascript", "worker"),
    "/probe.css": ("probe.css", "text/css", "style"),
}
MAX_HEAD = 64 * 1024
MAX_BODY = 32 * 1024 * 1024
# RFC 8701 values, random on every connection by design.
GREASE = {0x0A0A + 0x1010 * index for index in range(16)}


def _numbers(data):
    return [value for (value,) in struct.iter_unpack(">H", data) if value not in GREASE]


def parse_client_hello(data):
    """The parts of a TLS ClientHello record that identify a client."""
    if len(data) < 9 or data[0] != 22 or data[5] != 1:
        raise ValueError("Not a ClientHello")
    body = data[9:9 + int.from_bytes(data[6:9], "big")]
    offset = 34
    offset += 1 + body[offset]
    size = int.from_bytes(body[offset:offset + 2], "big")
    result = {
        "legacyVersion": f"{int.from_bytes(body[:2], 'big'):#06x}",
        "ciphers": [f"{value:#06x}" for value in _numbers(body[offset + 2:offset + 2 + size])],
    }
    offset += 2 + size
    offset += 1 + body[offset]
    end = offset + 2 + int.from_bytes(body[offset:offset + 2], "big")
    offset += 2
    extensions = []
    while offset + 4 <= end:
        kind, size = struct.unpack(">HH", body[offset:offset + 4])
        value = body[offset + 4:offset + 4 + size]
        offset += 4 + size
        if kind in GREASE:
            continue
        extensions.append(kind)
        if kind == 10:
            result["groups"] = _numbers(value[2:])
        elif kind == 13:
            result["signatures"] = [f"{item:#06x}" for item in _numbers(value[2:])]
        elif kind == 43:
            result["versions"] = [f"{item:#06x}" for item in _numbers(value[1:])]
        elif kind == 16:
            names, position = [], 2
            while position < len(value):
                names.append(value[position + 1:position + 1 + value[position]].decode())
                position += 1 + value[position]
            result["alpn"] = names
    # Chromium shuffles the extensions on purpose, so only the set is a fact.
    result["extensions"] = sorted(extensions)
    return result


class ProbeServer:
    """Serves one page load and gives back what it reported."""

    def __init__(self):
        self.facts = {}
        self.finished = threading.Event()
        self._lock = threading.Lock()
        self._http = socket.create_server(("127.0.0.1", 0), backlog=64)
        self._tls = socket.create_server(("127.0.0.1", 0), backlog=8)
        self.port = self._http.getsockname()[1]
        self.tls_port = self._tls.getsockname()[1]
        self.url = f"http://127.0.0.1:{self.port}/"
        for listener, handler in ((self._http, self._serve), (self._tls, self._hello)):
            threading.Thread(target=self._accept, args=(listener, handler), daemon=True).start()

    def close(self):
        for listener in (self._http, self._tls):
            listener.close()

    def _accept(self, listener, handler):
        while True:
            try:
                connection, _ = listener.accept()
            except OSError:
                return
            threading.Thread(target=self._guard, args=(handler, connection), daemon=True).start()

    @staticmethod
    def _guard(handler, connection):
        with connection:
            connection.settimeout(60)
            try:
                handler(connection)
            except (OSError, ValueError, IndexError, struct.error):
                pass  # A client that hangs up or sends nonsense gets no answer.

    def _record(self, name, value):
        with self._lock:
            self.facts.setdefault(name, value)

    def _hello(self, connection):
        data = b""
        while len(data) < 5 or len(data) < 5 + int.from_bytes(data[3:5], "big"):
            chunk = connection.recv(65536)
            if not chunk:
                return
            data += chunk
        self._record("tls.clientHello", parse_client_hello(data))

    def _headers(self, kind, method, version, headers):
        languages = [value for name, value in headers if name.lower() == "accept-language"]
        kept = []
        for name, value in headers:
            lowered = name.lower()
            if lowered == "accept-language":
                value = "<headers.acceptLanguage>"
            elif lowered == "sec-websocket-key":
                value = "<random>"
            kept.append(f"{name}: {self.without_ports(value)}")
        self._record(f"headers.{kind}", [f"{method} {version}", *kept])
        if languages:
            self._record("headers.acceptLanguage", languages)

    def without_ports(self, text):
        return re.sub(rf":({self.port}|{self.tls_port})\b", ":PORT", text)

    def _serve(self, connection):
        buffer = b""
        while True:
            while b"\r\n\r\n" not in buffer:
                chunk = connection.recv(65536)
                if not chunk or len(buffer) > MAX_HEAD:
                    return
                buffer += chunk
            head, buffer = buffer.split(b"\r\n\r\n", 1)
            lines = head.decode("latin-1").split("\r\n")
            method, target, version = lines[0].split(" ")
            headers = [tuple(part.strip() for part in line.split(":", 1)) for line in lines[1:]]
            lookup = {name.lower(): value for name, value in headers}
            size = int(lookup.get("content-length", 0))
            if not 0 <= size <= MAX_BODY:
                return
            while len(buffer) < size:
                chunk = connection.recv(65536)
                if not chunk:
                    return
                buffer += chunk
            body, buffer = buffer[:size], buffer[size:]
            self._answer(connection, method, target, version, headers, lookup, body)

    def _answer(self, connection, method, target, version, headers, lookup, body):
        path, _, query = target.partition("?")
        status, kind, content = "200 OK", "text/plain", b"ok"
        if path in FILES:
            name, kind, recorded = FILES[path]
            content = (PAGE / name).read_bytes()
            if recorded:
                self._headers(recorded, method, version, headers)
        elif path == "/echo":
            if query.startswith("kind="):
                self._headers(query[5:], method, version, headers)
            if lookup.get("upgrade", "").lower() == "websocket":
                status = "400 Bad Request"
            if query == "kind=frame":
                kind = "text/html"
        elif path == "/tls-port":
            content = str(self.tls_port).encode()
        elif path == "/referrer":
            kind = "application/json"
            content = json.dumps(self.without_ports(lookup.get("referer", "none"))).encode()
        elif path == "/result" and method == "POST":
            reported = json.loads(self.without_ports(body.decode()))
            with self._lock:
                self.facts.update(reported)
            self.finished.set()
        elif path.endswith(".js"):
            kind, content = "text/javascript", b""
        else:
            status = "404 Not Found"
        connection.sendall((
            f"HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {len(content)}\r\n"
            "Cache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\n"
            # Asked for so the server sees the hints a real one can ask for.
            "Accept-CH: Sec-CH-UA-Full-Version-List, Sec-CH-UA-Arch, Sec-CH-UA-Bitness\r\n\r\n"
        ).encode() + content)
