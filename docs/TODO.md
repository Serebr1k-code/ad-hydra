# To-do — Hydra to "fully working"

Standing instruction and acceptance walkthrough: `docs/OPERATOR_GOAL.md`.
Working mode: autonomous, no questions, commit each step, keep the tree green.
The main coding is done by GLM-5.3-flash subagents; the integrator owns
contracts, migrations, reviews, commits, pushes and releases.

Status legend: `[ ]` open · `[~]` in progress · `[x]` done

## Done

- [x] Report remediation: spool recovery, verdicts, inline lifecycle, flow identity,
  checker pools, capture health, mirror isolation, Core limits, traffic integrity
- [x] Regex/hex search, packet-size filter, request timeouts, shareable links
- [x] Real decoders (raw, UTF-8, HTTP/1.x, delimiter, fixed-size, length-prefix)
- [x] Flagged streams marked by the configured pattern; first and last 512 KiB kept
- [x] Service form: plain decoder dropdown, framing parameters, traffic handling
- [x] Relay through an nftables redirect only; Guard never binds the service port
- [x] Whole-packet capture end to end (kernel ABI v3), no packet-size limit
- [x] One stored-traffic limit, default 1 GB, oldest evicted first, zstd
- [x] Farm and Flags workflow: Test run, schedule label, plain states, one flag regex
- [x] Frontend: real error codes, decoded stream fields, operator labels
- [x] Live defects found in the lab and fixed: stale rule revisions, inline
  self-teardown, queue rebind race, orphan tables, first-apply deferral, restart
  restore, identical-resend churn, relay UDP rows, large-datagram admission,
  relay mapping descriptor leak, SIGTERM hang, body paging
- [x] Production team1 deployed with backup (`/root/hydra-rc-20261213/prod-backup-*`)
- [x] Isolated lab with live verification: `tests/operator/hydra_lab.py`

## Final state (2026-12-13)

- [x] Second browser pass on the lab: every first-pass fix confirmed, Farm end to end
- [x] Read-only browser check of production: healthy; its findings fixed
- [x] `docs/USAGE.md` (operator guide)
- [x] Release `hydra-latest` published by CI with the kernel object and inline
- [x] Versioned, immutable releases (`vX.Y.Z`) published on a manual dispatch; `--version` and `--mode farm` in the installer
  enforcement compiled in (CI green at `248efe8`)
- [x] Production team1 on the final build (backup under
  `/root/hydra-rc-20261213/prod-backup-*`)

## Open

- [ ] Apply anything the second browser pass still finds broken
- [ ] Kernel attach takes about 15 s on team1; capture and inline start after it
- [ ] Disabling a service that owns rules leaves a rules error until re-enabled
- [ ] Guard keeps its queue socket while it runs (no other process can take it)
- [ ] Report items still open: `repository.rs` batch bound, mirror archive disabled
  after the first error, nft "no such table" text match, fuzz `MirrorRecord::decode`,
  policy per service in Guard status, quota counters in the UI
- [ ] UX follow-ups that need data the UI does not have: per-service "traffic
  flowing", flag rejection reason, retained summary for dead stream links
