//! The SQLite layouts of the event, edge and signal profile indexes, and the
//! format names that version them.

/// The second layout adds the gap totals, the third the summary's counts,
/// the fourth the debugger threads, the fifth their counts per kind, the
/// sixth the broker refusals, the seventh the flow graph's record kind, the
/// eighth the browser's per-stream end records, the ninth their unpublished
/// count, the tenth one row for every end record so that every span of a
/// stream is kept, the eleventh their excluded count, the twelfth the lines
/// folded, the duplicate identities, the artifacts the events name and the
/// capture exclusions by the stream that carries them, the thirteenth the
/// digests the compiled script records claim a text for. The fourteenth
/// leaves named gaps out of the queue drops, the fifteenth keeps the bodies
/// recorded as kept that the receiver refused afterwards. The sixteenth keeps
/// what says whether an armed JavaScript dispatch site stayed quiet, and the
/// seventeenth the byte range of every line it leaves out, as the second
/// layouts of the other two do. The eighteenth keeps the Wasm executions the
/// sample windows refused, the nineteenth the transfers the receiver had not
/// answered when a capture ended, and the twentieth the WebSocket connections
/// and the segments of their logs. Three branches grew the layout at once, so
/// a build of one of them wrote each number up to the twenty-first without
/// what the others keep; the twenty-second holds the nineteenth and the
/// twentieth. The twenty-third keeps the requests a service worker answered,
/// whether the answer was recorded and which of them raced the network, and
/// tells the long URLs that name no server from content that was lost. The
/// twenty-fourth counts the requests with no end, and takes a redirect nothing
/// followed for an answer.
pub(super) const EVENTS_FORMAT: &str = "reb-event-index-v1/24";
pub(super) const EDGES_FORMAT: &str = "reb-edge-index-v1/2";
pub(super) const PROFILES_FORMAT: &str = "reb-signal-profile-index-v1/2";

