# Relay with fake flags — design

Status: approved by operator instruction (`docs/OPERATOR_GOAL.md` §2), 2026-12-13.
This is an explicit product change to the 2026-12-12 "no forwarding" amendment and
is recorded in `DECISIONS.md` when it lands.

## Goal

For a service, the operator can choose **Relay** in the traffic-handling
dropdown. Guard then listens on the service's interface and port and forwards
each connection or datagram to a destination the operator names (another VM).
Optionally, every match of the shared flag regex in the relayed bytes is replaced
by a fake value before the bytes continue, so the other side receives fake flags.

It replaces the forwarding/flag-substitution feature that was deleted with the
proxy plane. It is **not** a restoration of that proxy: no WASM, no rewrite
crate, no HTTP framing, no TLS termination, no response selection.

## What the operator sees

- **Service form → Traffic handling:** `Capture in place` (default, today's
  behaviour) or `Relay to another host`.
- **With Relay:** destination host and port, and **Replace flags with fakes:**
  `Off`, `In responses only` (default), `In both directions`.
- The real service must not listen on the relayed port any more; it runs at the
  destination. The form says so.
- Streams, filters and search show relayed traffic like any other traffic.
- Guard status reports relay listeners as running or failed, per service.

## Wire (additive, `contracts/hydra/guard/v1/guard.proto`)

```proto
message RelayConfig {
  string host = 1;              // IP literal or hostname named by the operator
  uint32 port = 2;              // 1..65535
  FlagSubstitution substitute = 3;
}
enum FlagSubstitution {
  FLAG_SUBSTITUTION_UNSPECIFIED = 0;   // behaves as RESPONSES
  FLAG_SUBSTITUTION_NONE = 1;
  FLAG_SUBSTITUTION_RESPONSES = 2;     // destination -> client
  FLAG_SUBSTITUTION_BOTH = 3;
}
// ServiceConfig: `RelayConfig relay = <next free number>;`
// ApplyServiceSnapshotRequest: `string flag_pattern = <next free number>;`
```

- `flag_pattern` carries the one system flag pattern from Core's settings. It is
  not service state: Guard accepts an updated pattern at an unchanged service
  revision, and an invalid pattern is rejected without touching the running plan.
- No field number is reused or renumbered. Generated Rust comes from the
  `hydra-wire` build only.

## Guard behaviour (`apps/hydra-guard/src/relay/`, new module)

- **Listeners.** One TCP listener and one UDP socket per (interface, service
  port) of a relay service. Apply diffs listeners: stop removed, start added,
  re-point kept ones. A listener that cannot bind is a typed apply error naming
  the service and port; the previous plan stays active (commit-or-restore, as
  the INLINE lifecycle does).
- **TCP.** Each accepted connection opens one upstream connection to the
  destination. Bytes are copied in both directions. Limits: 256 connections in
  total, 5 s connect timeout, 300 s idle timeout, 64 KiB buffer per direction.
- **UDP.** Each client address maps to one upstream socket; mappings expire
  after 60 s idle, at most 1,024 mappings, datagrams at most 65,507 bytes.
- **Fake flags.** A streaming match of the flag pattern runs over the relayed
  bytes in the chosen directions, with a bounded tail (512 bytes) so a match
  split across reads is still found. Each match is replaced, in place, by a
  value of the **same byte length**: letters and digits become random letters
  and digits, every other byte is kept, so a fake still has the shape of a flag
  for the other side. No journal, no restoration, no storage of real values.
- **No blocking of the data path.** The relay never waits on Core, SQLite, the
  spool or telemetry. It hands bounded copies to the telemetry pipeline the same
  way capture does (at most the preview length per read) and continues.
- **No other capability.** No arbitrary-host execution, no packet injection, no
  DNS SRV discovery, no wildcard listeners. The destination is exactly what the
  operator entered for that service.
- **Persistence and restart.** The relay plan is part of last-known-good
  configuration and is restored on restart like the capture scope.
- **Privileges.** Binding a port below 1024 needs a capability Guard may not
  have; the failure is reported as a typed error, never worked around.

## Core behaviour

- `ServiceInput` gains an optional `relay` object; validation lives in
  `hydra_domain::Service::validate` (host non-empty and at most 253 bytes, port
  1..65535, known substitution value). Relay services stay Guard-backed, so the
  startup cleanup that removed proxy-backed services leaves them untouched.
- Core sends `relay` inside the service snapshot and the system `flag_pattern`
  with every service snapshot. Saving the flag pattern pushes it to Guard.
- The OpenAPI snapshot is regenerated; frontend types are regenerated.

## Tests

- Unit tests with loopback listeners only: relay forwards bytes unchanged;
  a flag split across reads is replaced; same length is preserved; `NONE`
  replaces nothing; `RESPONSES` leaves requests untouched; limits are enforced;
  a bind failure keeps the previous plan; restart restores listeners.
- Core validation tests for the service form payload.
- Frontend tests for the traffic-handling dropdown and its fields.
- Live evidence: isolated fixture on team1 only; production containers are never
  touched. Anything not exercised is reported **NOT RUN**.

## Explicitly out of scope

Restoring the proxy, HTTP or framing rewrite, TLS termination, flag journals or
restoration, blocking relayed traffic by filter rules, and any change to how
exploits are executed or flags are submitted.
