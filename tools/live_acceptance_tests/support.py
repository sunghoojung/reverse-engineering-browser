"""Shared fixture server, loopback request helpers and encoder for the offline tests."""

from __future__ import annotations

import http.client
import shutil
import socket

from live_acceptance import driver
from live_acceptance.run import Options, brotli_encoder


NODE = shutil.which("node")


ENCODER, ENCODER_SOURCE = brotli_encoder()


OPTIONS = Options(ENCODER, ENCODER_SOURCE)


INSTANCE = "instance-for-tests"


def fixture_for_all():
    return driver.build_fixture(list(driver.AREAS.values()), OPTIONS).start()


def request(port: int, path: str, method: str = "GET", body=None, headers: dict | None = None,
            host: str = "127.0.0.1"):
    connection = http.client.HTTPConnection(host, port, timeout=20)
    connection.request(method, path, body=body, headers=headers or {})
    response = connection.getresponse()
    data = response.read()
    connection.close()
    return response.status, response.getheaders(), data


def header_values(pairs, name):
    return [value for key, value in pairs if key.lower() == name.lower()]


def raw_get(port: int, target: str) -> socket.socket:
    raw = socket.create_connection(("127.0.0.1", port), timeout=10)
    raw.sendall(f"GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n".encode())
    return raw


def read_to_end(raw: socket.socket, data: bytes = b"") -> bytes:
    while chunk := raw.recv(65536):
        data += chunk
    raw.close()
    return data


def dechunk(data: bytes) -> bytes:
    out = []
    while True:
        size_line, _, data = data.partition(b"\r\n")
        size = int(size_line.split(b";")[0], 16)
        if size == 0:
            return b"".join(out)
        out.append(data[:size])
        data = data[size + 2:]
