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
| Core operations file (flag pattern) | `lab/operations.json` (0600) |
| Core process | host, loopback HTTPS, log `lab/logs/core.log` |
| Credentials (mode 0600) | `lab/credentials` (user `lab`) |
| Fixture flags | `lab/flags.txt` |
| PID files | `lab/run/*.pid` |
| Verification report | `lab/verify_report.txt` |

## Status quirks on this build (do not panic)

- `status` prints `nft tables in hlab_srv: []` while the relay table is very
  much present: the table add op never appears in `nft -j list ruleset` (only
  its rules do), so the table-name scan finds nothing. `nft list ruleset`
  (text) in `lab/logs/verify_C_nft_ruleset.txt` shows the real table.
- `applied_rules_revision` can sit one revision behind `applied_revision`
  with `last_error` = `stale_revision` — finding 1 below; expected residue.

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

The hidden "real" services on 25001/25002 (and their public relay ports
24010/24011) are lab fixtures; the relay clients receive `SECRET <fake-flag>`
where the fake still matches `[A-Z0-9]{31}=` but is not the real flag.

## Product findings from this lab (2026-12-13 staged build)

The lab surfaced four product defects; the script works around two of them and
reports the rest verbatim in `lab/verify_report.txt`:

1. **Rules never converge on a running Guard.** A Guard that applied a rules
   snapshot refuses every later rules revision (`stale_revision`, "rule
   snapshot revision N is older than the applied revision M") — commit 51ff37e
   changed `RuleCoordinator::apply` to refuse any revision != applied. Every
   desired change after the first therefore leaves a permanent `last_error`.
   Workaround: the lab restarts the Guard (wiping `lab/guard/last-good.json`)
   after reconfiguring, because a fresh Guard accepts the first rules push.
2. **Inline enforcement self-destructs.** The activation commit
   (`teardown_engine_locked`, `lifecycle.rs`) runs `remove_plan(instance)` on
   the `None` branch — deleting the table the activation just installed — so
   the lease refresh fails ~500 ms later and no packet is ever enforced.
   Checks E/F fail for this reason; nothing in the lab can fix it.
3. **The durable consumer can drop in-flight events on resync.** When the
   consumer session breaks (Guard restart, h2 error), events in flight are
   skipped and their rows never appear. Check B sends fresh marked datagrams
   and retries.
4. **The runtime flag pattern is only compiled on a settings save.** Startup
   never seeds it from the operations settings, so nothing is marked until a
   save happens. The lab ships an operations file and saves once in `verify`.

