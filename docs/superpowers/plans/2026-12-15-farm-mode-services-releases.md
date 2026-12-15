# Farm-only mode, simpler services and versioned releases — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let Core run Farm without the traffic stack, reduce the service form to the operator's field list (with mirroring on edit), and publish `v0.2.0` as the first immutable versioned release.

**Architecture:** A `--mode full|farm` start-up flag selects which modules and routes Core builds; the console reads the mode from a new endpoint. The Add/Edit service form becomes one component with a small pure payload builder and a mirroring helper that reuses the existing mirroring API. The CI publication job creates a new tag per release instead of replacing `hydra-latest`, and the installer takes `--version` and `--mode`.

**Tech Stack:** Rust (axum, clap, utoipa), Vue 3 + TypeScript + Bun, GitHub Actions, bash + Python installer.

**Spec:** `docs/superpowers/specs/2026-12-15-farm-only-mode-and-versioned-releases-design.md`

## Global Constraints

- Desktop only; no mobile design.
- Only Core owns SQLite. No new permanent process. No new crate for a start-up flag.
- `SPEC.md` modes: Observe never blocks; Inline is the only mode where a Drop-packet rule can block; Relay is operator-configured. Never silently downgrade a requested mode.
- Mirroring is diagnostics only: never forwarding, never a response selector, never backpressures service processing.
- Every mutation keeps actor provenance and audit metadata; never accept author from user input.
- Workspace `unsafe_code = "forbid"`; only the isolated kernel crate carries its documented exception.
- Local Hydra execution, capture fixtures and e2e fixtures are not run; runtime evidence comes from the team1 VM through SSH MCP in an isolated fixture. Never touch production containers on team1.
- Build the frontend (`bun run --cwd frontend build`) before any `cargo` command that runs `hydra-core`'s build script; Core rejects a stale `frontend/dist`.
- Generated files are never hand-edited: regenerate `contracts/openapi.yaml` and `frontend/src/generated/*` with `python3 scripts/generate-frontend.py --check` / the existing generation commands.
- Preserve the untracked `reports/` directory; never stage it.
- Commit on `main`, by path, after each task's checks pass.

## Review Focus

1. **Farm-only mode and an existing database that has traffic tables.** Expected: starts, migrates, serves Farm; no error about missing Traffic state. (Task 2 test `farm_mode_opens_an_existing_full_database`.)
2. **A full-mode page opened by deep link in Farm-only mode.** Expected: redirect to `/farm`, no console error, no 404 banner. (Task 3 test `farmModeRedirectsFullOnlyRoutes`.)
3. **Editing a service that was created in Observe mode or with history off.** Expected: only the edited fields change; mode, history, relay and framing stay byte-identical. (Task 5 test `editPayloadPreservesStoredModeHistoryRelayAndFraming`.)
4. **Toggling mirroring when no destination exists or the policy covers several services.** Expected: a clear message, no policy created, service still saved. (Task 6 tests `mirrorEnableWithoutDestinationIsRefused`, `multiServicePolicyIsNeverRewritten`.)
5. **A release dispatched for an existing tag or a superseded commit.** Expected: refuses before touching any release; `hydra-latest` untouched. (Task 8 tests `release_refuses_existing_tag` and `release_refuses_superseded_commit`.)

---

### Task 1: Start-up mode flag and Farm-only module set

**Files:**
- Modify: `apps/hydra-core/src/app.rs`
- Modify: `apps/hydra-core/src/api/mod.rs`
- Modify: `apps/hydra-core/src/modules/settings/mod.rs` (only if the test below needs it)
- Test: `apps/hydra-core/src/app_tests.rs` (new, `#[cfg(test)] mod app_tests;` in `lib.rs`)

**Interfaces:**
- Produces: `#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)] pub enum Mode { Full, Farm }` in `app.rs`; `Command::Serve` field `#[arg(long, value_enum, default_value_t = Mode::Full)] mode: Mode`.
- Produces: `pub fn farm_router(modules: FarmModules) -> Router` and `pub struct FarmModules { pub auth: AuthState, pub flags: Flags, pub farm: Farm, pub settings: Settings, pub mode: Mode }` in `api/mod.rs`.
- Produces: `pub async fn open_farm(auth: AuthState, settings: operations::Settings, operations_path: Option<PathBuf>, database_dir: PathBuf) -> anyhow::Result<(Farm, Flags, Settings)>` in `app.rs` (the ordered construction Task 2 calls).

