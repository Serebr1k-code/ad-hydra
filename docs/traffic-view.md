# Traffic view

Select a service above the session list, then select a TCP stream or UDP conversation to follow its
conversation. Each card has a left stripe with its configured service color, with automatic
palette colors for services without an explicit choice. Set colors in Services.
The service dropdown uses the same colors. Refreshes and pagination
keep those colors unchanged.

**Show blocked** is unchecked by default. Streams with an actual enforced HTTP
block, TCP close, UDP drop or exceeded blocking rate limit are hidden. Checking
it includes those streams and labels them **Blocked**. A TCP stream is classified
as blocked when any such action occurred in the connection, including a later
request in an existing connection. Shadow hits, alert/log matches, and ordinary
backend HTTP errors do not classify traffic as blocked. A live connection can
appear before a blocking decision arrives; it disappears when that decision is
received if Show blocked is unchecked.

Connections with a retained flag finding have an amber **Contains flag**
label. The shared flag pattern is configured in Settings. A highlighted
match is a display annotation; the stream badge comes from the stored
finding. Blocked streams can also contain
findings: check Show blocked to inspect them. Defensive findings retain value-free flow/service metadata only; own_exposed flag values and digests are removed from the flag vault. Captured conversation bytes, traffic history and pre-migration backups can still contain observed traffic bytes.

## API and compatibility

Flow list/detail return boolean `blocked` and `has_flag` metadata. Message lists
also return these fields; message blocking uses matching message IDs or flow-wide
hits. `include_blocked=false` filters before pagination on flow/message lists.
Omitting it retains the API's previous behavior (include all). The console sends
it explicitly according to the checkbox. An existing `has_flag` query still works.

A committed critical finding emits redacted SSE `flag_detected` metadata containing
only kind, flow ID, service ID and `has_flag=true`. Flow lifecycle notifications
include retained classification, including findings arriving before normal flow
telemetry. Existing SSE loss/catch-up behavior remains in place.

Protobuf `RuleHit.blocked` (field 5, additive) indicates an actual blocking action,
including an exceeded rate limit. Legacy enforced block/drop hits are recognized
from their action codes. Older rate-limit hits cannot distinguish an exhausted
quota from a permitted request and remain unclassified. Upgrade both binaries to
classify new rate-limit events accurately. No storage migration is needed;
classification reads retained rule events and indexed flag provenance. Indicators
last as long as their underlying bounded event retention.

## UDP support

The default list includes TCP and UDP; cards identify their transport. UDP groups datagrams by client peer until the idle timeout (30 seconds by default). Incoming and outgoing decoded messages arrive through the same live events as TCP. The stream viewer, service selection, flag indicators and blocked checkbox work with these conversations. Closed UDP conversations support the same authenticated history API, raw views and saved-traffic filter preview as TCP. Replay feeds each retained datagram separately, preserving empty datagrams and arrival order; raw-byte matches never span datagram boundaries. A truncated capture reports a partial prediction.

Both transports support raw bytes and UTF-8. UDP `body.size`/`packet.size` count each datagram's bytes; `transfer.bytes` accumulates separately per direction within the UDP session.

Use **Show bytes** for hex, UTF-8 and ASCII views of a retained datagram. Search never joins text across datagrams.

## Streams WebSocket

The Traffic page opens one page-scoped WebSocket at `GET /api/v1/traffic/events/socket` with subprotocol `hydra.traffic.v1`. Stream snapshots, history pages, live events, counters and search results arrive on that socket. The byte viewer fetches authenticated HTTP body pages on demand. See the [frame contract](traffic-ws-frame-contract.md).

The access token is sent only in the first in-band `auth` frame (within 5 seconds); it is never placed in the URL. The client re-authenticates every 45 seconds, before the 60-second access token expires. If the socket drops it reconnects with bounded 1–5 second backoff, re-subscribes the current filters and re-selects the open stream. Live status is shown only after the server's `ready` frame and a successful Core reachability check. Hiding the tab pauses server pushes; showing it resumes and re-snapshots.

**Search all traffic** searches across retained records independently of the visible list. Text and regex cover decoded fields and stored capture text; hex uses retained bytes. **Find in stream** searches only the chosen stream's messages. Each record is searched separately. Use **Continue search** or **More results** when more history is available. The coverage count describes the current range only.

Selecting a message hit opens its surrounding exchanges. The viewer checks the message ID before highlighting it and reports a missing match if retention has already removed it. **Pause live** freezes the display through tab switches and reconnects. Search and manual history reads remain available.

## Saved TCP and UDP history limits

Core stores zstd-compressed traffic under one configurable total budget across services, **1024 MiB** by default. Change it in **Settings → Traffic history**. There is no separate age limit. Under quota pressure, retention prioritizes the first and last 512 KiB of a flagged stream, counting both directions in arrival order. The viewer marks a known missing middle. The 64 KiB byte viewer pages are a display limit, not a capture or retention cap.

## Terminal stream view (2026-10-22)

The Stream view selector offers **Decoded conversation** and **Stream · terminal**. UTF-8 services open in the terminal by default. For raw traffic use **Show bytes** on the message.

