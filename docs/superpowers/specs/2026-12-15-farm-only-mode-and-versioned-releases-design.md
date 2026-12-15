# Farm-only mode and versioned releases — design

**Status:** awaiting operator approval. Nothing in this document is implemented yet.

## Intent

- Farm stays inside `hydra-core`, but an operator can start Core in a **Farm-only mode** so Farm runs without the traffic stack (Guard, capture, filters, mirroring).
- From now on every release is a **new versioned release** (first: `v0.2.0`). The moving `hydra-latest` release is no longer replaced. Each release carries release notes, both binaries, checksums and the install archive.

## What exists today

- `hydra-core serve` always opens traffic, filters, mirroring and settings, and always starts the Guard reconcile and capture-consumer tasks. A missing Guard is already a reported "not installed" state, not a failure.
- Farm background work is started from one place (`app.rs`), and the Farm API and router are separate modules.
- The web console always shows every section, and the header turns red with "Guard not connected" when Guard is absent.
- CI deletes and recreates `hydra-latest` on every main push. The installer (`scripts/install-hydra.sh`) reads `releases/tags/hydra-latest` and rejects any other tag.

## Goals

1. `hydra-core … serve --mode farm` serves login, Farm, the flag queue and submission, and Settings. It does not open traffic, filters, mirroring or a Guard connection.
2. The console in this mode shows Farm, Flags and Settings only, and the header says "Farm-only mode" instead of a red Guard warning.
3. Same binary, same database file and same login as the full mode. Switching back to the full mode later shows traffic and filters as they were.
4. Each release is immutable and versioned; the installer can install a chosen version.

## Service form (operator amendment, 2026-12-15)

### Add service

| Field | Behaviour |
|---|---|
| Name | Free text up to 256 UTF-8 bytes; empty means Hydra generates `HTTP · 192.0.2.1:24005` |
| Color | Colour picker in the form; default is the automatic preset |
| Interface / local IP | One combined picker (unchanged) |
| Port | 1–65535 |
| Transport | TCP or UDP, its own field |
| Decoder | The six Guard decoders; TCP-only decoders are disabled for UDP |

The combined "Traffic type" choice is replaced by the two fields Transport and Decoder. Framing parameters appear only when a framing decoder is chosen, because the decoder requires them.

### What Add no longer asks, and what is sent instead

- `enabled: true`, `retain_history: true`.
- `inspection_mode: "inline"` and `on_unavailable: "allow"`. Inline makes blocking *possible*; nothing is blocked until an Enforce rule with a Drop action exists. New rules for an Inline service default to Drop packet (existing behaviour).
- Existing services with `retain_history: false` keep their value; the form never sends `retain_history` for an existing service unless the operator changes it in the Advanced section.

### Edit service

The same fields, plus:

- **Mirroring** switch. On: choose one existing enabled mirror destination; the form creates (or updates) one policy named after the service through the existing mirroring API, with this service selected, both directions, `metadata_only` capture and the default limits. Off: the policy is toggled off, not deleted. Destinations are still managed on the Mirroring page; with no destination the switch explains that and links there.
- **Advanced** disclosure, shown only when the stored service uses a non-default value: enabled, history, inspection mode, unavailable policy, extra interfaces/addresses/ports, relay. It is always available for existing services so nothing becomes uneditable.
- The enabled checkbox leaves the main form; a separate row action "Pause"/"Resume" sends the same PATCH with `enabled` toggled.

## Non-goals

- Moving Farm into its own executable or its own database.
- Changing Farm behaviour, the flag queue, or the submitter.
- Running two Core processes on one database.
- Deleting or rewriting existing mirror policies that cover several services.

## Anti-goals (a failure even if it technically works)

- Farm-only mode silently starting capture or contacting Guard.
- Farm-only mode hiding or deleting traffic, filter or mirroring data.
- A release that overwrites an earlier versioned release.
- The installer downloading a different version than the one requested.
- Adding a service that cannot block, or one that blocks without a rule.
- Editing a service silently changing its history, mode or relay setting.

## Constraints

- `SPEC.md`: only Core owns SQLite; migrations stay in Core; no new permanent process (the operator chose "inside Core").
- `REPOSITORY_STRUCTURE.md` layout: feature modules stay under `apps/hydra-core/src/modules/`; no new crate for a start-up flag.
- The standing execution restriction applies: runtime verification happens only on the team1 VM in an isolated fixture.
- New versions must never reuse or move a tag that already exists.

## Approaches considered

### A. A `--mode full|farm` flag on `hydra-core serve` (chosen)

- Default stays `full`, so existing units and commands are unchanged.
- `farm` opens a subset of modules and builds a smaller router.
- Trade-off: the mode is a start-up choice, so switching modes means restarting Core. That matches the existing rule that settings changes apply on restart.

### B. A separate `hydra-core farm` subcommand

- Same code paths as A, but a second command to document and to keep in sync with `serve` options (listen, origin, TLS, operations).
- Rejected: it duplicates the option surface for no benefit.

### C. A setting in `operations.json`