- [ ] **Step 1: Write the failing test**

```rust
#[tokio::test]
async fn mode_defaults_to_full_and_accepts_farm() {
    let full = Args::try_parse_from(["hydra-core", "serve"]).unwrap();
    let farm = Args::try_parse_from(["hydra-core", "serve", "--mode", "farm"]).unwrap();
    assert_eq!(full_mode(&full), Mode::Full);
    assert_eq!(farm_mode(&farm), Mode::Farm);
    assert!(Args::try_parse_from(["hydra-core", "serve", "--mode", "other"]).is_err());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `bun run --cwd frontend build && cargo test --locked -p hydra-core --lib mode_defaults --quiet`
Expected: FAIL — `Mode` and `farm_router` do not exist.

- [ ] **Step 3: Implement `Mode`, the `--mode` argument and `farm_router`**

`farm_router` merges only: `auth::router`, `flags::router`, `farm::router`, `settings::router`, `static_files::router`, the two schema endpoints, and adds `GET /api/v1/system/mode` returning `Json(ModeView { mode })` where `#[derive(Serialize, ToSchema)] pub struct ModeView { pub mode: &'static str }` is `"full"` or `"farm"`. Add `ModeView` and the `/api/v1/system/mode` path to `openapi_document()` so the OpenAPI snapshot includes it. Apply the same request-audit and concurrency layers as `router`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --locked -p hydra-core --lib mode_defaults --quiet`
Expected: PASS

- [ ] **Step 5: Regenerate and check contracts**

Run: `python3 scripts/generate-frontend.py --check` (or the documented generation command, then `--check`) and `python3 scripts/check-architecture.py`
Expected: both OK.

- [ ] **Step 6: Commit**

```bash
git add apps/hydra-core/src/app.rs apps/hydra-core/src/app_tests.rs apps/hydra-core/src/api/mod.rs apps/hydra-core/src/lib.rs contracts/openapi.yaml frontend/src/generated
git commit -m "Add the Core start-up mode flag and the Farm-only router"
```

### Task 2: Farm-only start-up path

**Files:**
- Modify: `apps/hydra-core/src/app.rs`
- Test: `apps/hydra-core/src/app_tests.rs`

**Interfaces:**
- Consumes: Task 1 `open_farm`, `farm_router`, `FarmModules`.
- Produces: `async fn serve_farm(db_path, key_path, listen, origin, tls, operations) -> anyhow::Result<()>` with the same shutdown/join behaviour as `serve` for the submitter and Farm tasks.

- [ ] **Step 1: Write the failing test**

```rust
#[tokio::test]
async fn farm_mode_opens_an_existing_full_database() {
    // Build a full-mode database with one service and one traffic row (reuse the
    // existing test fixtures in modules::services::tests / traffic::ingest::tests),
    // then open the same path with open_farm.
    let (farm, _flags, _settings) = open_farm(auth.clone(), settings(None), None, dir.path()).await.unwrap();
    let rows = farm.list_exploits_default_for_test().await; // or the closest existing read
    assert!(rows.is_empty());
    assert!(auth.db.roundtrip_ok().await);
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --locked -p hydra-core --lib farm_mode_opens --quiet`
Expected: FAIL — `open_farm` not yet implemented.

- [ ] **Step 3: Implement `open_farm` and `serve_farm`**

Order: `Flags::open(auth, settings.flags())` first (migration 0018 ordering), then `Farm::open(auth, <db dir>/exploits, operations::runner(host_runtime, flags, db))`, then `Settings::new(auth, view, path)?.with_flags(flags)`. Do not attach traffic or the Guard pattern sender. `serve_farm` spawns only the submitter task and `farm.background(token)`, binds the same listener/TLS code as `serve`, serves `farm_router`, and on shutdown joins submitter then farm, propagating both results.

If `Settings::current_view` needs `traffic_budget` and the table is absent on a fresh database, register the same harmless migration the table's owner uses, or return 0 when the table is missing; the test must show which.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --locked -p hydra-core --lib farm_mode_opens --quiet`
Expected: PASS

- [ ] **Step 5: Run the whole Core suite**

Run: `cargo test --locked -p hydra-core --lib --quiet`
Expected: all pass, no test removed or renamed.

- [ ] **Step 6: Commit**

