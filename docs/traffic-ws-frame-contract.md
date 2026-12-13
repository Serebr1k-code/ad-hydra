# Streams WebSocket frame contract (Core backend)

Route: `GET /api/v1/traffic/events/socket`, subprotocol `hydra.traffic.v1`.
Origin must equal the configured Core origin (403 before upgrade). The access token is sent only in
the first `auth` frame (never in the URL or a header), and the server closes 4401 if it is missing
within 5 s, expires, is revoked, or the session changes.

Frames are JSON text. Client frames are capped at 32 KiB; the server rejects binary frames and
oversized frames with 4400. Outbound frames may be larger (history/search carry bytes) but each frame
is ≤1 MiB and each socket queues ≤4 MiB / 64 frames. A frame that cannot be delivered is never
dropped silently: oversize frames produce a `loss` frame (`reason="frame_too_large"`) and a full
queue closes 1013 (`slow consumer`).

## Client → server

`auth`, `subscribe`, `page`, `select`, `messages`, `search`, `resync`, `pause`, `resume`.

`subscribe.query` carries the same filters as `GET /api/v1/traffic/flows` (`repository::Query`) and is
validated by the same function:

```
include_blocked, favorite, after, limit, newest_first, service_id, client_ip, since_ms, until_ms,
transport (1=tcp,2=udp), source_ip, destination_ip, direction (1=c2s,2=s2c), field_path,
field_value, matched_rule, has_flag, min_packet_bytes, max_packet_bytes
```

`limit` defaults to 100 and is clamped to 1..=100. Invalid filters produce an `error`
(`code="invalid_frame"`, non-retryable) and no snapshot. The snapshot and every live event use the
same filter; events that lack a field the filter needs (favorite/blocked/has_flag/advanced filters)
are reconciled against the committed flow record before forwarding, so `favorite=true` does not
silently lose lifecycle events and filtered sockets do not receive out-of-scope flows.

`select` accepts `{request_id, flow_id}`; `flow_id:null` clears the selection.

`messages` accepts `{request_id, flow_id, after?, limit?, newest_first?, include_blocked?}`.
The last two options are additive. Omitting both preserves oldest-first order with
blocked records included. `after` is an exclusive sequence cursor: lower sequences
for newest-first reads, higher sequences otherwise. The UI displays each page
in ascending order regardless of read direction.

`search` accepts `q`, `mode` (`text`, `regex`, `hex`), `scope` (`messages`,
`flows`, `both`), optional `flow_id`, `service_id`, `since_ms`, `until_ms`,
`has_flag`, `after` and `limit` (1–50), with a `request_id`. `flow_id` restricts
the scan to that stream before paging. The UI uses it for **Find in stream**.

## Server → client

`ready`, `snapshot`, `flows_page`, `messages_page`, `selected`, `flow`, `message`, `message_update`,
`counters`, `search_page`, `loss`, `error`, `reauth_required`. Every response echoes the client
`request_id`; frames not tied to a request mint their own.

- `generation` increments on every `snapshot`/`resync`; discard lower generations.
- `snapshot`, `flows_page` and `messages_page` are byte-bounded below the 1 MiB frame cap: when the
  full page would not fit, trailing items are trimmed and `next_cursor` is the last returned item's
  global `seq`, so no row is skipped. A single item too large for the budget fails the request with
  `error code="frame_too_large"` (non-retryable); it is never a `loss`/resync or an empty page.
- `selected` is the authoritative selection confirmation and echoes
  `{type:"selected", request_id, generation, flow_id, flow}` where `flow` is the **real**
  `Traffic::flow` object (same shape as `GET /api/v1/traffic/flows/{id}`, including `favorite`,
  `blocked`, `has_flag`, `closed`, endpoints and `rule_hits`). It is emitted for every selection,
  including search hits outside the loaded page. An unknown or unreadable id is never a `selected`
  frame with `flow:null`: the socket emits `error code="flow_unavailable"` instead, never a
  fabricated placeholder.
