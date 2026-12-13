# Hydra isolated lab (team1)

`tests/operator/hydra_lab.py` builds a temporary, fully isolated Hydra
Core+Guard pair on the team1 VM for live verification and browser walkthroughs.
It runs **on the VM as root** and touches only:

- network namespaces `hlab_srv` / `hlab_cli` joined by veth `hlab_s`/`hlab_c`
  (192.0.2.1/30 ⇄ 192.0.2.2/30, MTU 65000 so a 60 000-byte UDP datagram is one
  packet),
- files under `/root/hydra-rc-20261213/lab/`,
- processes recorded in `lab/run/*.pid`,
- the lab Core's loopback HTTP port.

It never touches systemd, `/etc/hydra`, `/usr/local/bin`, `/var/lib/hydra-*`,
docker, the host nft ruleset, or any other namespace: the lab Guard owns only
`hydra_inline_*` / `hydra_relay_*` tables **inside `hlab_srv`**.

## Commands (on the VM)

```bash
python3 /root/hydra-rc-20261213/lab/hydra_lab.py start   # build and leave running
python3 /root/hydra-rc-20261213/lab/hydra_lab.py status  # units + revisions (no secrets)
python3 /root/hydra-rc-20261213/lab/hydra_lab.py verify  # checks A-G, lab/verify_report.txt
python3 /root/hydra-rc-20261213/lab/hydra_lab.py stop    # removes only what it created
```

`start` also writes `lab/fixtures.py` (echo/large/UDP/secret fixture services,
fixed flags in `lab/flags.txt`), `lab/generator.py` (background traffic in
`hlab_cli`, observations appended to `lab/traffic.log`), `lab/probes.py`
(single-shot probes used by `verify`), and `lab/guard.toml`.

## Lab layout

| Piece | Where |
|---|---|
| Guard config / state / spool | `lab/guard.toml`, `lab/guard/` |
| Guard process | inside `hlab_srv`, log `lab/logs/guard.log` |
| Core database + JWT key | `lab/core/hydra.sqlite3`, `lab/core/jwt.pem` |
| Core operations file (flag pattern + host runtime) | `lab/operations.json` (0600) |
| Core process | host, loopback HTTPS, log `lab/logs/core.log` |
| Credentials (mode 0600) | `lab/credentials` (user `lab`) |
| Fixture flags | `lab/flags.txt` |
| PID files | `lab/run/*.pid` |
| Verification report | `lab/verify_report.txt` |

## Phase selection

`start` configures the "capture" phase by default (kernel capture of TCP
24001+24002 plus both relays). `HYDRA_LAB_PHASE=inline start` configures the
inline phase (kernel scope on TCP 24005, BLOCKME drop rule, both relays) so a
clean start exercises first-apply inline activation directly; `verify`
reconfigures phases itself and restores "capture" at the end.

## Farm on the lab (host runtime)

`start` writes a `host_runtime` block into `lab/operations.json` so Farm runs
work out of the box. What Farm needs (same keys an operator must set in their
operations file — Core fails runs with "host runtime not configured" without
it):

```json
"host_runtime": {
  "uv": "/usr/local/bin/uv",
  "python_runtime": "system",
  "system_python": "/usr/bin/python3",
  "work_dir": "/root/hydra-rc-20261213/lab/farm-work"
}
```

- `work_dir` must be absolute, private (`0700`) and owned by the Core user; the
  runner creates it (plus `uv-cache/` and `home/` inside) if missing. The lab
  Core runs as root (see above), so the work dir lives under `lab/`.
- `python_runtime: "system"` runs exploits with `system_python` and resolves
  declared packages from a persistent pip tree; `"uv"` (the default) resolves
  them per run with `uv`. The stock `uv` default path is `/usr/bin/uv`, which
  does not exist on team1 — use `/usr/local/bin/uv`.
- Core only reads the operations file at startup: after adding `host_runtime`
  the lab Core must be restarted for Farm runs to work.
- A run needs: a Farm target (`PUT /api/v1/farm/targets`), an exploit with a
  manifest (`PUT /api/v1/farm/exploits`, runtime `python`/`shell`/`elf`, mode
  `per_target`/`batch`, timeout 1–120 s, memory 32–256 MiB, CPU 10–100 %), an
  uploaded version (`PUT /api/v1/farm/exploits/{id}/versions/{version}`) and a
  run request with an `Idempotency-Key` header (`POST /api/v1/farm/runs`).

## Status quirks on this build (do not panic)

- `status` prints `nft tables in hlab_srv: []` while the relay table is very
  much present: the table add op never appears in `nft -j list ruleset` (only
  its rules do), so the table-name scan finds nothing. `nft list ruleset`
  (text) in `lab/logs/verify_C_nft_ruleset.txt` shows the real table. For the
  same reason a text `nft list tables` in `hlab_srv` can miss a table that the
  Guard just installed; `nft list ruleset` is the reliable view.