```bash
git add apps/hydra-core/src/app.rs apps/hydra-core/src/app_tests.rs
git commit -m "Start Farm without traffic, filters or Guard in farm mode"
```

### Task 3: Console in Farm-only mode

**Files:**
- Create: `frontend/src/app/consoleMode.ts`, `frontend/src/app/consoleMode.test.ts`
- Modify: `frontend/src/components/layout/ConsoleLayout.vue`, `frontend/src/features/auth/SessionGate.vue`, `frontend/src/app/router/index.ts`

**Interfaces:**
- Produces: `export type ConsoleMode = 'full' | 'farm'`; `export function visibleSections(mode: ConsoleMode): readonly Section[]`; `export function parseConsoleMode(value: unknown): ConsoleMode` (unknown → `'full'`); `export function redirectFor(mode: ConsoleMode, path: string): string | undefined`.

- [ ] **Step 1: Write the failing tests**

```ts
test('farm mode shows Farm, Flags and Settings only', () => {
  expect(visibleSections('farm').map(s => s.path)).toEqual(['/farm', '/flags', '/settings'])
})
test('farmModeRedirectsFullOnlyRoutes', () => {
  expect(redirectFor('farm', '/traffic/abc')).toBe('/farm')
  expect(redirectFor('farm', '/filters?service=x')).toBe('/farm')
  expect(redirectFor('farm', '/settings')).toBeUndefined()
  expect(redirectFor('full', '/traffic')).toBeUndefined()
})
test('an unknown mode value is treated as full', () => {
  expect(parseConsoleMode({ mode: 'nope' })).toBe('full')
  expect(parseConsoleMode(undefined)).toBe('full')
})
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cd frontend && bun test src/app/consoleMode.test.ts`
Expected: FAIL — module not found.

- [ ] **Step 3: Implement `consoleMode.ts` and wire it**