- `flow`/`message` events are byte-identical to SSE `traffic` data plus, for messages,
  `display_text` and `flag_spans` (UTF-16 offsets into `display_text`). Live opens
  carry the retained flow's `seq` when available. Capture messages and updates
  carry `stream_sequence`, stable across revisions. These are additive fields
  so the browser can page back after the initial snapshot rolls off. Lifecycle events keep the
  legacy `blocked`/`has_flag` decoration; message events remain the canonical SSE payload, with no
  derived `blocked`/`favorite`/`has_flag` injection. Streams reconciles missing visibility against
  the committed flow for subscription filtering instead.
- `message_update` is the additive live capture milestone (not a second conversation row):

  ```json
  {"type":"message_update","generation":1,"capture_generation":8192,"flow_id":"...",
   "message_id":"...","stream_sequence":123,"revision":7,"state":"partial","direction":1,"prefix_len":8192,
   "body_bytes_seen":8192,"has_body_length":true,"body_length":1048576,"preview_mode":"delta",
   "preview":"...","preview_offset":4096,"preview_truncated":false,"entire_parse":false}
  ```

  The two generation fields are different values and must never be interchanged: `generation` is the
  WS session/selection generation used only for the socket's stale-frame guard, while
  `capture_generation` is the exact capture-store generation and is the **only** value a client may
  send as the body-fetch `generation` guard. A client that receives no `capture_generation` (an older
  Producer) must keep the row's existing capture generation and must not copy the session value or
  infer one from `prefix_len`. REST message rows keep their own `generation` = captured prefix.
  Clients merge the frame by `message_id` and keep the row with the highest `revision`; a lower or
  equal revision never replaces newer truth (equal revision may fill display-only annotations). It
  never appends a row per milestone. `state` is the capture parse state (`started`, `pending`,
  `partial`, `final`, `incomplete`, `opaque`, `aborted`); it is independent of body availability and
  retention. `preview` is a display-only string and is never parsed as HTML or fed back as parser
  input. The final authoritative row still arrives as a `message` frame; `message_update` does not
  replace it.
- Raw bytes are fetched with the authenticated bounded route
  `GET /api/v1/traffic/messages/{id}/body?offset=&limit=&generation=` (`limit` ≤262144, default
  65536). It returns `application/octet-stream` with `X-Hydra-Total-Len`, `X-Hydra-Generation` and
  `X-Hydra-Eof`; `409` means pending or a generation mismatch, `410` means evicted/expired/
  unavailable, and `404` means the message is unknown. Error bodies are `{"error":"<code>"}` with
  codes `not_found` (Core's current Task 8 build emits `notfound`; clients accept both), `pending`,
  `generation_mismatch`, `evicted`, `expired`, `unavailable` and `store_tail_lost`; a `503` means
  the read is temporarily unavailable. Every request is audited. The UI sends the
  row's `generation` when present, re-checks availability on every open, and renders only a bounded
  hex window (256 rows) per 64 KiB page. Text and hex use the same byte range.
- `search_page` items carry `snippet`/`spans`/`flag_spans`/`has_flag` and a
  `stream_sequence` on message hits (`null` on flow hits). This sequence matches
  the message cursor; use `after=stream_sequence-1` in ascending order to include
  the hit and `after=stream_sequence` in descending order for preceding messages.
  Verify `message_id` because retention can remove the hit between reads.
  Text and regex cover decoded fields and stored capture text; hex matches
  retained bytes. Check `coverage` for skipped or unavailable rows. `snippet` is a
  bounded display window around the first match. `truncated`/`continuation` say whether the bounded
  unit stopped and whether `next_cursor` must be followed; the cursor is the last row actually
  **scanned** (hit or not) and is only valid for the scope that produced it.
- Highlight spans are display annotations from the configured Core highlight pattern; `has_flag`
  remains the finding truth and is never derived from spans. The pattern is recompiled when
  `/api/v1/system/settings` saves a new `flag_pattern`, so Streams highlighting is live.

## Audit

Every `search` attempt/result is audited with `{source, query_bytes, status, scanned, code}` — the
query text is never logged, stored or returned. Search runs in a spawned task with a hard 5 s
timeout, so ticks (token expiry, revocation) stay responsive while a search is in flight.

Close codes: 4400 invalid frame, 4401 auth/expired/revoked/sid switch, 4429 per-actor socket cap,
1013 slow consumer.
