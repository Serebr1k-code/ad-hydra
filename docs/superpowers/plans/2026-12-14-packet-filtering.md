# Packet capture and filtering

Operator amendment: allow a synchronous bounded byte match on arrival for an
already published Inline rule. Asynchronous observations still cannot decide
the packet just captured. Use a single atomic compiled map rather than a second
rule language or a general regex engine in the kernel. Preserve NFQUEUE for
every miss and unsupported case. Test only in isolated team1 fixtures.

- [x] Trace short records through capture and storage; test payloads beyond 4096 bytes.
- [x] Test binary matching, mode, action, direction, precedence and replacement.
  Add a Shift-And mask table to hydra-ebpf-common, publish from the compiled
  snapshot under the supervisor lock and count TCX drops independently.
- [x] Verify Python creation, application, checker decisions and removal in the isolated lab.
- [x] Build and check contracts, run unit suites and isolated pass/block controls.
- [x] Review rule priority, worker startup, and history duplication; document limits.
- [x] Verify the operator workflow in Chromium and the cross-segment diagnostic.

Release gate: after push to main, verify that `hydra-latest` points at the
tested commit and the archive contains matching binaries and checksums.