`SessionGate.vue` fetches `/system/mode` once after `authenticated` becomes true (fail → `'full'`), stores it in a `ref`, passes it to `ConsoleLayout`. `ConsoleLayout` filters `sections` through `visibleSections`, skips the `/system/guard` poll in farm mode and sets the header text to `Farm-only mode` (never red). `router/index.ts` adds a `beforeEach` guard using `redirectFor`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cd frontend && bun test src/app/consoleMode.test.ts && bun run typecheck`
Expected: PASS, typecheck clean.

- [ ] **Step 5: Commit**

```bash
git add frontend/src/app/consoleMode.ts frontend/src/app/consoleMode.test.ts frontend/src/components/layout/ConsoleLayout.vue frontend/src/features/auth/SessionGate.vue frontend/src/app/router/index.ts
git commit -m "Show Farm, Flags and Settings only when Core runs in farm mode"
```

### Task 4: Service payload builder (Add and Edit share it)

**Files:**
- Create: `frontend/src/features/services/serviceDraft.ts`, `frontend/src/features/services/serviceDraft.test.ts`
- Modify: `frontend/src/features/services/QuickAddForm.vue`, `frontend/src/features/services/ServiceForm.vue`, `frontend/src/features/services/ServicesPage.vue`

**Interfaces:**
- Produces: `export interface ServiceDraft { name: string; color?: string | null; interface: string; address: string; port: number; transport: 'tcp' | 'udp'; decoder: DecoderId; framing?: FramingProfileInput }`
- Produces: `export function newServicePayload(draft: ServiceDraft, framing: FramingProfileInput | undefined): Omit<ServiceInput, 'expected_revision'> & { name: string }` — always `enabled: true`, `retain_history: true`, `inspection_mode: 'inline'`, `on_unavailable: 'allow'`.
- Produces: `export function editServicePayload(draft: ServiceDraft, stored: StoredService, advanced: AdvancedDraft): ServiceInput` — carries over every stored field the form does not show (`enabled`, `retain_history`, `inspection_mode`, `on_unavailable`, all interfaces/addresses/ports, `relay`, `framing`) byte-identical unless `advanced` changes it.

- [ ] **Step 1: Write the failing tests**

```ts
test('a new service is enabled, keeps history and can block', () => {
  const payload = newServicePayload({ name: '', interface: 'hlab_s', address: '192.0.2.1', port: 24005, transport: 'tcp', decoder: 'http' }, undefined)
  expect(payload).toMatchObject({ enabled: true, retain_history: true, backend: { inspection_mode: 'inline', on_unavailable: 'allow' } })
  expect(payload.name).toBe('HTTP · 192.0.2.1:24005')
})
test('a TCP-only decoder is refused on UDP', () => {
  expect(() => newServicePayload({ ...base, transport: 'udp', decoder: 'http' }, undefined)).toThrow('TCP only')
})
test('editPayloadPreservesStoredModeHistoryRelayAndFraming', () => {
  const stored = storedService({ retain_history: false, backend: { ...guard, inspection_mode: 'observe' }, relay: relaySample, framing: framingSample })
  const payload = editServicePayload({ ...draftFrom(stored), name: 'Renamed' }, stored, advancedFrom(stored))
  expect(payload.retain_history).toBe(false)
  expect(payload.backend?.inspection_mode).toBe('observe')
  expect(payload.relay).toEqual(relaySample)
  expect(payload.framing).toEqual(framingSample)
  expect(payload.name).toBe('Renamed')
})
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cd frontend && bun test src/features/services/serviceDraft.test.ts`
Expected: FAIL — module not found.

- [ ] **Step 3: Implement `serviceDraft.ts` and restructure the forms**

`QuickAddForm.vue` fields in order: Name (optional), Color, Interface / local IP, Port, Transport, Decoder. Framing block appears when `isFramingDecoder(decoder)`. The generated name preview stays (`Will appear as …`). `ServiceForm.vue` (edit) shows the same six fields, a Mirroring section (Task 5), and an Advanced disclosure. The DialogDescription for Add becomes "Watch traffic, keep a history and allow blocking rules."

- [ ] **Step 4: Run tests to verify they pass**

Run: `cd frontend && bun test src/features/services && bun run typecheck`
Expected: PASS, typecheck clean.

- [ ] **Step 5: Commit**

```bash
git add frontend/src/features/services/serviceDraft.ts frontend/src/features/services/serviceDraft.test.ts frontend/src/features/services/QuickAddForm.vue frontend/src/features/services/ServiceForm.vue frontend/src/features/services/ServicesPage.vue frontend/src/features/services/quickAdd.ts frontend/src/features/services/quickAdd.test.ts
git commit -m "Reduce the service form to name, color, network, port, transport and decoder"
```

### Task 5: Mirroring on the edit form

**Files:**
- Create: `frontend/src/features/services/serviceMirroring.ts`, `frontend/src/features/services/serviceMirroring.test.ts`
- Modify: `frontend/src/features/services/ServiceForm.vue`

**Interfaces:**
- Consumes: `MirroringApi` from `@/features/mirroring/mirroringApi` (inject `createMirroringApi(httpMirroringTransport)` through a prop so tests use a fake).
- Produces: `export async function loadServiceMirror(api: MirroringApi, serviceId: string): Promise<{ enabled: boolean; policyId?: string; shared: boolean; destinations: DestinationView[] }>`
- Produces: `export async function applyServiceMirror(api: MirroringApi, serviceId: string, serviceName: string, want: boolean, destinationId: string, current: Awaited<ReturnType<typeof loadServiceMirror>>): Promise<string | undefined>` — returns an operator-facing error or `undefined` on success. Never rewrites a policy whose `selection.service_ids.length > 1`.

- [ ] **Step 1: Write the failing tests**

```ts
test('mirrorEnableWithoutDestinationIsRefused', async () => {
  const error = await applyServiceMirror(fakeApi({ destinations: [] }), 'svc', 'Shop', true, '', { enabled: false, shared: false, destinations: [] })
  expect(error).toMatch(/no mirror destination/i)
})
test('enabling creates one metadata-only policy for the service', async () => {
  const api = fakeApi({ destinations: [dest] })
  expect(await applyServiceMirror(api, 'svc', 'Shop', true, 'dest-1', { enabled: false, shared: false, destinations: [dest] })).toBeUndefined()
  expect(api.created).toEqual([{ ...policyDraft(), name: 'Shop', enabled: true, selection: expect.objectContaining({ service_ids: ['svc'] }), destination_id: 'dest-1' }])
})
test('disabling toggles the policy off and never deletes it', async () => { /* toggled: [{ id, enabled: false }], deleted: [] */ })
test('multiServicePolicyIsNeverRewritten', async () => { /* shared: true → error, no create/update/toggle */ })
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cd frontend && bun test src/features/services/serviceMirroring.test.ts`
Expected: FAIL — module not found.

- [ ] **Step 3: Implement `serviceMirroring.ts` and the Mirroring section**

`ServiceForm.vue` gets a prop `mirroring?: MirroringApi`; the section renders a Switch labelled `Mirroring`, a destination Select when on, and when `destinations.length === 0` the text "No mirror destination yet. Add one under Mirroring." with a router link. Apply mirroring after the service PATCH succeeds; a mirroring failure leaves the service saved and shows the returned error inline (role="alert").

- [ ] **Step 4: Run tests to verify they pass**

Run: `cd frontend && bun test src/features/services && bun run typecheck`
Expected: PASS, typecheck clean.

- [ ] **Step 5: Commit**

```bash
git add frontend/src/features/services/serviceMirroring.ts frontend/src/features/services/serviceMirroring.test.ts frontend/src/features/services/ServiceForm.vue
git commit -m "Enable or disable mirroring for a service from its edit form"
```

### Task 6: Pause/Resume row action

**Files:**
- Modify: `frontend/src/features/services/ServicesPage.vue`
- Test: `frontend/src/features/services/quickAdd.test.ts` (extend) or a new `pauseResume.test.ts`

- [ ] **Step 1: Write the failing test**

```ts
test('pauseResumePayloadOnlyTogglesEnabled', () => {
  expect(pauseResumePayload(storedService({ enabled: true }), false)).toMatchObject({ enabled: false, retain_history: stored.retain_history })
  // and deep-equals the stored payload apart from `enabled` and `expected_revision`
})
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cd frontend && bun test src/features/services/pauseResume.test.ts`
Expected: FAIL.

- [ ] **Step 3: Implement `pauseResumePayload` in `serviceDraft.ts` and the row button**

Row action labelled `Pause <name>` / `Resume <name>`; on 409 reload the list and show the existing conflict sentence.

- [ ] **Step 4: Run test to verify it passes**

Run: `cd frontend && bun test src/features/services && bun run typecheck`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add frontend/src/features/services/ServicesPage.vue frontend/src/features/services/serviceDraft.ts frontend/src/features/services/serviceDraft.test.ts
git commit -m "Pause or resume a service from its row without opening the editor"
```

