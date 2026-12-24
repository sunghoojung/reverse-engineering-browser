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
it stores all of this like the page's own. A WebSocket the lists refused says so
too, in a browser built with patch `0030`. Redirects, removed parameters and
hidden elements are not marked
([what Shields did](../../protocol/native-network-v3.md#what-shields-did)).

## How to know what a session had

The launcher copies the lists into the profile as their only version, removes the
lists Brave compiled in earlier sessions, starts Brave and waits up to 30 seconds
for it to compile the new ones. In a session the app started, every wait of the
launcher ends by second 45, because the app gives up on a start after 60: a start
that is late says what its time went to, and one that only lacks Brave's answer
about the lists opens as `not_confirmed`. The answer is stored with the session as
`shields_lists` in `capture-configuration-v1.json`, and `get_session_context`
returns it as `capture_options.shields_lists`:

| `state` | Meaning |
| --- | --- |
| `off` | No lists. |
| `loading` | Given to Brave, which has not compiled them yet. |
| `loaded` | Brave compiled all of them at this start. `default_list_version` and `default_list_sha256` name the default list. |
| `not_confirmed` | Given to Brave, which had not compiled every one when the start went on. Whether it blocks is not known. |
| `unknown` | The session holds no such record, as every session before this one. |

The profile's own filters apply beside the lists: the custom filters written in
brave://settings/shields/filters and the lists it subscribes to there. `custom_filters`
and `subscribed_lists` say how many, counted in the profile before Brave started,
and never which, because their text can name the sites a person visits. A rule
Brave cannot read counts too: Brave leaves it out without a word. A subscribed list
that Brave had not downloaded before the start does not count. Both are 0
without lists, because Brave then applies none, and null in a session from before
they were counted.

The session header shows the same: **Filter lists off**, **Filter lists** with
the default list's version and the profile's own filters, or **Filter lists not
confirmed**.

`loaded` means that Shields blocks by the lists. Brave compiles them in two
groups, those that may block a site's own requests and all others, each only once
it has every list of the group, and writes `engine0.dat` and `engine1.dat`; the
launcher waits for both. Brave never says which list it left out, so the launcher
refuses a start, with the cause, when

- the folder's catalog is damaged, does not name Brave's default list, does not
  enable it, or has it for another system only;
- the profile turned the default list off, where the catalog lets it;
- the profile has Shields' blocking of trackers and ads disabled for every site;
- the folder lacks a list that the catalog or the profile turns on. The message
  names each one.

It does not mean that a page was blocked as the official Brave would have blocked
it: that one also has its own update time, its regional lists and its owner's
settings. A site for which the profile turned Shields off is not blocked either.

The compiled lists are in `<profile>/*/adblock_cache`. Brave loads them at startup
even with `--disable-component-update`, so a session without lists removes them
as well. Brave writes them again whenever it has lists. This also happens in a
profile named with `REB_BRAVE_PROFILE`. The launcher removes nothing outside the
profile: one whose `Default` folder is a link gets no lists, and does not start
while compiled lists are behind that link.

One launch at a time holds a profile, from before it touches the lists until its
Brave is gone: `<profile>/.origin-trace-launch` names its launcher by PID and
start time. A start that finds a live one waits up to 10 seconds, then names the
session. A start that finds a dead one takes the profile over. Looking and taking
are one step under a kernel lock on `.origin-trace-launch.lock`, so two starts
never both take it.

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
`gkboaolpopklhgplhaaiboijnklogmbc/<version>/list_catalog.json`. Every other list
the profile turns on has to be there too. The `components` command of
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

On 2026-12-22 the v0.6.1 browser ran sessions as the app starts them, with
synthetic lists under Brave's own catalog and an owned loopback page:

| Folder and profile | Session |
| --- | --- |
| Complete folder, new profile | `loaded` after 7 to 12 seconds; the scripts named by the default list and by a list of the other group blocked |
| One custom filter in the profile | `loaded`, `custom_filters` 1, its script blocked |
| One subscribed list, downloaded | `loaded`, `subscribed_lists` 1, its script blocked |
| Shields' blocking off for every site, or the default list turned off | refused with that cause; before, `loaded` and nothing blocked by the default list |
| Folder without one of the lists that are on | refused by name; before, `loaded` or `not_confirmed` with part of the lists |

On 2026-12-24 a development build of the v0.6.2 sources opened an owned page, once
with lists that inject a script, refuse one script and answer another with a
stand-in, and once without lists:

| | With lists | Without |
| --- | --- | --- |
| Scripts Shields ran | 5 stored as `shields_injected`, two of them holding the injected script | 5, all Brave's own wrappers, marked the same |
| The page's inline scripts, `eval`, `new Function` and event handlers | stored as the page's | the same |
| The refused script | `request_failed` with `blocked_by_shields` | loaded |
| The answered script | reads Replaced | the real one |

Starts on one profile at one moment were run in 500 rounds each of two, three and
four, and 100 of eight: never two holders. `REB_CLAIM_ROUNDS=500 node
tools/check-shields-lists.mjs` repeats the first three. Of 80 launches stopped
at a random moment, half of them killed, none kept the next one from starting.