The terminal uses [xterm.js](https://xtermjs.org/docs/api/terminal/classes/terminal/) to render captured prompts, input and output, ANSI colors, carriage returns, backspaces and cursor controls. It is read-only: it has no shell, PTY or network input connection. No outgoing-data, clipboard or link-opening addon is attached; OSC links have a no-op handler. Bare LF is displayed as a line break from a non-PTY source. Both directions share one capture-order transcript; the direction selector can show either side separately. Decoded fields and raw hex remain available separately.

Live playback consumes parsed `utf8.text` events, never a raw packet gRPC stream. Indexed messages and SSE expose `stream_sequence`, the committed message insertion order, so packets sharing a millisecond retain their order. Duplicate events/messages do not duplicate displayed text. Xterm writes are serialized with one coalesced pending transcript, so direction changes and live-to-saved replacement cannot leave queued text from the previous view.

The terminal shows a bounded transcript of the loaded messages. Use the history controls to change the window. Scrolling away pauses following; **Follow output** returns to the bottom. Capture loss and partial history stay visible. Unknown close details are not exposed, and unavailable bytes cannot be reconstructed.


### Direction colors and invalid UTF-8

Terminal text uses red for client input and blue for server output. Invalid UTF-8 is displayed as yellow bracketed hex, for example `[ff]`; a valid UTF-8 replacement character remains ordinary text. Direction colors take precedence over payload SGR colors. Cursor controls remain supported; payload SGR and terminal string commands (including OSC) are consumed. The on-screen legend identifies the colors.

New live UTF-8 events optionally include `utf8.spans`: an ordered list of text values and exact invalid-byte values. `utf8.text` stays compatible with replacement-character decoding for existing consumers and rules. Each message is bounded to4096 text bytes and64 spans. Saved history validates the retained bytes independently, including incomplete final sequences, and respects per-direction UTF-8 state. Old parsed-only events cannot recover bytes already replaced by the older decoder; their saved byte history can. Incomplete final code points appear as hex when closed history is loaded.

### Filter match direction

Every condition row has its own **Direction** selector: Both directions (default), Client → server, or Server → client. Each choice persists on edit and applies to TCP/UDP live enforcement and saved-stream previews. Different rows can use different sides. Outside its selected side, a condition is inapplicable even when inverted or inside a NOT group. Conditions evaluate one message at a time: use OR for a client-only condition or a server-only condition; AND between opposite exclusive directions cannot match one message. There is no request/response correlation state. Existing whole-filter direction guards restore as matching direction values on every condition row when edited. On TCP, Block transfer closes the full connection; Block HTTP request remains a client-request action.


## Decoded history storage

Session metadata, events and parsed messages use compressed SQLite backing tables with bounded JSON views. Payload byte accounting excludes SQLite page/index overhead.

Migration25 compresses existing rows, restores missing parsed-message indexes from complete retained message events in event order, and recovers session cards when retained opening telemetry supports them. It cannot recover data deleted from every retained copy. Recovered old cards are newly indexed during migration; their displayed timestamps retain the original capture time. Message fields, pagination, saved-field filtering and stream previews use the same public API. Administrative SQLite tools can inspect `traffic_*_zstd` backing tables directly for counts/compressed sizes; logical `traffic_flows`, `traffic_messages`, and `traffic_events` views need Core's bounded `hydra_text` SQLite function. Downgrades require restoring the pre-migration SQLite backup.


Per-condition direction serializes as `{ "direction": "client_to_server", "scoped": { "field": "utf8.text", "op": "contains", "value": { "type": "string", "value": "hello" } } }`. Server direction uses `server_to_client`; Both directions omits the wrapper. Scope wraps the condition including any condition negation. Core and Proxy must both support the additive rule-expression wire node. Upgrade Proxy first, then Core. Older binaries cannot load rules containing the new scoped expression; remove those scopes or restore the pre-upgrade configuration before downgrading.


## HTTP inspection layout

HTTP request/response messages in Decoded conversation show a method/target or status/reason headline, ordered header rows, repeated decoded query parameters, optional trailers and the retained body. Headers are visible by default and retain original spelling, duplicates and value whitespace. The request target is shown unchanged above its decoded query parameters. JSON bodies offer Formatted JSON and Text: formatting preserves original numeric tokens, duplicate keys, escape sequences and string content; Text is the exact retained preview. Captured HTML is displayed as text. Truncation and absent binary/encoded text previews are explicit; Captured bytes opens the existing byte viewer. Original protocol fields remain under Inspect fields. This same component appears in filter stream previews.

This is presentation of existing decoder output: HTTP framing support, body preview limits, retained byte tails and opaque/encrypted passthrough are unchanged. Pretty JSON accepts at most16,384 UTF-16 code units of input,32 nesting levels and65,536 UTF-16 code units of output; header and query tables inspect at most128entries, with explicit truncation notices.

## Services and TCP mirroring

Services shows Name, a square-only Color control, Transport, Listener, Destination, Decoder and Buttons. Edit can set a friendly name; existing IDs and historical records remain stable. Names also appear in service selectors and metric headings. Click the colored square for the existing palette/custom color dialog. Status is shown with the name.

Click **TCP mirroring** on the service row to open its existing forwarding settings. Enable it explicitly, choose an enabled Farm team and target port, then configure the flag pattern/framing and Save service. Requests go to that configured team with matching flag substitutes; known substitutes are restored in replies. Opening the panel leaves mirroring disabled when it was disabled. Available TCP framing remains HTTP/1.1, delimited or length-prefixed; unsupported TLS/compressed/signed payload rewrites still need an adapter. UDP uses the Forwarding action and datagram framing. Destination displays the effective configured endpoint.