### Task 7: Installer `--mode` and `--version`

**Files:**
- Modify: `scripts/install-hydra.sh`
- Test: `tests/compatibility/installer.py`, `tests/compatibility/installer_config.py`

- [ ] **Step 1: Write the failing tests**

In `installer.py`, add `test_installer_renders_farm_mode_and_version`:
```python
result = self.execute(arguments=['--config-only', str(self.directory/'farm')], environment={'HYDRA_CONFIG_MODE': 'farm'})
unit = (self.directory/'farm'/'hydra-core.service').read_text()
self.assertIn('serve --mode farm', unit)
```
and `test_installer_refuses_unknown_version`: point the GitHub fixture at `/missing` with `--version v9.9.9` → nonzero exit, stderr contains `v9.9.9`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `python3 tests/compatibility/installer.py && python3 tests/compatibility/installer_config.py`
Expected: FAIL.

- [ ] **Step 3: Implement `--mode` and `--version`**

`--mode full|farm` (default `full`) and `--version TAG` (default: newest non-prerelease, non-draft release via `releases/latest`, else `releases` list). Resolve the tag through `releases/tags/<tag>`; drop the `tag_name == 'hydra-latest'` requirement in favour of "tag exists and has the archive". `core_unit(port, mode)` appends `--mode <mode>` only when `mode != 'full'` (keeps existing units byte-identical). In `install()`, when `mode == 'farm'`: still verify the Guard binary, do not enable/start `hydra-guard`, and the health check checks Core only.

- [ ] **Step 4: Run tests to verify they pass**

