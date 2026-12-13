# Traffic Explorer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Read either side of any retained conversation, find a message across all streams or within one, and follow it into history without losing the results.

**Architecture:** Keep the resizable stream list and conversation side by side. Page on stable sequence cursors rather than accumulating the whole archive or slicing off older results at 500. Core supplies search and history; the browser owns selection and display pause.

**Tech Stack:** Vue 3, TypeScript, Bun, shadcn-vue, Rust, SQLite, existing authenticated traffic WebSocket.

**Spec:** `SPEC.md`, `docs/OPERATOR_GOAL.md`, and the operator's Packmate reference for read-only inspection.

## Global Constraints

- Bounded UI windows; explicit gaps, unavailable data and incomplete searches. Keep raw bytes distinct from parsed previews.
- No local Hydra, capture fixture or e2e runs. Keep traffic data out of logs. No new capture or forwarding behavior.
- Dark/OLED surfaces, existing sans labels and monospace data. Red client, blue server, amber flags; label directions in words. Keep controls compact, keyboard operable and responsive.

```text
Traffic  Live / Pause    Search all traffic    Filters    Copy link
Streams or search hits | endpoints   Both directions   Find in stream
service · time · flag  | Client → server  time   bytes
older / newer / live   | Server → client time   bytes   [flag]
                       | Older messages / Newer messages / Latest
```

## Review Focus

1. A match older than 500 messages still opens the exact message.
2. A new search or selection cannot show the previous hit's payload.
3. Live arrivals must not displace a historical window.
4. Binary and HTTP messages remain inspectable even when decoding fails.
5. A hidden tab or reconnect must not silently resume a manually paused feed.

### Task 1: Core search and paging

- [ ] In `apps/hydra-core/src/modules/traffic/{search_tests,ws_tests}.rs` prove a scoped search excludes another flow, returns its message sequence, and can page in reverse. Run `cargo test -p hydra-core modules::traffic` for red.
- [ ] Add optional `flow_id` to search and `stream_sequence` to message hits in `search.rs` and `ws/`. Pass `newest_first` and `include_blocked` on message reads. Preserve old defaults.
- [ ] Verify traffic unit tests and commit.

### Task 2: Conversation and sidebar

- [ ] Test raw/decoded display fallbacks, direction timing and keyboard boundaries in `frontend/src/features/traffic/` with `bun test`.
- [ ] Update `FlowConversation.vue` and `SessionList.vue` for labelled directions, visible flags, readable payloads, focused match and paged history. Preserve terminal, bytes, diagnostics and deep links.
- [ ] Re-run tests and commit.

### Task 3: Integration

- [ ] Test cursor movement, exact hit selection, pause state, stale requests and packet bounds using Bun before implementing.
- [ ] Wire `TrafficPage.vue`, `liveSocket.ts` and `GlobalSearch.vue` to Core and the two panes. Support `flow_id?: string` and `stream_sequence?: number` and keep live events out of paused history.
- [ ] Run frontend tests/build, Core tests, formatting, Clippy, architecture and contract checks. Review the integrated workflow, document usage and commit.
