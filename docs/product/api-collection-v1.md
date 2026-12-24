# API Collection v1

API Collection stores request templates for repeated authorized research, in
folders, on this computer. It never sends a request. It started from the pinned
WireBrowser folder, request-editor and variable workflow. Project-wide
authorization and data-handling policy is in [`SAFETY.md`](../../SAFETY.md);
this document describes the templates and how they are stored.

> Running a saved request, its response pane and its run history were removed
> with authored CDP execution in `2a52287`, as was
> [Repeater](./repeater-v1.md), which ran them.

## Workflow

1. Open Collection and create folders or saved requests. **Save to Collection**
   on a selected Traffic request creates one from its method and its URL without
   query and fragment. It never copies captured headers, cookies, bodies or
   credentials.
2. Define folder and request variables, and use them as `{{name}}` placeholders
   in the method, URL, headers and body.
3. Save the request or the folder.

Headers, Body and Variables are keyboard-accessible request sections. Folder
settings and request settings use disclosures. Under the editor, one chip per
variable in the request says which scope supplies it, or that none does. Narrow
windows stack the library above the editor inside a scrolling workspace.

Unsaved request and folder edits stay with their selected item. Selecting that
item again, a refresh or a failed save keeps raw text and folder choices.
Switching, creating, duplicating or deleting requires an explicit save or
discard first. Leaving the Collection workspace keeps the current draft in
memory; reloading the application does not. If another window removed or
replaced the edited item, the last valid collection stays visible until the
edits are discarded and the store is read again with **Retry load**. A request
cannot move to a different folder while the current folder has unsaved edits.
Creating a folder selects it and clears the previous request selection.

## Persistence contract

The collection is one versioned `api-collection` document. Browser development
uses `build/sessions/api-collection-v1.json` by default. The native app uses
`Application Support/Origin Trace/api-collection-v1.json`. Both paths can be
overridden with `--api-collection`. A session root named with
`REB_LIVE_SESSION_ROOT` has
[a collection of its own](../../protocol/http-api.md#which-stores-a-session-uses).

Every replacement includes the generation it read. A stale generation is
rejected with a conflict instead of overwriting another window's changes. A
successful change is written as one atomic file replacement with user-only
permissions. Existing request creation timestamps are preserved, and update
timestamps change only when request content changes.

A save has three ways to fail, and the notice keeps them apart. A save that the
store refused reads **Not saved**, with the reason: the stored collection is
unchanged. A conflict says that the collection changed in another window. An
answer that never arrived or could not be read says that the save could not be
confirmed, and **Retry load** shows what is stored. The edits stay in the editor
in every case.

The fixed root folder has ID `1` and the name `API Collection`. The document is
strictly validated before it replaces the last valid collection:

- unique case-insensitive sibling folder and request names of at most 128
  bytes, header names of at most 128 bytes and method templates of at most
  256 bytes;
- 100 millisecond to 30 second request timeouts;
- no cycles, missing parents, duplicate IDs, controls in names, or malformed
  timestamps.

The collection holds the researcher's own templates, so nothing else is
bounded: any number of folders, requests, headers and variables, folders
nested to any depth, and URLs, header values, variable values, bodies and the
document of any size. The store is read and written whole, and a save's body
is parsed as it arrives. `limits` is an empty object. A document written
under the earlier limits, which recorded them there, still reads, and its
next save records the empty object. Loads and saves wait for their answer
with no client deadline.

Credential, cookie and browser headers such as `Authorization`, `Cookie`,
`Origin`, `Referer` and `User-Agent` are kept as written, so an authenticated
recipe stays complete. Only the headers an HTTP client computes are rejected:
`Host`, `Content-Length`, `Connection`, `Transfer-Encoding`, and the hop-by-hop
`Keep-Alive`, `Proxy-Connection`, `TE`, `Trailer` and `Upgrade`. Collection
data is user-authored state and never enters the evidence store; the document
is local, user-only, and holds those credentials in plain text.

## Scoped variables

Variables resolve in deterministic order:

```text
root folder -> ancestor folders -> selected folder -> saved request
```

Later scopes override earlier scopes by name. `{{=name}}` is a literal token,
not a placeholder. The editor shows the scope each name resolves to; the stored
template keeps its placeholders.

## Performance boundary

Collection parsing, validation, persistence and rendering occur only on an
explicit cold-path user action. The native browser probe, bounded renderer
transport, event broker hot path, and dependency-free C++ event foundation are
unchanged. The screen indexes a collection once per saved version, in time
linear in its folders and requests.
