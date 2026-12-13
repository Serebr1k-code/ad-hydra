# Report remediation — disposition

Source: `reports/REPORT.md` (review of `8e5553d`, not tracked in Git). Every item
was re-checked against the code at the working tree; a line match in an older
revision is not treated as evidence. Legend: **fixed** (regression test named in
the task report), **already fixed**, **retired** (target deleted with the proxy
plane), **partial**, **open**, **NOT RUN** (needs a live host).

Task reports with test names: `.superpowers/sdd/2026-12-12-report-remediation-and-traffic/task-*-report.md`.

## Critical and high findings

| # | Finding | Status |
|---|---|---|
| 1 | `drop_datagram` never blocks in INLINE | fixed — terminal UDP drop; TCP refused at compile |
| 2 | INLINE lease refresh is a no-op on nft | fixed — one atomic delete+add batch. Manual check 1 confirmed the nft 1.0.9 behaviour on team1 in an isolated namespace (`add counter` on an existing counter: exit 0, value unchanged) |
| 3 | Spool quarantine breaks the read position | fixed |
| 4 | Spool quota stays occupied after quarantine | fixed |
| 5 | Rejected update removes the active plan | fixed — preflight, commit-or-restore, explicit degraded status |
| 6 | Declared unavailable policy not applied | fixed — policy plumbed; unset/allow unchanged; deny outside INLINE refused; `unavailable_deny` counter added to status |
| 7 | Unsent verdict is lost | fixed — counted once, never duplicated |
| 8 | Full NFQUEUE queue losses not counted | addressed in code; live behaviour **NOT RUN** (manual check 2) |
| 9 | Counter read error looks like "no data" | fixed — unavailable reason reported |
| 10 | Full submission queue loses the flag and fails the run | fixed — flag always saved, enqueue best-effort, audited |
| 11 | WebSocket `selected` with `flow: null` | fixed — `flow_unavailable` error |
| 12 | Rule editor changes NOT over a direction | fixed |
| 13 | Python checker id collision overwrites another | proxy-era path retired; current programs use server-minted ids. The frontend path mentioned by the trace was **not re-verified** |

## Medium findings

| Area | Finding | Status |
|---|---|---|
| Core | flag matches over 256 bytes dropped | open — left as the bounded ceiling by design |
| Core | saturated DB pool fails the run | fixed — bounded wait before "database busy" |
| Core | global login limit, timing oracle | fixed — per-account budget, 429, equal work for unknown accounts |
| Core | unbounded pip output | fixed |
| Core | submitter errors returned as 400 with internal text | fixed — 409/503 with redacted messages |
| Core | run eviction without audit | fixed |
| Core | invalid saved submitter config stops startup | fixed — degrades, audited |
| Traffic | favorites mutex / eternal pending / false 409 | retired — `favorites.rs` deleted |
| Traffic | mirroring timestamps in seconds | fixed |
| Traffic | retention cascade deletes other markers | fixed |
| Traffic | `updated_ms` holds bytes | fixed |
| Guard | `on_incomplete = deny` ignored for Python rules | fixed |
| Guard | first Python `Unknown` is terminal | fixed — continue to a later match |
| Guard | retransmission glues the stream window | fixed |
| Guard | tombstone duplicates reset generation | fixed |
| Guard | older rule snapshot accepted | fixed — `stale_revision`; identical retry only |
| Guard | dead engine left after deactivate | fixed |
| Guard | lazy rebind after `remove_all` | fixed — no rebind after deactivate |
| Guard | `resolved_through` not rolled back | fixed |
| Guard | lifecycle mutex held during evaluation | fixed — separate engine lock |
| Guard | timed-out drain detached | fixed — aborted |
| Frontend | repeated `ready` re-subscribes every 45 s | fixed |
| Frontend | empty message panel after reconnect | fixed — reloaded once |
| Proxy | checker + forwarding conflict | retired |

## Low findings