- Selectable without changing the unit file.
- Rejected: a settings file edit would silently stop traffic capture on the next restart; a command-line flag is visible in the unit and in process listings.

## Design

### Start-up mode

- `Command::Serve` gains `#[arg(long, value_enum, default_value_t = Mode::Full)] mode: Mode` with `enum Mode { Full, Farm }`.
- `app.rs` splits `Serve` into two functions that share the common part (argument checks, database, keys, settings load):

  ```rust
  async fn serve_full(/* today's Serve body */) -> anyhow::Result<()>;
  async fn serve_farm(/* Farm-only body */) -> anyhow::Result<()>;
  ```

- `serve_farm` opens, in this order (migration ordering is a product invariant):

  | Opens | Why | Skipped |
  |---|---|---|
  | `flags` | flag queue and submitter; runs migration 0018 first | — |
  | `farm` | with the same runner as full mode | — |
  | `settings` | host runtime, checker and flag pattern | traffic attach, Guard pattern sender |
  | `auth` router | login | — |

  It does **not** open `Control` (services/filters), `Mirroring` or `Traffic`, and does not spawn the Guard reconcile task, the capture consumer or the consumer probe.

- Farm's background task and the submitter task start exactly as in full mode and are joined on shutdown in the same order.

- The router for Farm-only mode merges only: auth, flags, farm, settings, static files, the two schema endpoints and the request-audit middleware. `/api/v1/system/guard` is not registered. Requests to a route that only exists in full mode return the router's normal 404.

- Open point to verify in the first task (it decides one detail): `Settings::with_flags` and `with_traffic` are chainable. If Settings needs a `Traffic` handle for anything Farm uses, Settings stays without it and the traffic-only fields report "unavailable in Farm-only mode". This must be shown by a test, not assumed.

### Console

- New endpoint `GET /api/v1/system/mode` (authenticated) returning `{"mode":"full"|"farm"}`. It is added to the OpenAPI snapshot.
- `SessionGate.vue` fetches the mode once after login. In `farm` mode `ConsoleLayout` shows only Farm, Flags and Settings, and does not call `/system/guard`; the header reads "Farm-only mode".
- Deep links to other sections redirect to `/farm`.
- `docs/INSTALL.md`, `docs/CI_RELEASES.md`, `docs/farm.md` and `DECISIONS.md` get a new entry recording the mode and why it is a start-up flag.

### Installer

- `install-hydra.sh` gets `--mode full|farm` (default `full`) and `--version TAG` (default: newest release). The rendered `hydra-core.service` ends with `serve … --mode <mode>`.
- `--mode farm` still installs and checks the Guard binary (same archive), but the Guard unit is not enabled or started; the health check checks Core only.

### Versioned releases

- `.github/workflows/ci.yml`'s publication job stops deleting `hydra-latest`. Instead, on `workflow_dispatch` with input `version` (and only on main, only when the build is main's current commit), it:

  1. refuses if the tag already exists;
  2. creates `v<version>` on `GITHUB_SHA` and pushes it;
  3. runs `gh release create v<version>` with a generated notes body: the version, the commit, the list of commits since the previous `v*` tag, and the archive SHA-256;
  4. uploads `hydra-linux-x86_64-musl.tar.gz` (both binaries, `SHA256SUMS`, `BUILD.txt`), and additionally the two uncompressed binaries and `SHA256SUMS` as separate release assets.

- Plain pushes to `main` keep building and verifying but no longer publish a release.
- `v0.2.0` is the first versioned release, published after the Farm-only work lands on `main`.
- The installer's `--source github` resolves a version through `releases/tags/<tag>` (or the newest non-prerelease, non-draft release when no version is given) and no longer requires the tag to be `hydra-latest`.
- `docs/CI_RELEASES.md`, `docs/INSTALL.md` and `docs/TODO.md` are updated to describe versioned releases.

## What is left to the builder

- Exact ordering of module construction inside `serve_farm`, subject to "flags before traffic" never applying because traffic is not opened.
- The wording of the redirect when a full-mode page is opened in Farm-only mode.
- Test names. Every task still needs a failing test first.

## Acceptance

1. `hydra-core serve --mode farm` with no Guard socket and an empty database starts, serves login, and `/farm/teams` works; `/api/v1/services` returns 404.
2. The same database then started in full mode shows traffic tables and an empty service list, without migration errors.
3. The console in Farm-only mode lists Farm, Flags and Settings only.
4. Existing `hydra-core serve` behaviour is unchanged: all current Core tests pass.
5. `v0.2.0` exists as a GitHub release with notes, the archive, both binaries and checksums, and `hydra-latest` is untouched by it.
6. The installer installs a chosen version and the requested mode, and fails when the tag does not exist.
7. Add service sends `inline` + `allow` + `retain_history: true` and only the fields above; a new Inline service accepts a Drop-packet rule.
8. Editing a service and changing only the name leaves mode, history, relay and framing bytes identical.
9. Toggling Mirroring on and off changes exactly one mirror policy, and the Mirroring page shows the same state.