pub(crate) const EVENT_SCHEMA: &str = concat!(
    "
    CREATE TABLE IF NOT EXISTS events(start INTEGER PRIMARY KEY, end INTEGER NOT NULL,
        session INTEGER NOT NULL, process INTEGER NOT NULL, sequence INTEGER NOT NULL,
        request INTEGER NOT NULL, kind INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS events_identity ON events(session, process, sequence);
    CREATE INDEX IF NOT EXISTS events_request ON events(request) WHERE request != 0;
    CREATE INDEX IF NOT EXISTS events_settles ON events(session, process) WHERE kind = 1;
    CREATE INDEX IF NOT EXISTS events_flow ON events(session, start) WHERE kind = 2;
    CREATE TABLE IF NOT EXISTS markers(session INTEGER NOT NULL, process INTEGER NOT NULL,
        count INTEGER NOT NULL, PRIMARY KEY(session, process)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS gap_sequences(session INTEGER NOT NULL, process INTEGER NOT NULL,
        sequence INTEGER NOT NULL, PRIMARY KEY(session, process, sequence)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS streams(session INTEGER NOT NULL, process INTEGER NOT NULL,
        low INTEGER NOT NULL, high INTEGER NOT NULL, seen INTEGER NOT NULL,
        PRIMARY KEY(session, process)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS named_gaps(ordinal INTEGER PRIMARY KEY, category TEXT NOT NULL,
        reason TEXT NOT NULL, count INTEGER NOT NULL, UNIQUE(category, reason));
    -- Records the broker refused at validation (protocol/broker-refusal-v1.md).
    CREATE TABLE IF NOT EXISTS broker_refusals(ordinal INTEGER PRIMARY KEY,
        category TEXT NOT NULL, reason TEXT NOT NULL, count INTEGER NOT NULL,
        UNIQUE(category, reason));
    -- Every end record the browser wrote, one row each, in store order
    -- (protocol/capture-completeness-v1.md): `process` is the stream the span
    -- belongs to, `carrier` and `sequence` the stream and number the record
    -- itself took, `reason` the payload's number, `start` the record's offset.
    CREATE TABLE IF NOT EXISTS capture_end_spans(start INTEGER PRIMARY KEY,
        session INTEGER NOT NULL, process INTEGER NOT NULL, carrier INTEGER NOT NULL,
        sequence INTEGER NOT NULL, first INTEGER NOT NULL, last INTEGER NOT NULL,
        drops INTEGER NOT NULL, burned INTEGER NOT NULL, refused INTEGER NOT NULL,
        unpublished INTEGER NOT NULL, excluded INTEGER NOT NULL, reason INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS capture_end_spans_stream ON capture_end_spans(session, process, first);
    CREATE INDEX IF NOT EXISTS capture_end_spans_carrier ON capture_end_spans(session, carrier, sequence);
    -- `lines` is every non-blank line folded, valid or not, and `duplicates`
    -- the records whose session, process and sequence an earlier record held.
    CREATE TABLE IF NOT EXISTS totals(id INTEGER PRIMARY KEY CHECK (id = 0),
        drops INTEGER NOT NULL, drops_saturated INTEGER NOT NULL, malformed INTEGER NOT NULL,
        events INTEGER NOT NULL DEFAULT 0, first_ns INTEGER, last_ns INTEGER,
        lines INTEGER NOT NULL DEFAULT 0, duplicates INTEGER NOT NULL DEFAULT 0);
    -- Every artifact id a valid event names in its header, with whether an
    -- artifact_capture_failed event names it: the other side of the manifest
    -- (protocol/capture-completeness-v1.md). Ids keep their bits (`index_db::key`).
    -- `body` is the kind of body record that says the artifact holds its bytes
    -- (session_summary::kept_body), or 0, and `reserve` whether a failure names
    -- the disk reserve: a row with both is a body refused after it was read.
    -- `unanswered` counts the failures that say only that the receiver had not
    -- answered when the capture ended: the manifest says whether it is stored.
    CREATE TABLE IF NOT EXISTS artifact_refs(artifact INTEGER PRIMARY KEY,
        failed INTEGER NOT NULL, body INTEGER NOT NULL, reserve INTEGER NOT NULL,
        unanswered INTEGER NOT NULL) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS artifact_refs_refused_bodies ON artifact_refs(body)
        WHERE reserve = 1 AND body != 0;
    -- The capture_exclusion records, by the stream that carries each (`carrier`)
    -- and the process whose requests it counts (`process`): only the browser's
    -- own stream may back an end record's excluded count.
    CREATE TABLE IF NOT EXISTS exclusion_records(session INTEGER NOT NULL, carrier INTEGER NOT NULL,
        process INTEGER NOT NULL, class INTEGER NOT NULL, count INTEGER NOT NULL,
        PRIMARY KEY(session, carrier, process, class)) WITHOUT ROWID;
    -- The Wasm executions the sample windows of a stream refused
    -- (refused_executions): `stream` is 0 for br_table and 1 for call_indirect.
    -- One row holds the count of one window, by the time all its counts carry,
    -- and the row of time 0 the executions with a record of their own.
    CREATE TABLE IF NOT EXISTS refused_executions(stream INTEGER NOT NULL,
        session INTEGER NOT NULL, process INTEGER NOT NULL, time INTEGER NOT NULL,
        count INTEGER NOT NULL, PRIMARY KEY(stream, session, process, time)) WITHOUT ROWID;
    INSERT OR IGNORE INTO totals(id, drops, drops_saturated, malformed) VALUES (0, 0, 0, 0);
    -- The session summary's counts (session_summary::Fold). Identifiers keep
    -- their bits (`index_db::key`); times are below 2^63.
    CREATE TABLE IF NOT EXISTS summary_types(category TEXT NOT NULL, type TEXT NOT NULL,
        count INTEGER NOT NULL, PRIMARY KEY(category, type)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS summary_sessions(session INTEGER PRIMARY KEY, count INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS summary_frames(id INTEGER PRIMARY KEY, session INTEGER NOT NULL,
        tab INTEGER NOT NULL, navigation INTEGER NOT NULL, frame INTEGER NOT NULL,
        count INTEGER NOT NULL, first_ns INTEGER NOT NULL, last_ns INTEGER NOT NULL,
        UNIQUE(session, tab, navigation, frame));
    CREATE INDEX IF NOT EXISTS summary_frames_busiest ON summary_frames(count);
    CREATE TABLE IF NOT EXISTS summary_frame_types(frame INTEGER NOT NULL, type TEXT NOT NULL,
        count INTEGER NOT NULL, PRIMARY KEY(frame, type)) WITHOUT ROWID;
    -- Cumulative counts a producer repeats in each record, the newest kept:
    -- kind 0 is a capture exclusion of `class`, 1 unattributed header blocks
    -- and 2 unattributed cookie lists.
    CREATE TABLE IF NOT EXISTS summary_newest(kind INTEGER NOT NULL, session INTEGER NOT NULL,
        process INTEGER NOT NULL, class INTEGER NOT NULL, count INTEGER NOT NULL,
        PRIMARY KEY(kind, session, process, class)) WITHOUT ROWID;
    -- Content refusals by category and reason; category `artifact` holds the
    -- artifact_capture_failed reasons.
    CREATE TABLE IF NOT EXISTS summary_refusals(category TEXT NOT NULL, reason TEXT NOT NULL,
        count INTEGER NOT NULL, PRIMARY KEY(category, reason)) WITHOUT ROWID;
    -- Counts kept as rows change: `tab_rows`, `tab_extension_rows`,
    -- `unresolved:<reason>` and `missing:<reason>`.
    CREATE TABLE IF NOT EXISTS summary_counts(name TEXT PRIMARY KEY, count INTEGER NOT NULL) WITHOUT ROWID;
    -- The SHA-256 of each text a script_compiled record says is stored or
    -- fetched (retention 1 to 3), per session: `claims` has bit `1 << retention`
    -- for each retention claimed, `records` counts the records.
    CREATE TABLE IF NOT EXISTS summary_scripts(session INTEGER NOT NULL, sha256 BLOB NOT NULL,
        claims INTEGER NOT NULL, records INTEGER NOT NULL,
        PRIMARY KEY(session, sha256)) WITHOUT ROWID;
    -- Where each JavaScript text was compiled, the sites that recorded in
    -- each context and the threads that said a site was compiled before it
    -- was armed (js_dispatch_quiet). One row for each, however many records.
    CREATE TABLE IF NOT EXISTS dispatch_compiles(sha256 BLOB NOT NULL, session INTEGER NOT NULL,
        context INTEGER NOT NULL, process INTEGER NOT NULL, thread INTEGER NOT NULL,
        document INTEGER NOT NULL,
        PRIMARY KEY(sha256, session, context, process, thread)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS dispatch_seen(session INTEGER NOT NULL, context INTEGER NOT NULL,
        sha256 BLOB NOT NULL, anchor INTEGER NOT NULL,
        PRIMARY KEY(session, context, sha256, anchor)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS dispatch_unarmed(session INTEGER NOT NULL, process INTEGER NOT NULL,
        thread INTEGER NOT NULL, slot INTEGER NOT NULL,
        PRIMARY KEY(session, process, thread, slot)) WITHOUT ROWID;
    -- Requests a service worker answered, by the renderer's process and
    -- request ID: `seen` has bit 1 for the renderer's end, 2 for the answer, 4
    -- for one the network gave in a race. Process 0 with bit 8 is a session
    -- whose browser records such answers.
    CREATE TABLE IF NOT EXISTS summary_worker_answers(session INTEGER NOT NULL,
        process INTEGER NOT NULL, request INTEGER NOT NULL, seen INTEGER NOT NULL,
        PRIMARY KEY(session, process, request)) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS summary_worker_answers_unrecorded ON summary_worker_answers(session)
        WHERE seen IN (1, 5);
    -- URLs that name no server, longer than the start their record keeps, and
    -- the requests a script asked for, by the renderer's process and request ID.
    CREATE TABLE IF NOT EXISTS summary_long_urls(session INTEGER NOT NULL, process INTEGER NOT NULL,
        request INTEGER NOT NULL, length INTEGER NOT NULL, start BLOB NOT NULL);
    CREATE TABLE IF NOT EXISTS summary_script_requests(session INTEGER NOT NULL,
        process INTEGER NOT NULL, request INTEGER NOT NULL,
        PRIMARY KEY(session, process, request)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS summary_drops(session INTEGER NOT NULL, time INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS summary_drops_time ON summary_drops(session, time);
    -- Each browser request's header hops and lifecycle, and why its final
    -- block is missing, or null.
    CREATE TABLE IF NOT EXISTS summary_headers(session INTEGER NOT NULL, process INTEGER NOT NULL,
        request INTEGER NOT NULL, provisional INTEGER NOT NULL, network INTEGER NOT NULL,
        lifecycle INTEGER NOT NULL, first_ns INTEGER NOT NULL, last_ns INTEGER NOT NULL, reason TEXT,
        PRIMARY KEY(session, process, request)) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS summary_headers_unsure ON summary_headers(session, last_ns)
        WHERE reason = 'not_reported';
    -- Each request row's tab facts (request_tabs), in first-seen order, and
    -- why it has no tab, or null.
    CREATE TABLE IF NOT EXISTS summary_tabs(ordinal INTEGER PRIMARY KEY, browser INTEGER NOT NULL,
        session INTEGER NOT NULL, process INTEGER NOT NULL, high INTEGER NOT NULL,
        low INTEGER NOT NULL, request INTEGER NOT NULL, linked INTEGER NOT NULL,
        extension INTEGER NOT NULL, process_id INTEGER NOT NULL, request_id INTEGER NOT NULL,
        renderer_kind INTEGER, renderer_frame INTEGER NOT NULL, browser_kind INTEGER, reason TEXT,
        UNIQUE(browser, session, process, high, low, request));
    CREATE INDEX IF NOT EXISTS summary_tabs_unresolved ON summary_tabs(ordinal)
        WHERE reason IS NOT NULL;
    -- Debugger threads (protocol/native-debugger-observation-v1.md): the
    -- native frame of every valid observation record, every
    -- debugger_observation_budget gap, and the worker of every request a
    -- worker started (loader kind 17 to 19), each with its newest record.
    CREATE TABLE IF NOT EXISTS observed_frames(session INTEGER NOT NULL, process INTEGER NOT NULL,
        frame INTEGER NOT NULL, records INTEGER NOT NULL, last_sequence INTEGER NOT NULL,
        last_start INTEGER NOT NULL, PRIMARY KEY(session, process, frame)) WITHOUT ROWID;
    -- `kind` is the record type's place in debugger_observation::TYPES.
    CREATE TABLE IF NOT EXISTS observed_kinds(session INTEGER NOT NULL, process INTEGER NOT NULL,
        frame INTEGER NOT NULL, kind INTEGER NOT NULL, records INTEGER NOT NULL,
        PRIMARY KEY(session, process, frame, kind)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS observation_budget_gaps(start INTEGER PRIMARY KEY,
        session INTEGER NOT NULL, process INTEGER NOT NULL, frame INTEGER NOT NULL,
        sequence INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS workers(process INTEGER NOT NULL, context INTEGER NOT NULL,
        session INTEGER NOT NULL, kind INTEGER NOT NULL, requests INTEGER NOT NULL,
        last_sequence INTEGER NOT NULL, last_start INTEGER NOT NULL,
        PRIMARY KEY(process, context)) WITHOUT ROWID;
",
    include_str!("../websocket/schema.sql")
);
pub(super) const EDGE_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS edges(start INTEGER PRIMARY KEY, end INTEGER NOT NULL,
        session INTEGER NOT NULL, process INTEGER NOT NULL, sequence INTEGER NOT NULL);
    CREATE INDEX IF NOT EXISTS edges_source ON edges(session, process, sequence);";

// A profile is immutable once written; a later record for the same root
// replaces it, as the newest record did when the store was read backward.
pub(super) const PROFILE_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS profiles(session TEXT NOT NULL, request TEXT NOT NULL,
        process INTEGER NOT NULL, sequence TEXT NOT NULL, start INTEGER NOT NULL,
        end INTEGER NOT NULL, PRIMARY KEY(session, request, process, sequence)) WITHOUT ROWID;";