| Finding | Status |
|---|---|
| artifact file left when the exploit insert fails | open |
| install lock ignores the deadline | fixed |
| scheduler tick error swallowed, retried every second | open |
| no `frame-ancestors` on the console | fixed |
| audit row per submitter poll | fixed — throttled |
| live event without `occurred_ms` passes time filters | fixed |
| favorites count includes `removing` | retired |
| `SERVICE_BYTES + MAX_BATCH_BYTES` below the real batch bound | open |
| mirroring mutations without Origin check | fixed |
| `poll_history` blocks the socket loop | retired |
| `CONFIG` map never written | fixed |
| `scope_miss` counted as loss | fixed (userspace) |
| mirror budget ignores in-flight bytes | fixed |
| mirror `pop_next` starves policies | fixed |
| failed frame write leaves a file outside accounting | fixed |
| first archive error disables the archive until re-apply | open — bounded-failure behaviour unchanged |
| archive clock falls back to zero | not verified |
| checker program symlink / loose mode accepted | fixed |
| nft "no such table" matched by English stderr text | open |
| `payload_budget_bytes` unreachable `admission_full` | not verified |
| rate-limit cardinality exhaustion fails closed for new keys | fixed — explicit `state_exhausted` |
| skb padding included in `raw.bytes` | fixed — bounded by IP/UDP lengths |
| all IPC errors collapsed to `WorkerExited` | fixed |
| late packet after FIN/RST uncounted | fixed |
| `get_flow_history` without provenance | gated — refuses every read; the request message carries no actor yet |
| `on_exceed` code asymmetry | unreachable — compile rejects first |
| WASM input ceiling / rewrite framing / forwarding journal / proxy HTTP buffer / `body_size` | retired with the proxy plane |
| non-finite `Double` values | fixed in the editor; backend unchanged |
| editor refuses saved decimal values | fixed |

## Recommendations

| # | Status |
|---|---|
| 1, 2, 4, 5, 7, 9, 10, 11, 13, 15–16, 18–21, 22–29, 30, 35–37, 41 | fixed (5: live lease behaviour beyond check 1 **NOT RUN**) |
| 3 | partial — policy reaches evaluation and a deny counter is reported; the per-service policy is not shown in status |
| 6 | partial — worker death and full-queue tests exist; Guard death and "no listener" were not added |
| 8 | fixed — bounded wait replaces `try_acquire` |
| 12 | not verified |
| 14 | partial — `scope_miss` fixed; the kernel generation slot is not implemented (needs a kernel/ABI change that cannot be built or run locally) |
| 17 | partial — degradation is audited; quota counters are not shown in the UI |
| 31, 32 | already fixed at baseline; regression test added for 31 |
| 33 | partial — `decode_record` mutation tests added; `MirrorRecord::decode` not fuzzed |
| 34 | open — audit before the Guard body read not changed |
| 38 | not verified |
| 39, 40, 42, 43 | retired targets; live equivalents not added |

## Manual checks

| # | Check | Status |
|---|---|---|
| 1 | nft `add counter` on an existing named counter | **done live** — team1, isolated namespace, nftables 1.0.9 |
| 2 | full NFQUEUE: `/proc/net/netfilter/nfnetlink_queue` vs `queue_overflow` | NOT RUN |
| 3 | spool writer panic → quarantine → replay | NOT RUN live (unit tests cover the sequence) |
| 4 | `scope_miss` on an interface with foreign traffic | **observed live** on production — counted and shown in the loss map, not treated as loss; Guard not degraded |
| 5 | `Handle::block_on` from `spawn_blocking` | NOT RUN |
| 6 | 32 concurrent DB operations | NOT RUN live (unit test covers the saturated-pool wait) |
| 7 | repeated `ready` after 45 s with several pages loaded | covered by socket tests and a lab browser pass; not timed live |
| 8 | reconnect during a selection | **done live** in the lab browser pass (messages reload after reconnect) |
| 9 | `traffic_quota_state.updated_ms` | NOT RUN live (unit test covers it) |
| 10 | truncating one message of a flow with three markers | NOT RUN live (unit test covers it) |

## Live verification on team1 (2026-12-13)

An isolated lab (`tests/operator/hydra_lab.py`: a second Core+Guard pair in its
own namespaces) exercised the release build on the same kernel as production.
Passed live: kernel ABI 3 load and attach; whole packets (60 kB UDP datagram,
60 kB TCP download); relay through the nftables redirect for TCP and UDP with
fake and real flags; inline blocking after a clean start, after re-applies and
after a crash-restart; rule changes on a running Guard; flagged streams without
a Settings save; Guard restart with capture, inline and relay restored; body
paging of a 60 kB message; Farm run end to end through the UI.

Defects found live and fixed in this change: stale rule revisions on a running
Guard; inline self-teardown; queue rebind race; orphaned inline tables; first
inline activation deferred; restart restore of the kernel scope; silent startup
activation failure; identical-snapshot churn on both sides; relay UDP rows
collapsed by message id; large datagram refused when decoded fields overflow an
event; UDP relay mappings exhausting file descriptors; SIGTERM hang; body reads
failing on the default page size; flag pattern not seeded at startup.

Known limits left open: kernel attach takes about 15 s on this host, during
which nothing is enforced; disabling a service that owns rules leaves a rules
error until it is enabled again; Guard keeps its queue socket while it runs.

## Six refuted items

Left unchanged, as the report recommends.
