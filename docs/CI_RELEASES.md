# CI releases

`.github/workflows/ci.yml` runs on main pushes affecting source/build/test/workflow paths, matching pull requests, and manual dispatch. The verification job builds Vue into Core, validates contracts, runs Rust/frontend/integration tests and produces static x86_64 Linux binaries. The existing Actions ZIP/tar artifact remains downloadable for 30 days.

The final **Publish versioned Linux binaries to S3** job runs only for a manual release dispatch (see below) when the repository Actions variable `HYDRA_PUBLISH_S3` is `true`. It downloads the artifact from that exact run and writes each binary under its unversioned key (`hydra-core`, `hydra-guard`) and under immutable versioned keys (`releases/<version>/hydra-core`, `releases/<version>/hydra-guard`). Publication is serialized; an in-progress upload is not canceled by a newer run.

## Versioned GitHub releases

Releases are immutable and made on purpose. A push to `main` only verifies the build and keeps the Actions artifact; it publishes nothing.

To publish, dispatch **Rust verification** on `main` with a new version:

```bash
gh workflow run ci.yml --ref main -f version=v0.2.0
```

After verification, **Publish versioned GitHub release** runs `scripts/publish-release.sh`. It refuses, before any GitHub change, when the tag already exists, when the build is no longer main's current commit, or when `BUILD.txt` does not name the verified commit. Otherwise it creates the `vX.Y.Z` tag, then the release, then uploads:

- `hydra-linux-x86_64-musl.tar.gz` — both binaries, `SHA256SUMS`, `BUILD.txt`
- `hydra-core-linux-x86_64-musl`, `hydra-guard-linux-x86_64-musl`, `SHA256SUMS` — the same files on their own

The release notes name the version, the commit, the changes since the previous `v*` tag, the archive SHA-256 and the install command. A dispatch without a version verifies the build and then fails the publish step with a clear message; nothing is published.

The earlier moving `hydra-latest` release is no longer replaced and stays as it was. The installer still accepts it for repositories that have no versioned release yet.

The installer accepts these sources:

| Option | Download and authorization |
| --- | --- |
| `--source github` | Archive from the newest release, or `--version vX.Y.Z`; no token. The only source that accepts `--version` |
| `--source github-auth` | Newest verified Actions artifact ZIP; Actions-read token; no `--version` |
| `--source s3` | Two binary objects with integrity metadata; stdin credentials; default source |
| `--archive PATH` | Already downloaded Actions ZIP or release tar archive |

See [installation](INSTALL.md) for full commands and recovery. S3 is optional and a skipped S3 job does not mean the public release failed. Its enabling variable and secrets must be configured separately; never put their values in source control.

## Build caches

The verification runner is pinned to Ubuntu24.04. Caches cover:

| Cache | Invalidation and behavior |
| --- | --- |
| Bun executable | Managed by setup-bun for pinned Bun1.4.3 |
| Bun package downloads | OS/architecture, Bun version and `frontend/bun.lock`; compatible downloads survive lockfile changes |
| pip downloads/wheels | OS/architecture, runner release and `scripts/requirements.txt`; pinned packages are still installed normally |
| Rust toolchain | `rust-toolchain.toml`, including rustfmt, clippy and native/musl/WASM target libraries |
| Cargo downloads and compiled dependencies | Rust version/environment, Cargo manifests/locks and build configuration; root and standalone length-prefixed plugin workspaces |

Cargo caching includes native debug/release, musl release and WASM sample targets. The cache action removes redundant registry source extraction, incremental state and workspace build outputs to keep the saved dependency cache useful. Main runs can save it even after a later check fails; PRs restore the shared main cache but do not save the Cargo cache. Cache actions are pinned to immutable commits.

The Vue production bundle rebuilds every run before embedding into Core. Tests and validation are never skipped on a cache hit. Runtime SQLite files, credentials, traffic, worker logs and temporary execution environments are not cached. The uv integration test gives child processes private temporary cache directories; setup-uv's global package cache is therefore deliberately disabled. Apt metadata is refreshed normally; protobuf and musl tools are installed together in one step.

The first run populates the new caches; a later run is required to measure warm-cache speed. The previous uncached successful verification took21m51s, including6m28s for native release and5m54s for static musl build. No speedup is claimed before a cache-hit run completes. Inspect **Actions → Caches**, `gh cache list`, or the cache-action log output for hit/miss and size information. Bump the toolchain cache's `v1` key segment to discard it manually when changing its target set.

## S3 destination

| Setting | Value |
| --- | --- |
| API endpoint | `https://s3.example.com` |
| Region | `example-region` |
| Bucket | `example-hydra-bucket` |
| Core object | `hydra-core`, and `releases/<version>/hydra-core` for a release |
| Guard object | `hydra-guard`, and `releases/<version>/hydra-guard` for a release |

The two unversioned keys are overwritten by each publication and keep the default S3 installer path working. A versioned release additionally writes immutable keys under `releases/<version>/`; earlier releases stay in place. No other prefixes, archives, manifests or timestamped objects are uploaded. Both objects carry `commit`, `sha256` and `target` metadata and a revalidation cache policy.

GitHub repository secrets:

- `HYDRA_S3_ACCESS_KEY_ID`
- `HYDRA_S3_SECRET_ACCESS_KEY`
- `HYDRA_S3_ENDPOINT`
- `HYDRA_S3_REGION`
- `HYDRA_S3_BUCKET`

To configure a value, use repository **Settings → Secrets and variables → Actions**, or `gh secret set NAME` and enter its value through the hidden prompt. Never place credentials in this repository, workflow literals, URLs or command arguments.

The runner needs Ubuntu 24.04's AWS CLI, GitHub CLI, Python, tar, readelf and sha256sum. The publish script forces path-style Signature V4 against the custom HTTPS endpoint. The release key needs object upload permission for the two keys; bucket listing and object read permission are not required. Before either upload, it checks the archive's binary hashes, BUILD.txt commit/target and static ELF headers. Each upload sends Content-MD5 and validates Garage's single-part ETag response against that checksum. SHA-256 is retained as object metadata.

Two separate S3 objects cannot be replaced atomically: if one upload fails, the job fails and rerunning publication replaces both. There is no extra staging object/manifest because the release bucket is intended to contain only the latest pair. Object metadata identifies the commit for each binary.

## Reproduce publication

With credentials already exported securely, download the verified Actions artifact and run:

```bash
export AWS_DEFAULT_REGION=example-region
export HYDRA_S3_ENDPOINT=https://s3.example.com
export HYDRA_S3_BUCKET=example-hydra-bucket
export GITHUB_SHA=FULL_VERIFIED_COMMIT_SHA
scripts/publish-s3.sh /path/to/hydra-linux-x86_64-musl.tar.gz v0.2.0
```

For routine publication, dispatch **Rust verification** on `main` with the version to publish. Tests must pass before either publish job starts.

> **Retired history (2026-12-12).** The proxy data plane was deleted product-wide (see `DECISIONS.md` 061); this document is a historical delivery record (pre proxy removal) and is not a current guide and is kept only as history.