Run: `python3 tests/compatibility/installer.py && python3 tests/compatibility/installer_config.py`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add scripts/install-hydra.sh tests/compatibility/installer.py tests/compatibility/installer_config.py
git commit -m "Let the installer choose a release version and farm mode"
```

### Task 8: Versioned releases in CI

**Files:**
- Create: `scripts/publish-release.sh`
- Create: `tests/compatibility/publish_release.py`
- Modify: `.github/workflows/ci.yml`, `docs/CI_RELEASES.md`, `docs/INSTALL.md`, `docs/TODO.md`

**Interfaces:**
- Produces: `scripts/publish-release.sh VERSION ARTIFACT_DIR` — exits non-zero before any GitHub call when the tag `VERSION` exists or when `main` != `GITHUB_SHA`; otherwise creates tag + release with notes (version, commit, commits since previous `v*` tag, archive SHA-256) and uploads `hydra-linux-x86_64-musl.tar.gz`, both binaries and `SHA256SUMS`.

- [ ] **Step 1: Write the failing test**

`tests/compatibility/publish_release.py` runs the script with a fake `gh` and `git` on `PATH` that record calls:
```python
def test_release_refuses_existing_tag(self): exit != 0, no `release create` recorded
def test_release_refuses_superseded_commit(self): main != sha → exit != 0, no calls
def test_release_creates_tag_then_release_then_assets(self): call order == ['tag','push','release create','release upload','release upload','release upload']
def test_release_notes_name_previous_tag(self): notes contain 'Changes since v0.1.9' and the commit subjects
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `python3 tests/compatibility/publish_release.py`
Expected: FAIL — script not found.

- [ ] **Step 3: Implement the script and switch the workflow**

`ci.yml`: the publication job runs only on `workflow_dispatch` with input `version` (required, pattern `^v[0-9]+\.[0-9]+\.[0-9]+$`), on `main`, guarded by `github.ref == 'refs/heads/main'`. Plain `main` pushes keep verify + artifact upload and no longer publish. Remove the `hydra-latest` delete/force steps. The S3 job keeps its `vars.HYDRA_PUBLISH_S3` gate and publishes the versioned object name `hydra-v<version>-…` instead of overwriting `hydra-core`/`hydra-guard` latest keys.

- [ ] **Step 4: Run tests to verify they pass**

Run: `python3 tests/compatibility/publish_release.py && python3 tests/compatibility/installer.py`
Expected: PASS.

- [ ] **Step 5: Update docs and commit**

```bash
git add scripts/publish-release.sh tests/compatibility/publish_release.py .github/workflows/ci.yml docs/CI_RELEASES.md docs/INSTALL.md docs/TODO.md
git commit -m "Publish a new versioned GitHub release instead of replacing hydra-latest"
```

### Task 9: Documentation, decision record and full verification

**Files:**
- Modify: `docs/farm.md`, `docs/INSTALL.md`, `docs/rules-integration.md` (service form paragraph), `DECISIONS.md`, `deploy/README.md`

- [ ] **Step 1: Document**

`DECISIONS.md` gets one dated entry: Farm-only mode is a start-up flag (not a settings key) and why; new services default to Inline + allow + history on; releases are versioned and `hydra-latest` is frozen. `docs/farm.md` gets a "Running Farm without the traffic stack" section with the exact command and the unit snippet. `docs/INSTALL.md` documents `--mode farm` and `--version`.

- [ ] **Step 2: Static checks**

Run: `cargo fmt --all -- --check && cargo clippy --locked --workspace --all-targets -- -D warnings && python3 scripts/check-architecture.py && python3 scripts/generate-frontend.py --check && git diff --check`
Expected: all clean.

- [ ] **Step 3: Tests**

Run: `cargo test --locked --workspace --lib --quiet && cargo test --locked -q -p hydra-guard --lib --features inline,kernel && (cd frontend && bun test)`
Expected: all pass; report counts.

- [ ] **Step 4: Build and remote verification**

Run: the static musl build (same command as the last release), then on team1 in a fresh isolated fixture: start `hydra-core serve --mode farm` with no Guard socket; confirm login, `GET /api/v1/system/mode` = `farm`, `/farm/teams` works, `/api/v1/services` = 404, the console lists Farm/Flags/Settings; restart the same database in full mode and confirm it starts and lists services. Then run the desktop Add-service walkthrough on the new form and a filter Drop rule on the Inline service. Record screenshots. Clean the fixture with the existing `cleanup.mjs` pattern.

- [ ] **Step 5: Commit, push and release**

```bash
git add docs DECISIONS.md deploy/README.md
git commit -m "Document farm mode, the simpler service form and versioned releases"
git push origin main
gh workflow run ci.yml --ref main -f version=v0.2.0
```
Then verify the `v0.2.0` release: tag points at `main`'s head, assets present (archive, both binaries, SHA256SUMS), archive `BUILD.txt` names the same commit, and `hydra-latest` still points at its previous commit.
