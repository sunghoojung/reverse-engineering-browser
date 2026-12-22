# Filter lists for one session

An ordinary Brave blocks ads and trackers by filter lists it downloads after its
first start. The research browser has none: Brave's update server answers a build
without Brave's service key with status 403. So a capture normally holds scripts
that an ordinary visitor's Brave would have blocked.

A session gets those lists only when whoever starts it says so:

| Started by | How | Folder |
| --- | --- | --- |
| **New Live Session…** | **Shields filter lists** under Advanced options. A choice for this app run, not saved. | `~/.config/origin-trace/shields-lists/default` |
| `start_live_session`, `reb-api session start` | `shields_lists` (`--shields-lists NAME`), the name of a folder. | `~/.config/origin-trace/shields-lists/<name>` |
| `make live` | `REB_BRAVE_COMPONENTS="$HOME/brave-lists" make live` | Any folder. |

The app and an agent name no path: the lists decide what Brave blocks and which
of its scripts run in pages, so only a folder the researcher put under
`shields-lists` is used. Without the choice a session has no lists, whatever its
profile was used for before, whatever this Mac holds and whatever is in the
environment. A localhost-only session refuses them.

## What the lists change

Turn them on to see what an ordinary visitor gets. Leave them off to study the
page's own code, because with them the capture holds less of it and something
else besides:

- **A blocked script never runs.** The session holds its request as
  `request_failed` and nothing of what the script would have done. The record
  names Shields (`blocked_by_shields`), and Traffic reads Blocked.
- **Brave runs code of its own in the page.** The default list of 2026-12-21 has
  about 10,500 rules that inject a script and over 1,000 that answer a request
  with a stand-in. An injected script can set or replace what the page's code
  reads, before that code runs. It is stored as a `javascript` artifact with the
  page's own URL and capture origin `shields_injected`, which Sources lists
  apart and the backend map leaves out.
- **Brave edits the page and its links**: it hides elements, removes tracking
  parameters from addresses and skips redirect pages.

Brave injects a few small wrappers without lists too, and they are marked the same
way. The marks need a browser built with patch `0029`; the browser pinned before
it stores all of this like the page's own. Redirects, removed parameters, hidden
elements and blocked WebSockets are not marked
([what Shields did](../../protocol/native-network-v3.md#what-shields-did)).

## How to know what a session had

The launcher copies the lists into the profile as their only version, removes the
lists Brave compiled in earlier sessions, starts Brave and waits up to 30 seconds
for it to compile the new ones, but not past the 50th second of the launch: the
app gives up on a start after 60. The answer is stored with the session as
`shields_lists` in `capture-configuration-v1.json`, and `get_session_context`
returns it as `capture_options.shields_lists`:

| `state` | Meaning |
| --- | --- |
| `off` | No lists. |
| `loading` | Given to Brave, which has not compiled them yet. |
| `loaded` | Brave compiled them at this start. `default_list_version` and `default_list_sha256` name the default list. |
| `not_confirmed` | Given to Brave, which did not compile them in time. Whether it blocks is not known. |
| `unknown` | The session holds no such record, as every session before this one. |

The session header shows the same: **Filter lists off**, **Filter lists** with
the default list's version, or **Filter lists not confirmed**.

`loaded` says which lists Brave compiled, the default one included: a folder
whose catalog does not enable it is refused. It does not say that a page was blocked
as the official Brave would have blocked it: that one also has its own update
time, its regional lists and its owner's settings.

The compiled lists are in `<profile>/*/adblock_cache`. Brave loads them at startup
even with `--disable-component-update`, so a session without lists removes them
as well. Brave writes them again whenever it has lists. This also happens in a
profile named with `REB_BRAVE_PROFILE`. The launcher removes nothing outside the
profile: one whose `Default` folder is a link gets no lists, and does not start
while compiled lists are behind that link.

## Prepare the folder

For the app's option and `shields_lists`:

```sh
python3 tools/check-brave-parity.py components \
  --out "$HOME/.config/origin-trace/shields-lists/default"
```

The folder holds components as an official Brave downloaded them, each at
`<id>/<version>/manifest.json`. Two must be there in exactly one version, or the
session does not start: the default list,
`iodkpdagapdfkphljnddpjlldadblomo/<version>/list.txt`, and the catalog that tells
Brave which lists there are,
`gkboaolpopklhgplhaaiboijnklogmbc/<version>/list_catalog.json`. The `components` command of
`tools/check-brave-parity.py` prepares one from an official Brave with an empty
profile, as the [parity document](brave-parity.md) describes.
Nothing downloads lists during a session: Brave's updater is pointed at an unused
local port.

## Checked on a real browser

`tools/check-shields-lists.mjs`, part of `make check`, runs the launcher against
synthetic lists. On 2026-12-21 four sessions of the v0.6.0 browser ran in this
order on one profile, each opening an owned loopback page that loads scripts from
paths the default list names:

| Session | Known ad scripts from another site | `get_session_context` and the stored record |
| --- | --- | --- |
| With lists | blocked | `loaded`, 1.0.24557 |
| Without | loaded | `off` |
| With lists again | blocked | `loaded`, 1.0.24557 |
| Localhost-only | loaded | `off` |

Brave compiled the lists within a second. Before the launcher removed the compiled
lists, the second session still blocked both scripts.
