-- The tables both indexes keep connections in (websocket/store.rs).
-- Identifiers keep their bits (`index_db::key`); counts and times stay below
-- 2^63. `refused` names what the page's own security refused, on the
-- renderer's request; every other row is the browser's. `records` counts the
-- segment records of the connection, `expected` how many there must be, and
-- `unstored` those without an artifact or with a failure mark, so a connection
-- that lost nothing is known without reading its segments. Whether a marked one
-- is lost is for the list of stored artifacts to say.
CREATE TABLE IF NOT EXISTS sockets(
    session INTEGER NOT NULL,
    process INTEGER NOT NULL,
    request INTEGER NOT NULL,
    refused TEXT,
    opened BLOB,
    closed BLOB,
    closed_sequence INTEGER NOT NULL DEFAULT 0,
    lost INTEGER NOT NULL DEFAULT 0,
    payloads INTEGER,
    records INTEGER NOT NULL DEFAULT 0,
    expected INTEGER NOT NULL DEFAULT 0,
    unstored INTEGER NOT NULL DEFAULT 0,
    sent INTEGER NOT NULL DEFAULT 0,
    sent_bytes INTEGER NOT NULL DEFAULT 0,
    received INTEGER NOT NULL DEFAULT 0,
    received_bytes INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session, process, request)) WITHOUT ROWID;
-- One row for each websocket_messages record, with its payload as written.
CREATE TABLE IF NOT EXISTS socket_segments(
    session INTEGER NOT NULL,
    process INTEGER NOT NULL,
    request INTEGER NOT NULL,
    segment INTEGER NOT NULL,
    artifact INTEGER NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (session, process, request, segment)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS socket_segments_artifact ON socket_segments(artifact) WHERE artifact != 0;
-- The segments an artifact_capture_failed names, for the reason it gives.
CREATE TABLE IF NOT EXISTS socket_failures(
    artifact INTEGER PRIMARY KEY,
    sequence INTEGER NOT NULL,
    reason TEXT NOT NULL) WITHOUT ROWID;
-- What the browser said it records: a session without a row did not look.
CREATE TABLE IF NOT EXISTS socket_recorders(
    session INTEGER NOT NULL,
    process INTEGER NOT NULL,
    state INTEGER NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (session, process, state)) WITHOUT ROWID;
