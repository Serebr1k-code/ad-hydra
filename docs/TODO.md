# To-do — Hydra to "fully working"

Standing instruction and acceptance walkthrough: `docs/OPERATOR_GOAL.md`.
Working mode: autonomous, no questions, commit each step, keep the tree green.
The main coding is done by GLM-5.3-flash subagents; the integrator owns
contracts, migrations, reviews, commits, pushes and releases.

Status legend: `[ ]` open · `[~]` in progress · `[x]` done

## Done in the working tree, not yet committed

- [x] Capture spool recovery, verdict correctness, inline lifecycle, unavailable policy
- [x] Flow identity, checker pools, capture health reporting, mirror isolation
- [x] Core limits (sign-in throttling, bounded output, audits, flag queue)
- [x] Traffic integrity, editor and reconnect fixes, shareable links, offline scratchpad
- [x] Regex/hex search, packet-size filter, request timeouts
- [x] Real decoders (raw, UTF-8, HTTP/1.x, delimiter, fixed-size, length-prefix)
- [x] Flagged-stream marking and head/tail protection
- [x] Service form (decoder dropdown, framing parameters, traffic handling)
- [x] Farm and Flags workflow pass (errors, confirmations, Test run, plain states)
- [x] Relay backend, first version (Guard takes the port — to be replaced by 2)

## 1. Integrate and save the current tree

- [~] Full checks: fmt, clippy, check, workspace tests, contracts, architecture, frontend build
- [ ] Commit in steps by area, push, confirm CI

## 2. Relay: nftables redirect only

- [ ] Remove the "Guard takes the port" mode
- [ ] One nftables redirect rule per relay service in front of a Guard listener on a high local port
- [ ] Stay clear of conntrack reply mapping (container-published ports); no redirect loops
- [ ] Rule follows the service configuration; failure keeps the previous plan and is reported in status
- [ ] Update `docs/superpowers/specs/2026-12-13-relay-with-fake-flags-design.md`, `DECISIONS.md`, `AGENTS.md`
- [ ] Unit tests on the rule text and lifecycle; live check on team1

## 3. Capture without a packet-size limit

- [ ] Kernel ABI bump: record carries the whole packet payload (today 512 bytes)
- [ ] Ring sizing and verifier static checks (`scripts/build-ebpf.sh`, B3/B5); rebuild the object
- [ ] Userspace: decode buffers, flow preview limits, history preview, spool record limit
- [ ] Core: row limit for preview and original bytes, diagnostics and search per-row caps
- [ ] Live check on team1: whole packet visible in Streams

## 4. Storage limit from configuration, default 1 GB

- [ ] One limit for stored traffic size, read from configuration, default 1024 MiB
- [ ] Oldest traffic evicted first; first and last 512 KiB of a flagged stream evicted last
- [ ] zstd compression for stored traffic (already used; confirm level and accounting)
- [ ] Settings field in the UI and the operations file key
- [ ] Remove limits that contradict "only the database size is limited"

## 5. Frontend follow-ups

- [ ] Stream view shows decoded fields for HTTP and framed decoders
- [ ] One shared error-code mapping; thread the real server code through the API client
- [ ] Guard status page shows relay listener state
- [ ] Switch service form wire shapes to generated types

## 6. Report items still open

- [ ] Scheduler/limits: `repository.rs` batch bound below the real batch size
- [ ] Mirror archive disabled after the first error until re-apply
- [ ] nft "no such table" detected by English stderr text
- [ ] Audit before the Guard body read (R34); fuzz `MirrorRecord::decode` (R33)
- [ ] Verify: `payload_budget_bytes` `admission_full`, archive clock zero fallback, R38
- [ ] Re-check finding 13 on the current frontend path
- [ ] Policy per service in Guard status (R3); quota counters in the UI (R17); worker-death tests (R6)
- [ ] Kernel generation slot (R14) — deferred, needs a kernel/ABI change
- [ ] Update `docs/report-remediation.md`

## 7. Team1 verification and documentation

- [ ] Build release binaries, deploy Core and Guard to team1 (never touch production containers)
- [ ] Pair smoke and isolated fixtures: capture, inline blocking, relay redirect, Farm run, flags
- [ ] Manual checks V1–V10 of the report where possible; record NOT RUN for the rest
- [ ] GLM-5.3-flash agent drives a real browser (Playwright) through every page on team1: services, Streams, filters, Farm, Flags, Settings. Not a fixed script
- [ ] In parallel: GLM-5.3-flash UX reviewer — the web UI must be usable by operators, not developers; it must not look like a generated API console
- [ ] Write `docs/USAGE.md` (operator guide, no internals)

## 8. UI/UX review and release

- [ ] Apply the UX reviewer's advice (agent, not fixed script); re-run checks
- [ ] Tag, GitHub release, push; deploy the final release to team1
