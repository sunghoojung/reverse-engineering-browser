# WebSocket fixture

Two stored sessions with WebSocket connections, for readers of
[native WebSocket records](../../../protocol/native-websocket-v1.md):

- `content`: a session that keeps what messages hold.
- `metadata`: the same cases in a session that does not.

Each has the broker's stores (`events.jsonl`, `origin-trace.jsonl`,
`request-signals.jsonl`), the receiver's (`artifacts/manifest.jsonl` and
`artifacts/blobs/`), and `truth.json`: for every connection, by `request_id`,
what the page and the server did, written by the script that played them and not
by the recorder.

The browser's recorder and encoders wrote the records from scripted
connections, and the production receiver and broker stored them. Nothing here is
captured from a real page. `python3 tools/check-native-artifact-capture.py`
checks the files and writes them again; see
[its README](../../native-artifact-capture/README.md).