## Port and origin notes (product facts, not lab choices)

- **The lab Core listens on 127.0.0.1:18081, not 18080.** Production on team1
  publishes its UI through `docker-proxy` on 0.0.0.0:18080; the lab must not
  touch it. Override with `HYDRA_LAB_PORT`.
- **The lab serves HTTPS with a self-signed certificate
  (`lab/tls.crt`).** `hydra-core serve` refuses an `http://` origin
  (`apps/hydra-core/src/app.rs`: "origin must be an HTTPS origin"), so the lab
  origin is `https://127.0.0.1:<port>`. Browse
  `https://127.0.0.1:18081` (accept the self-signed warning) or proxy TLS in
  front; plain `http://` login is refused by the product's origin check.
- The lab Core runs as root because `/root` is mode 0700 on team1: `nobody`
  cannot traverse to `lab/`. The Guard socket is mode 0600, `allowed_core_uid`
  pins the Core uid, and everything stays inside the lab root.

## Services configured through the lab Core API

| Name | Scope | Handling |
|---|---|---|
| `lab-echo` | TCP 192.0.2.1:24001 | observe, decoder utf8 (reply carries a flag) |
| `lab-large` | TCP 192.0.2.1:24002 | observe (60 000-byte download) |
| `lab-udp` | UDP 192.0.2.1:24003 | observe (incl. a 60 000-byte datagram) |
| `lab-relay-tcp` | TCP 192.0.2.1:24010 | relay → 192.0.2.1:25001, substitute responses |
| `lab-relay-udp` | UDP 192.0.2.1:24011 | relay → 192.0.2.1:25002, substitute responses |
| `lab-inline` | TCP 192.0.2.1:24005 | inline + regex rule dropping client packets with `BLOCKME` |

The BLOCKME/ALLOW checks (generator and `verify` probe) use **two separate
TCP connections**: BLOCKME on one (expect silence), then a fresh connection for
ALLOW (expect `ECHO: ALLOW …`). A dropped packet on a single shared connection
would leave a permanent hole in its byte stream and the ALLOW echo could never
be read reliably.

The hidden "real" services on 25001/25002 (and their public relay ports
24010/24011) are lab fixtures; the relay clients receive `SECRET <fake-flag>`
where the fake still matches `[A-Z0-9]{31}=` but is not the real flag.

## Product findings from this lab (2026-12-13 builds)

Findings 1 and 2 below are **fixed** in the staged build
(hydra-guard `14a0b974…`, verified live 2026-12-13): a running Guard accepts
new rules revisions (no `stale_revision`), and the first apply on a clean
start — and the restored Guard after a restart — activates inline and relay
immediately. The lab no longer wipes `last-good.json` around restarts or
nudges the relay plan. Findings 3 and 4 remain described below; the script
still works around them and reports the rest verbatim in
`lab/verify_report.txt`:

1. ~~**Rules never converge on a running Guard.**~~ FIXED (see above).
2. ~~**Inline enforcement self-destructs.**~~ FIXED (see above).
3. **The durable consumer can drop in-flight events on resync.** When the
   consumer session breaks (Guard restart, h2 error), events in flight are
   skipped and their rows never appear. Check B sends fresh marked datagrams
   and retries.
4. **The runtime flag pattern is only compiled on a settings save.** Startup
   never seeds it from the operations settings, so nothing is marked until a
   save happens. The lab ships an operations file and saves once in `verify`.

## Second browser pass (2026-12-13)

All previously reported UI defects re-checked with a real browser (Playwright/
Chromium) against the lab: relay form validation, stream terminal rendering,
"Show bytes" for a 60 kB message, per-page delete, absolute copy links, the
"More filters" toggle, Farm end to end (host runtime configured above) and
flagged-stream marking/search all work. Remaining observations, ranked:

1. Rapid successive "Search all traffic" queries can hit the server's
   `search_busy` limit (2 concurrent searches; the client auto-continues a
   truncated scan into more searches). The UI then shows a red "Streams
   request failed" with no code and no retry, although the error frame is
   retryable.
2. The Farm help text still says "Sandboxed farm runs currently have no
   persistent writable directory." — the sandbox execution mode is removed;
   the sentence is stale next to the correct host-execution sentences.
3. The SPA ships no `favicon.ico`: every fresh page load logs a console 404.
4. A desired mirror snapshot that the Guard cannot satisfy (no mirror engine,
   e.g. in this lab build) is retried and rejected about every 2 seconds,
   filling the apply history with `mirror_unavailable` rows.

Lab-side note: the inline BLOCKME/ALLOW checks (generator and `verify` probe)
use two separate TCP connections — a dropped packet on a single shared
connection leaves a permanent hole in its byte stream and the ALLOW echo
could never be read reliably (fixed 2026-12-13, lab artefact).

