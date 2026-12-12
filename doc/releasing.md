# Releasing

This page describes how an Ende release goes from a version bump to something
`ende upgrade` installs, what is automated, and which secrets and variables the
workflows need. The per-release checklist is generated from
`tools/release/release_doc_template.md` (see `tools/cut_a_release.md`).

## The flow

| Step | Workflow                 | Trigger                     | Result                                                                                                                      |
| ---- | ------------------------ | --------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| 1    | `start_release`          | manual                      | a gist with the release checklist                                                                                           |
| 2    | `version_bump`           | manual                      | a PR setting `cli/lib/version.txt` to today's ChronVer; merge it                                                            |
| 3    | `release_tag`            | manual                      | once CI passed on the commit, pushes the `v<version>` tag (with `ENDE_RELEASE_PAT`, so the push starts step 4)              |
| 4    | `release` (`release.ts`) | the `v*` tag push           | builds every target and creates a **draft** GitHub release with all assets; uploads the archives to dl.ende.sh (if enabled) |
| 5    | none                     | manual                      | review the draft's notes and assets, then **publish** it                                                                    |
| 6    | `post_publish`           | the release being published | updates `dl.ende.sh/release-latest.txt` and opens a PR pinning CI's tooling Ende to the release (if enabled)                |
| 7    | none                     | manual                      | merge that PR once its CI is green (see [After a release](#after-a-release))                                                |

The tag must point at a commit whose `cli/lib/version.txt` holds the same
version (`v` + the version); the `release` workflow's first job checks this and
stops otherwise.

`release_tag` tags the tip of the branch it runs on, and only if CI passed
there: `tools/release/check_ci_status.ts` reads the commit's `ci status` check
runs (ci.ts's aggregate job) with the workflow's token and refuses when there is
none, when one hasn't finished, or when the latest didn't succeed. After merging
the version bump PR, wait for CI on `primary` before running it. CI only runs on
its own for pushes to `primary` and PRs against it, so before tagging from
another branch (a patch release), run the `ci` workflow by hand on that branch.

## What users see when

- **Draft** (after step 4): only maintainers see it. Nothing points at it.
- **Published** (step 5): the assets are public, so upgrading to that exact
  version works, and the next release's delta patch is generated against it.
- **`release-latest.txt` updated** (step 6): `ende upgrade` (and the periodic
  update check) offer the new version. `ende upgrade` reads the version from
  `https://dl.ende.sh/release-latest.txt` and downloads the archive from the
  GitHub release, so this file must only change after publishing. If dl.ende.sh
  uploads are not enabled, upload the file by hand: its content is the tag, e.g.
  `v2026.10.14`, plus a newline.

To pull a bad release back, point `release-latest.txt` at the previous tag.

## After a release

CI's tooling jobs (lint, format, the workflow checks) install the Ende pinned in
`tools/ende_version.lock`, never the latest, so a release reaches them only
through a PR. The last step of `post_publish` opens it:
`tools/release/bump_ende_lock.ts` downloads each target's `ende-<target>.zip`
from dl.ende.sh, checks it against both the GitHub release's
`ende-<target>.zip.sha256sum` and dl.ende.sh's own, and pushes an
`ende_lock_v<version>` branch that changes only the lock's version and hashes.
It opens the PR with `ENDE_RELEASE_PAT`, since a PR opened with the default
`GITHUB_TOKEN` wouldn't start CI. The PR's CI run installs the new Ende, so it
tests the release on CI's tooling: merge the PR once its CI is green. Since only
the lock changes, CI runs `pre-build` and `lint` alone on the PR and on its
merge, and skips the build and test jobs (see
[Lock-only changes](./ci.md#lock-only-changes)).

If a check fails, the step writes nothing and fails the `post_publish` run; the
version files and the CDN purge before it are already done. If the step failed,
or didn't run because dl.ende.sh uploads are off (`DL_ENDE_SH_ENABLED`), bump
the lock by hand in a PR: set `# version:` to the new release, take each
target's hash from the GitHub release's `ende-<target>.zip.sha256sum`, and check
it against the zip on dl.ende.sh (`shasum -a 256 ende-<target>.zip`; step 4
uploads it, if enabled). `tools/release/fetch_ende.sh` fails unless the zip
matches both the lock and its `.sha256sum`. dprint isn't bumped per release;
when it is, its pins are in `tools/dprint_version.lock`.

## The `release` workflow

Generated from `.github/workflows/release.ts` (regenerate after editing it, as
with every workflow; see [`ci.md`](./ci.md)). Jobs:

1. **verify** — runs `tools/release/verify_release_tag.ts`.
2. **build_runtime** — one job per target (`aarch64-apple-darwin`,
   `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`,
   `x86_64-pc-windows-msvc`), with no shared build cache. It builds `endert` and
   the desktop runtime (`endert_desktop`, i.e. libendert), strips them and
   packages them with `tools/release/package_release.sh runtime`. These zips are
   the exact bytes that ship.
3. **runtime_sums** — checks each runtime zip against its `.sha256sum` and
   writes `runtime_sums.txt`: `# version: v<version>`, then `<sha256>  <zip>`
   for the 8 runtime zips.
4. **build** — one job per target. It fetches the pinned TypeScript 7 compiler
   for the target (see [TypeScript 7 compiler](#typescript-7-compiler)), builds
   `ende` with `ENDE_RUNTIME_SUMS` pointing at `runtime_sums.txt` (see
   [Runtime archive sums](#runtime-archive-sums)), strips it, signs it when the
   signing secrets exist, smoke tests it (`ende --version`, `Ende.version.ende`,
   `ende check --unstable-tsc7`, and `ende compile` for every target from the
   runtime zips with downloads off, then refusing a swapped zip), generates a
   delta patch from the latest published GitHub release (skipped when there is
   none), and runs `tools/release/package_release.sh ende`. Linux builds use the
   same sysroot setup as `ci.ts` (`sysRootConfig` in
   `.github/workflows/common.ts`), so the binaries link against an old glibc and
   run on older distributions; the job checks this by running `ende --version`
   inside the sysroot.
5. **release** — creates the draft release with
   `gh release create --draft
   --generate-notes`. A re-run replaces the assets
   of an existing draft and refuses to touch a published release.
6. **dl_ende_sh** — uploads `endert-*` and `libendert-*` to
   `release/v<version>/` on dl.ende.sh, which `ende compile` and `ende desktop`
   download from, and `ende-<target>.zip` with its `.zip.sha256sum`, which CI's
   tooling jobs install (`tools/release/fetch_ende.sh`). The delta patches,
   `ende-<target>.sha256sum` and `runtime_sums.txt` stay on GitHub only. It
   refuses to run once the tag's GitHub release is published.

Both build phases run `cargo build -p ende -p endert` with the same features and
differ only in `--bin`, so Cargo resolves the same features for the crates the
two binaries share as when one command built both. Building `endert` with
`-p endert` alone would change them.

Both build phases restore, read-only, the cargo home cache (crate registry and
git checkouts) that `ci.ts`'s `build` jobs save on `primary`, so they don't
download every crate again; a tag run can read the default branch's caches. Lean
CI saves none for `aarch64-unknown-linux-gnu`, so that target downloads as
before. They restore no `target/` cache (CI builds no release profile) and save
no cache.

Both build phases also install upstream Deno, pinned in
`installMinifierDenoStep` (`.github/workflows/common.ts`). The builds set
`ENDE_SNAPSHOT_MINIFY_SOURCES`, and the snapshot build scripts then minify the
runtime's JavaScript with rolldown under `deno run`, which `ende` can't do since
it has no npm support. Changing the pinned version can change the shipped
snapshot.

To rebuild an existing tag (for example after a flaky job), re-run the failed
jobs, or run the workflow by hand with the `tag` input. Re-running only failed
`build` jobs reuses the runtime zips and `runtime_sums.txt` of the first run.
Re-running `build_runtime` rebuilds the runtimes, whose bytes differ, so it also
rebuilds `ende` with new sums; if dl_ende_sh already uploaded the old zips to
dl.ende.sh, purge its cache for them afterwards
(`tools/release/purge_cdn_cache.ts`). Once the release is published, don't
re-run it: its `ende` only accepts the runtime zips it was built with.

Assets per target (`<target>` as above):

- `ende-<target>.zip` — `ende` (`ende.exe` on Windows), `LICENSE.md` and
  `NOTICE`
- `ende-<target>.zip.sha256sum`
- `ende-<target>.sha256sum` — SHA-256 of the extracted binary
- `endert-<target>.zip`, `endert-<target>.zip.sha256sum`
- `libendert-<target>.zip`, `libendert-<target>.zip.sha256sum` — holds
  `libendert.dylib`, `libendert.so` or `endert.dll`
- `ende-<target>.from-<previous version>.bsdiff` and `.bsdiff.sha256sum` — when
  there is a previous published release

and once per release:

- `runtime_sums.txt` — the SHA-256 sums embedded in `ende` (see below)

Every zip also holds the repository's `LICENSE.md` and `NOTICE`: the
repository's `NOTICE` followed by the `NOTICE.txt` of the embedded TypeScript 7
compiler. Checksum files read `<sha256>  <file name>`. The QuickJS runtimes
(`endert-quickjs-*`, used by `ende compile --engine quickjs`) are not built yet.

## Runtime archive sums

`ende compile` and `ende desktop` download `endert-<target>.zip` and
`libendert-<target>.zip` from dl.ende.sh (or read them from the download cache
in `<ENDE_DIR>/dl`). A release `ende` embeds the SHA-256 sums of its version's
runtime zips: `cli/build.rs` reads `runtime_sums.txt` from `ENDE_RUNTIME_SUMS`
and fails the build unless it is for the version in `cli/lib/version.txt` and
lists both zips of every release target (`cli/standalone/runtime_sums.rs`).
`ende` then refuses a downloaded zip that doesn't match, and downloads again a
cached one that doesn't (the download replaces it). It refuses a runtime it has
no sum for (such as `--engine quickjs`) before downloading anything. Builds
without `ENDE_RUNTIME_SUMS` (local, CI, `upgrade --pr`/`--branch`) don't check
the zips, and use the runtimes next to an `ende` in a `target/` folder when
there are any; a release `ende` never does. `ENDERT_BIN` and
`ENDERT_DESKTOP_BIN` are never checked.

## TypeScript 7 compiler

Release builds embed the TypeScript 7 `tsc` that `--unstable-tsc7` runs.
`tools/release/fetch_tsc7.sh <target> <work-dir>` downloads
`https://dl.ende.sh/tsc/<version>/tsc-<target>.zip` for the version in
`cli/tsc7_sums.lock`, checks it against the mirror's `.sha256sum`, unzips it
into `<work-dir>/<target>/`, checks `tsc` and the other files against the lock,
and prints that directory. The build job exports it as `ENDE_TSC7_DIR`, and
`cli/build.rs` checks the files again and embeds them. A failed download or
check fails the job, and the smoke test fails a binary without `tsc`. The mirror
is uploaded once per TypeScript version with `tools/tsc7_mirror.ts`; every
release target needs a line in the lock file and a zip on the mirror.

## Signing

Each signing step runs only when its secrets are set; otherwise the binaries
ship unsigned. Only `ende` is signed: `ende compile` rewrites `endert`, so a
signature on it would not survive.

| Secret                         | Used for                                                      |
| ------------------------------ | ------------------------------------------------------------- |
| `APPLE_CERTIFICATE_P12`        | base64 of a Developer ID Application certificate + key (.p12) |
| `APPLE_CERTIFICATE_PASSWORD`   | its password                                                  |
| `APPLE_NOTARY_KEY`             | contents of an App Store Connect API key (`AuthKey_*.p8`)     |
| `APPLE_NOTARY_KEY_ID`          | that key's ID                                                 |
| `APPLE_NOTARY_ISSUER_ID`       | the issuer ID shown with App Store Connect API keys           |
| `WINDOWS_CERTIFICATE_PFX`      | base64 of a code signing certificate + key (.pfx)             |
| `WINDOWS_CERTIFICATE_PASSWORD` | its password                                                  |

On macOS `ende` is signed with the hardened runtime and `cli/entitlements.plist`
(V8 needs the JIT entitlements), then the zip is notarized with `notarytool`. A
bare executable can't be stapled, so Gatekeeper checks the notarization online.
On Windows `ende.exe` is signed with `signtool` and timestamped. New Windows
certificates live on hardware tokens or HSMs and can't be exported as a .pfx;
with one of those, replace the step with a cloud signing service such as Azure
Trusted Signing (what upstream Deno uses).

## dl.ende.sh

dl.ende.sh is served from an S3-compatible bucket (Cloudflare R2, AWS S3, ...).
Uploads are off until the repository variable `DL_ENDE_SH_ENABLED` is `true`.
They need these repository secrets:

- `DL_S3_ENDPOINT` — e.g. `https://<account id>.r2.cloudflarestorage.com`
- `DL_S3_BUCKET`
- `DL_S3_ACCESS_KEY_ID`, `DL_S3_SECRET_ACCESS_KEY` — a key that can write to the
  bucket

and optionally the variable `DL_S3_REGION` (default `auto`, which R2 expects).
`post_publish` also writes `versions.json` (all released versions) and, when
`CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ZONE_ID` are set, purges the edge cache
for the files it changed. Its PR pinning CI's Ende (see
[After a release](#after-a-release)) needs `ENDE_RELEASE_PAT`.

## Install scripts

`curl -fsSL https://ende.sh/install.sh | sh` and
`irm https://ende.sh/install.ps1 | iex` run `tools/install/install.sh` and
`tools/install/install.ps1` from `primary`; ende.sh redirects both paths to
their raw GitHub URLs. They read the version from `release-latest.txt` (or take
one as an argument, or `$v` in PowerShell), download the archive from the GitHub
release, check its `.sha256sum`, and install to `~/.ende/bin`
(`$ENDE_INSTALL_ROOT/bin`). They need no change per release; the `install_test`
workflow runs them on every OS when they change.

## Checking the packaging locally

`tools/release/package_release.sh <runtime|ende> <target> <bin-dir> <out-dir> <typescript-notice>`
produces the assets above from a directory of built binaries (the runtime zips
or the `ende` ones), so it can be run against a local `cargo build --release` to
inspect the archives. `<typescript-notice>` is the `NOTICE.txt` in the directory
`fetch_tsc7.sh` unpacked.
