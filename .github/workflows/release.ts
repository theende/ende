#!/usr/bin/env -S deno run --check --allow-write=. --allow-read=. --lock=./tools/deno.lock.json
// Copyright 2026 the Ende authors. MIT license.

// Builds, signs and packages a release when a `v*` tag is pushed (the
// `release_tag` workflow pushes it), then attaches everything to a DRAFT
// GitHub release. Publishing the draft is a manual step; see
// doc/releasing.md. This is separate from the upstream release path in ci.ts
// (gated off by its `fullMatrix`).

import {
  createWorkflow,
  defineMatrix,
  expr,
  job,
  step,
} from "../../tools/gagen/mod.ts";
import {
  cargoHomeCacheKeyPrefix,
  cargoHomeCachePaths,
  cloneStdSubmoduleStep,
  dlEndeShEnabled,
  dlS3Env,
  getOsSpecificSteps,
  installEndeStep,
  installMinifierDenoStep,
  installRustStep,
  sysRootConfig,
} from "./common.ts";

// The tag being released: the pushed tag, or the `tag` input on a manual
// re-run. Steps read it from the RELEASE_TAG env var, never by interpolating
// it into a script.
const releaseTag = "${{ inputs.tag || github.ref_name }}";
const releaseRef =
  "${{ inputs.tag && format('refs/tags/{0}', inputs.tag) || github.ref }}";

const checkoutTagStep = step({
  name: "Clone repository",
  uses: "actions/checkout@v6",
  with: {
    ref: releaseRef,
    "fetch-depth": 1,
    submodules: false,
  },
});

// === verify ===

const versionStep = step({
  id: "version",
  name: "Check the tag matches cli/lib/version.txt",
  run: [
    'ende run --allow-read=. tools/release/verify_release_tag.ts "$RELEASE_TAG"',
    'echo "version=${RELEASE_TAG#v}" >> "$GITHUB_OUTPUT"',
  ],
  outputs: ["version"] as const,
});

const verifyJob = job("verify", {
  name: "verify tag",
  runsOn: "ubuntu-24.04",
  timeoutMinutes: 10,
  steps: [checkoutTagStep, installEndeStep, versionStep],
  outputs: {
    version: versionStep.outputs.version,
  },
});

// === build ===
//
// (Ende only.) Two phases: build_runtime builds and packages the runtimes
// (endert, libendert) that `ende compile` and `ende desktop` download,
// runtime_sums writes their SHA-256 sums to runtime_sums.txt, and build builds
// `ende` with those sums embedded (ENDE_RUNTIME_SUMS, see cli/build.rs), so it
// refuses archives that aren't these exact bytes.

// cli/standalone/runtime_sums.rs RELEASE_TARGETS lists the same targets:
// cli/build.rs refuses a runtime_sums.txt that lacks one of them.
const releaseTargets = [
  {
    target: "aarch64-apple-darwin",
    runner: "macos-15",
    os: "macos",
    arch: "aarch64",
  },
  {
    target: "x86_64-unknown-linux-gnu",
    runner: "ubuntu-24.04",
    os: "linux",
    arch: "x86_64",
  },
  {
    target: "aarch64-unknown-linux-gnu",
    runner: "ubuntu-24.04-arm",
    os: "linux",
    arch: "aarch64",
  },
  {
    target: "x86_64-pc-windows-msvc",
    runner: "windows-2022",
    os: "windows",
    arch: "x86_64",
  },
] as const;
const targetNames = releaseTargets.map(({ target }) => target).join(" ");
const matrix = defineMatrix({ include: releaseTargets });
const isLinux = matrix.os.equals("linux");
const isMacos = matrix.os.equals("macos");
const isWindows = matrix.os.equals("windows");

// Signing runs only when its secrets are configured. Step `if:`s can't read
// secrets, so the job exposes whether each one is set (not its value: the
// build runs third-party build scripts, which must not see the secrets).
const hasAppleCertificate = expr("env.HAS_APPLE_CERTIFICATE").equals("true");
const hasAppleNotaryKey = expr("env.HAS_APPLE_NOTARY_KEY").equals("true");
const hasWindowsCertificate = expr("env.HAS_WINDOWS_CERTIFICATE").equals(
  "true",
);

const { installPythonStep, setupPrebuiltMacStep, installLldStep } =
  getOsSpecificSteps({
    isWindows,
    isMacos,
    isAarch64: matrix.arch.equals("aarch64"),
  });

const setupSteps = [
  step({
    name: "Configure git",
    run: [
      "git config --global core.symlinks true",
      "git config --global fetch.parallel 32",
    ],
  }),
  checkoutTagStep,
  step({
    // cURL's --ipv4 flag is busted on the macOS runners (see ci.ts)
    name: "Remove macOS cURL --ipv4 flag",
    if: isMacos,
    run: "rm ~/.curlrc || true",
  }),
  cloneStdSubmoduleStep,
  setupPrebuiltMacStep,
  step({
    // CI's cargo home (crate registry and git checkouts), so the build jobs
    // don't download every crate again. Restore only: a release saves no
    // cache. A tag run can read caches saved on the default branch; with no
    // CI cache for the target (lean CI builds no linux-aarch64), cargo
    // downloads as before. target/ is not restored: CI builds no release
    // profile to share.
    name: "Restore CI's cargo home cache",
    uses: "actions/cache/restore@v5",
    with: {
      path: cargoHomeCachePaths.join("\n"),
      key: "never_saved",
      "restore-keys": `${
        cargoHomeCacheKeyPrefix(matrix.os, matrix.arch, "build-main")
      }-`,
    },
  }),
];

const sysrootStep = step({
  // Same sysroot as ci.ts's release builds: links against an old glibc so
  // the binaries run on older distros (e.g. Ubuntu 22.04, Debian 12).
  if: isLinux,
  ...sysRootConfig,
});

const fetchTsc7Step = step({
  // The pinned TypeScript 7 compiler for `--unstable-tsc7` (version from
  // cli/tsc7_sums.lock), checked against the mirror's checksum and the
  // lock. cli/build.rs embeds it from ENDE_TSC7_DIR and checks it again. A
  // failed download or check fails the release. The runtime phase only needs
  // its NOTICE.txt, which every zip carries.
  name: "Fetch TypeScript 7 compiler",
  run: [
    'dir="$(./tools/release/fetch_tsc7.sh "$TARGET" "$RUNNER_TEMP/tsc7")"',
    'echo "ENDE_TSC7_DIR=$dir" >> "$GITHUB_ENV"',
  ],
});

// Both phases select the same packages and features, so Cargo resolves the
// same features for the crates ende and endert share as when one command
// built both binaries; only the `--bin` differs.
const cargoBuild =
  "cargo build --release --locked -p ende -p endert --features=ende/panic-trace";
const cargoBuildEnv = { ENDE_SNAPSHOT_MINIFY_SOURCES: "1" };

const runtimeBuildSteps = step.dependsOn(
  installLldStep,
  installMinifierDenoStep,
  installPythonStep,
  installRustStep,
)(
  sysrootStep,
  fetchTsc7Step,
  {
    name: "Build runtimes",
    env: cargoBuildEnv,
    run: [
      "df -h",
      `${cargoBuild} --bin endert`,
      // The desktop runtime (libendert cdylib) that `ende compile` downloads
      // for desktop apps. Built separately, as in ci.ts: on Windows both
      // packages write endert.pdb and racing linkers corrupt it.
      "cargo build --release --locked -p endert_desktop",
      "df -h",
    ],
  },
  {
    name: "Strip runtimes (linux)",
    if: isLinux,
    run: [
      "cd target/release",
      // Debug info only: `ende compile` rewrites endert's ELF and needs its
      // symbol table to keep relocations intact (see ci.ts).
      "strip --strip-debug endert libendert.so",
    ],
  },
  {
    name: "Strip runtimes (mac)",
    if: isMacos,
    run: [
      "cd target/release",
      "strip -x -S endert libendert.dylib",
    ],
  },
);

const buildSteps = step.dependsOn(
  installLldStep,
  installMinifierDenoStep,
  installPythonStep,
  installRustStep,
)(
  sysrootStep,
  fetchTsc7Step,
  {
    name: "Embed the runtime archive sums",
    run:
      'echo "ENDE_RUNTIME_SUMS=$RUNNER_TEMP/runtime/runtime_sums.txt" >> "$GITHUB_ENV"',
  },
  {
    name: "Build ende",
    env: cargoBuildEnv,
    run: [
      "df -h",
      `${cargoBuild} --bin ende`,
      "df -h",
    ],
  },
  {
    name: "Strip ende (linux)",
    if: isLinux,
    run: "strip --strip-debug target/release/ende",
  },
  {
    name: "Strip ende (mac)",
    if: isMacos,
    run: "strip -x -S target/release/ende",
  },
  {
    name: "Check ende binary runs on an old glibc (linux)",
    if: isLinux,
    run: 'sudo chroot /sysroot "$(pwd)/target/release/ende" --version',
  },
);

// Only `ende` is signed. `ende compile` rewrites endert (and libsui re-signs
// it ad hoc on macOS), so a signature on it would not survive anyway.
const macSignSteps = step.if(isMacos.and(hasAppleCertificate))(
  {
    name: "Sign ende (mac)",
    env: {
      APPLE_CERTIFICATE_P12: "${{ secrets.APPLE_CERTIFICATE_P12 }}",
      APPLE_CERTIFICATE_PASSWORD: "${{ secrets.APPLE_CERTIFICATE_PASSWORD }}",
    },
    run: [
      'KEYCHAIN="$RUNNER_TEMP/release.keychain-db"',
      'KEYCHAIN_PASSWORD="$(openssl rand -base64 24)"',
      'echo "$APPLE_CERTIFICATE_P12" | base64 --decode > "$RUNNER_TEMP/cert.p12"',
      'security create-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN"',
      'security set-keychain-settings -lut 21600 "$KEYCHAIN"',
      'security unlock-keychain -p "$KEYCHAIN_PASSWORD" "$KEYCHAIN"',
      'security import "$RUNNER_TEMP/cert.p12" -k "$KEYCHAIN" -f pkcs12 -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign',
      'rm "$RUNNER_TEMP/cert.p12"',
      'security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$KEYCHAIN_PASSWORD" "$KEYCHAIN" > /dev/null',
      'security list-keychains -d user -s "$KEYCHAIN" "$HOME/Library/Keychains/login.keychain-db"',
      'IDENTITY="$(security find-identity -v -p codesigning "$KEYCHAIN" | grep -m 1 "Developer ID Application" | awk \'{print $2}\')"',
      'if [ -z "$IDENTITY" ]; then echo "::error::No Developer ID Application identity in APPLE_CERTIFICATE_P12"; exit 1; fi',
      // The hardened runtime needs the JIT entitlements V8 relies on.
      'codesign --force --options runtime --timestamp --entitlements cli/entitlements.plist --keychain "$KEYCHAIN" --sign "$IDENTITY" target/release/ende',
      "codesign --verify --strict --verbose=2 target/release/ende",
    ],
  },
);

const windowsSignStep = step({
  // Signs with a PFX. Newer OV/EV certificates are only issued on hardware
  // tokens/HSMs, so instead use a cloud signing service such as Azure Trusted
  // Signing (what upstream Deno uses: azure/login +
  // Azure/artifact-signing-action, see the ci.ts history) in place of this
  // step.
  name: "Sign ende.exe (windows)",
  if: isWindows.and(hasWindowsCertificate),
  shell: "pwsh",
  env: {
    WINDOWS_CERTIFICATE_PFX: "${{ secrets.WINDOWS_CERTIFICATE_PFX }}",
    WINDOWS_CERTIFICATE_PASSWORD: "${{ secrets.WINDOWS_CERTIFICATE_PASSWORD }}",
  },
  run: [
    '$Pfx = Join-Path $env:RUNNER_TEMP "cert.pfx"',
    "[IO.File]::WriteAllBytes($Pfx, [Convert]::FromBase64String($env:WINDOWS_CERTIFICATE_PFX))",
    '$SignTool = (Get-ChildItem -Path "C:\\Program Files*\\Windows Kits\\*\\bin\\*\\x64\\signtool.exe" -Recurse -ErrorAction SilentlyContinue | Select-Object -First 1).FullName',
    "& $SignTool sign /f $Pfx /p $env:WINDOWS_CERTIFICATE_PASSWORD /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 target\\release\\ende.exe",
    '$SignExit = $LASTEXITCODE; Remove-Item $Pfx; if ($SignExit -ne 0) { throw "signtool sign failed" }',
    "& $SignTool verify /pa /v target\\release\\ende.exe",
    'if ($LASTEXITCODE -ne 0) { throw "signtool verify failed" }',
  ],
});

const smokeTestStep = step({
  name: "Smoke test",
  env: { NO_COLOR: 1 },
  run: [
    'out="$(target/release/ende --version | tr -d "\\r")"',
    'echo "$out"',
    'expected="ende $ENDE_VERSION (release, $TARGET)"',
    'read -r first_line <<< "$out"',
    'if [ "$first_line" != "$expected" ]; then echo "::error::ende --version does not start with: $expected"; exit 1; fi',
    'actual="$(target/release/ende eval "console.log(Ende.version.ende)" | tr -d "\\r")"',
    'if [ "$actual" != "$ENDE_VERSION" ]; then echo "::error::Ende.version.ende is $actual, expected $ENDE_VERSION"; exit 1; fi',
    // Only a build with the embedded tsc can run this (no ENDE_TSC_BIN here);
    // the fresh ENDE_DIR makes it extract tsc.
    'printf "const n: number = 1;\\nconsole.log(n);\\n" > "$RUNNER_TEMP/tsc7_smoke.ts"',
    'if ! ENDE_DIR="$RUNNER_TEMP/tsc7_smoke_ende_dir" target/release/ende check --unstable-tsc7 "$RUNNER_TEMP/tsc7_smoke.ts"; then echo "::error::ende check --unstable-tsc7 failed: is tsc embedded?"; exit 1; fi',
  ],
});

// (Ende only.) Compiles a program for every target from the runtime archives
// in a fresh download cache, with downloads pointed at a closed port, then
// swaps one archive for another and expects `ende compile` to refuse it, which
// only an `ende` with the sums embedded does. Meanwhile a fake endert sits next
// to `ende` in target/ and ENDE_TESTING_RUNTIME_SUMS names no file: a dev build
// would use the one or fail reading the other, a release build ignores both.
const runtimeSmokeTestStep = step({
  name: "Smoke test the runtime archives",
  env: { NO_COLOR: 1 },
  run: [
    'smoke="$RUNNER_TEMP/runtime_smoke"',
    'EXE=""; if [ "$RUNNER_OS" = Windows ]; then EXE=.exe; fi',
    'cache="$smoke/ende_dir/dl/release/v$ENDE_VERSION"',
    'mkdir -p "$cache"',
    'ende="target/release/ende$EXE"',
    'printf "not endert" > "target/release/endert$EXE"',
    "export ENDE_TESTING_RUNTIME_SUMS=/nonexistent",
    `for target in ${targetNames}; do`,
    '  cp "$RUNNER_TEMP/runtime/endert-$target.zip" "$RUNNER_TEMP/runtime/libendert-$target.zip" "$cache/"',
    "done",
    'printf \'console.log("runtime ok");\\n\' > "$smoke/main.ts"',
    'export ENDE_DIR="$smoke/ende_dir"',
    "export ENDE_DONT_USE_INTERNAL_BASE_RUNTIME_URL=http://127.0.0.1:9",
    `for target in ${targetNames}; do`,
    '  if ! "$ende" compile --target "$target" --output "$smoke/out-$target" "$smoke/main.ts"; then',
    '    echo "::error::ende compile --target $target failed with this release\'s runtime archives"',
    "    exit 1",
    "  fi",
    "done",
    'program="$smoke/out-$TARGET"; if [ -f "$program.exe" ]; then program="$program.exe"; fi',
    'actual="$("$program" | tr -d "\\r")"',
    'if [ "$actual" != "runtime ok" ]; then echo "::error::The compiled program printed: $actual"; exit 1; fi',
    'cp "$cache/libendert-$TARGET.zip" "$cache/endert-$TARGET.zip"',
    'if out="$("$ende" compile --output "$smoke/swapped" "$smoke/main.ts" 2>&1)"; then',
    '  echo "$out"',
    '  echo "::error::ende compile used a swapped endert archive: are the runtime archive sums embedded?"',
    "  exit 1",
    "fi",
    'echo "$out"',
    'if ! grep -q "does not match the SHA-256 sum embedded in ende" <<< "$out"; then',
    '  echo "::error::ende compile refused the swapped endert archive, but not for its SHA-256 sum"',
    "  exit 1",
    "fi",
    'rm "target/release/endert$EXE"',
  ],
});

// Delta patch from the latest published GitHub release, for `ende upgrade`'s
// delta path (cli/tools/upgrade.rs). Skipped when there is none.
const deltaStep = step({
  name: "Generate delta patch",
  env: {
    GH_TOKEN: "${{ github.token }}",
    GH_REPO: "${{ github.repository }}",
  },
  run: [
    'PREV_TAG="$(gh release view --json tagName --jq .tagName 2> /dev/null || true)"',
    'if [ -z "$PREV_TAG" ] || [ "$PREV_TAG" = "$RELEASE_TAG" ]; then',
    '  echo "No previous published release, skipping delta"',
    "  exit 0",
    "fi",
    'if ! gh release download "$PREV_TAG" --pattern "ende-$TARGET.zip" --dir prev-release; then',
    '  echo "$PREV_TAG has no ende-$TARGET.zip, skipping delta"',
    "  exit 0",
    "fi",
    "cd prev-release",
    'if command -v unzip > /dev/null; then unzip -o "ende-$TARGET.zip"; else 7z x -y "ende-$TARGET.zip"; fi',
    "cd ..",
    "cargo build --release --locked -p bsdiff_helper",
    'EXE=""; if [ "$RUNNER_OS" = Windows ]; then EXE=.exe; fi',
    "mkdir -p dist",
    '"target/release/bsdiff_helper$EXE" "prev-release/ende$EXE" "target/release/ende$EXE" "dist/ende-$TARGET.from-${PREV_TAG#v}.bsdiff"',
  ],
});

const packageStep = step({
  name: "Package",
  run:
    './tools/release/package_release.sh ende "$TARGET" target/release dist "$ENDE_TSC7_DIR/NOTICE.txt"',
});

// Notarizes the exact zip being shipped. A bare executable can't be stapled,
// so Gatekeeper looks the ticket up online on first run.
const notarizeStep = step({
  name: "Notarize ende (mac)",
  if: isMacos.and(hasAppleCertificate).and(hasAppleNotaryKey),
  env: {
    APPLE_NOTARY_KEY: "${{ secrets.APPLE_NOTARY_KEY }}",
    APPLE_NOTARY_KEY_ID: "${{ secrets.APPLE_NOTARY_KEY_ID }}",
    APPLE_NOTARY_ISSUER_ID: "${{ secrets.APPLE_NOTARY_ISSUER_ID }}",
  },
  run: [
    'KEY="$RUNNER_TEMP/notary_key.p8"',
    'printf "%s" "$APPLE_NOTARY_KEY" > "$KEY"',
    'AUTH=(--key "$KEY" --key-id "$APPLE_NOTARY_KEY_ID" --issuer "$APPLE_NOTARY_ISSUER_ID")',
    'xcrun notarytool submit "dist/ende-$TARGET.zip" "${AUTH[@]}" --wait --timeout 30m --output-format json > notary.json || true',
    "cat notary.json",
    'if [ "$(jq -r .status notary.json)" != Accepted ]; then',
    '  ID="$(jq -r ".id // empty" notary.json)"',
    '  if [ -n "$ID" ]; then xcrun notarytool log "$ID" "${AUTH[@]}"; fi',
    '  rm "$KEY"',
    '  echo "::error::Notarization failed"',
    "  exit 1",
    "fi",
    'rm "$KEY"',
  ],
});

// The runtimes are the exact bytes that ship.
const buildRuntimeJob = job("build_runtime", {
  name: `build runtime ${matrix.target}`,
  needs: [verifyJob],
  runsOn: matrix.runner,
  timeoutMinutes: 240,
  strategy: {
    matrix,
    failFast: false,
  },
  defaults: {
    // GH actions does not fail fast by default on Windows
    run: { shell: "bash" },
  },
  env: {
    CARGO_TERM_COLOR: "always",
    RUST_BACKTRACE: "full",
    TARGET: matrix.target,
  },
  steps: [
    ...setupSteps,
    runtimeBuildSteps,
    step({
      name: "Package runtimes",
      run:
        './tools/release/package_release.sh runtime "$TARGET" target/release dist "$ENDE_TSC7_DIR/NOTICE.txt"',
    }),
    step({
      name: "Upload runtime archives",
      uses: "actions/upload-artifact@v6",
      with: {
        name: `runtime-${matrix.target}`,
        path: "dist/*",
        "if-no-files-found": "error",
        "retention-days": 7,
      },
    }),
  ],
});

// Matches the runtime-<target> artifacts and runtime-sums.
const downloadRuntimesStep = (path: string) =>
  step({
    name: "Download runtime archives",
    uses: "actions/download-artifact@v7",
    with: {
      pattern: "runtime-*",
      path,
      "merge-multiple": true,
    },
  });

// `# version: v<version>` and `<sha256>  <archive>` for each runtime archive,
// in the format cli/standalone/runtime_sums.rs checks.
const runtimeSumsJob = job("runtime_sums", {
  name: "runtime archive sums",
  needs: [buildRuntimeJob],
  runsOn: "ubuntu-24.04",
  timeoutMinutes: 10,
  steps: [
    downloadRuntimesStep("dist"),
    step({
      name: "Write runtime_sums.txt",
      run: [
        "cd dist",
        'printf "# version: %s\\n" "$RELEASE_TAG" > runtime_sums.txt',
        `for target in ${targetNames}; do`,
        "  for prefix in endert libendert; do",
        '    archive="$prefix-$target.zip"',
        '    sha256sum --check --strict "$archive.sha256sum"',
        '    sha256sum "$archive" >> runtime_sums.txt',
        "  done",
        "done",
        `if [ "$(find . -name "*.zip" | wc -l)" -ne ${
          releaseTargets.length * 2
        } ]; then`,
        "  ls -l",
        '  echo "::error::Expected an endert and a libendert archive per target, and nothing else"',
        "  exit 1",
        "fi",
        "cat runtime_sums.txt",
      ],
    }),
    step({
      name: "Upload runtime_sums.txt",
      uses: "actions/upload-artifact@v6",
      with: {
        name: "runtime-sums",
        path: "dist/runtime_sums.txt",
        "if-no-files-found": "error",
        "retention-days": 7,
      },
    }),
  ],
});

const buildJob = job("build", {
  name: `build ${matrix.target}`,
  needs: [verifyJob, runtimeSumsJob],
  runsOn: matrix.runner,
  timeoutMinutes: 240,
  strategy: {
    matrix,
    failFast: false,
  },
  defaults: {
    // GH actions does not fail fast by default on Windows
    run: { shell: "bash" },
  },
  env: {
    CARGO_TERM_COLOR: "always",
    RUST_BACKTRACE: "full",
    TARGET: matrix.target,
    ENDE_VERSION: verifyJob.outputs.version,
    HAS_APPLE_CERTIFICATE: "${{ secrets.APPLE_CERTIFICATE_P12 != '' }}",
    HAS_APPLE_NOTARY_KEY: "${{ secrets.APPLE_NOTARY_KEY != '' }}",
    HAS_WINDOWS_CERTIFICATE: "${{ secrets.WINDOWS_CERTIFICATE_PFX != '' }}",
  },
  steps: [
    ...setupSteps,
    downloadRuntimesStep("${{ runner.temp }}/runtime"),
    buildSteps,
    macSignSteps,
    windowsSignStep,
    smokeTestStep,
    runtimeSmokeTestStep,
    deltaStep,
    packageStep,
    notarizeStep,
    step({
      name: "Upload release assets",
      uses: "actions/upload-artifact@v6",
      with: {
        name: `release-${matrix.target}`,
        path: "dist/*",
        "if-no-files-found": "error",
        "retention-days": 7,
      },
    }),
  ],
});

const downloadAssetsStep = step({
  name: "Download release assets",
  uses: "actions/download-artifact@v7",
  with: {
    pattern: "release-*",
    path: "dist",
    "merge-multiple": true,
  },
});

// (Ende only.) Fails unless dist has the `ende`, `endert` and `libendert` zips
// of every target and runtime_sums.txt, so a lost artifact can't make an
// upload silently incomplete.
const checkDistStep = step({
  name: "Check every archive is there",
  run: [
    "missing=0",
    `for target in ${targetNames}; do`,
    "  for prefix in ende endert libendert; do",
    '    if [ ! -f "dist/$prefix-$target.zip" ]; then echo "::error::dist has no $prefix-$target.zip"; missing=1; fi',
    "  done",
    "done",
    'if [ ! -f dist/runtime_sums.txt ]; then echo "::error::dist has no runtime_sums.txt"; missing=1; fi',
    `if [ "$(find dist -name "*.zip" | wc -l)" -ne ${
      releaseTargets.length * 3
    } ]; then ls -l dist; echo "::error::dist has other zips than these"; missing=1; fi`,
    'exit "$missing"',
  ],
});

// === release ===

const releaseJob = job("release", {
  name: "draft GitHub release",
  needs: [buildRuntimeJob, runtimeSumsJob, buildJob],
  runsOn: "ubuntu-24.04",
  timeoutMinutes: 30,
  permissions: { contents: "write" },
  steps: [
    downloadAssetsStep,
    downloadRuntimesStep("dist"),
    checkDistStep,
    step({
      name: "Create draft release",
      env: {
        GH_TOKEN: "${{ github.token }}",
        GH_REPO: "${{ github.repository }}",
      },
      run: [
        "ls -l dist",
        "cd dist",
        'IS_DRAFT="$(gh release view "$RELEASE_TAG" --json isDraft --jq .isDraft 2> /dev/null || true)"',
        'if [ -z "$IS_DRAFT" ]; then',
        '  gh release create "$RELEASE_TAG" --draft --verify-tag --title "$RELEASE_TAG" --generate-notes ./*',
        'elif [ "$IS_DRAFT" = true ]; then',
        '  echo "Draft for $RELEASE_TAG exists, replacing its assets"',
        '  gh release upload "$RELEASE_TAG" --clobber ./*',
        "else",
        '  echo "::error::$RELEASE_TAG is already published; refusing to replace its assets"',
        "  exit 1",
        "fi",
      ],
    }),
  ],
});

// === dl.ende.sh ===

// Uploads the runtime archives `ende compile` downloads for this version, and
// the `ende` zips CI's tooling jobs install (tools/release/fetch_ende.sh), so
// those don't depend on GitHub release downloads. Not the delta patches or the
// extracted binary's checksum: `ende upgrade` takes those from GitHub.
// They can go up before the release is published: nothing points at
// `release/v<version>/` until an `ende` of that version exists, and
// fetch_ende.sh only fetches the version its lock pins. Once it is published
// they must not change: its `ende` refuses runtime archives other than the
// ones whose sums it embeds, and a re-run rebuilds them, not bit for bit.
// `release-latest.txt` (what `ende upgrade` checks) must not change until the
// GitHub release is published, so the post_publish workflow updates it.
const dlJob = job("dl_ende_sh", {
  name: "upload archives to dl.ende.sh",
  needs: [buildRuntimeJob, runtimeSumsJob, buildJob],
  if: dlEndeShEnabled,
  runsOn: "ubuntu-24.04",
  timeoutMinutes: 30,
  env: {
    // Purging the CDN cache is optional (Cloudflare only).
    HAS_CLOUDFLARE_TOKEN: "${{ secrets.CLOUDFLARE_API_TOKEN != '' }}",
  },
  steps: [
    // For tools/release/purge_cdn_cache.ts.
    checkoutTagStep,
    installEndeStep,
    step({
      // (Ende only.) The tags endpoint returns only published releases, so a
      // 404 means a draft or none.
      name: "Refuse to replace a published release's archives",
      env: {
        GH_TOKEN: "${{ github.token }}",
        GH_REPO: "${{ github.repository }}",
      },
      run: [
        'if draft="$(gh api "repos/$GH_REPO/releases/tags/$RELEASE_TAG" --jq .draft 2> gh_error.txt)"; then',
        '  if [ "$draft" != true ]; then',
        '    echo "::error::$RELEASE_TAG is already published; refusing to replace its archives on dl.ende.sh"',
        "    exit 1",
        "  fi",
        'elif ! grep -q "HTTP 404" gh_error.txt; then',
        "  cat gh_error.txt",
        '  echo "::error::Could not check whether $RELEASE_TAG is published"',
        "  exit 1",
        "fi",
      ],
    }),
    downloadAssetsStep,
    downloadRuntimesStep("dist"),
    checkDistStep,
    step({
      name: "Upload ende, endert and libendert archives",
      env: dlS3Env,
      run: [
        'aws s3 cp dist/ "s3://$DL_S3_BUCKET/release/$RELEASE_TAG/" --recursive --exclude "*" --include "ende-*.zip" --include "ende-*.zip.sha256sum" --include "endert-*" --include "libendert-*"',
      ],
    }),
    step({
      // (Ende only.) A re-run replaces these files, and the edge may still
      // hold the earlier ones.
      name: "Purge CDN cache",
      if: expr("env.HAS_CLOUDFLARE_TOKEN").equals("true"),
      env: {
        CLOUDFLARE_ZONE_ID: "${{ secrets.CLOUDFLARE_ZONE_ID }}",
        CLOUDFLARE_API_TOKEN: "${{ secrets.CLOUDFLARE_API_TOKEN }}",
      },
      run: [
        "files=()",
        `for target in ${targetNames}; do`,
        "  for archive in ende endert libendert; do",
        '    files+=("release/$RELEASE_TAG/$archive-$target.zip" "release/$RELEASE_TAG/$archive-$target.zip.sha256sum")',
        "  done",
        "done",
        'ende run -A --lock=tools/deno.lock.json tools/release/purge_cdn_cache.ts "${files[@]}"',
      ],
    }),
    step({
      // (Ende only.) What a release `ende` downloads must be what it embeds
      // the sums of.
      name: "Check dl.ende.sh serves this release's runtime archives",
      run: [
        "mkdir dl_check",
        "cd dl_check",
        `for target in ${targetNames}; do`,
        "  for prefix in endert libendert; do",
        '    curl -fsSL --retry 3 -o "$prefix-$target.zip" "https://dl.ende.sh/release/$RELEASE_TAG/$prefix-$target.zip"',
        "  done",
        "done",
        'if ! grep -v "^#" ../dist/runtime_sums.txt | sha256sum --check --strict; then',
        '  echo "::error::dl.ende.sh serves runtime archives other than this release\'s. If the edge cache holds earlier ones, purge it (tools/release/purge_cdn_cache.ts) and re-run this job."',
        "  exit 1",
        "fi",
      ],
    }),
  ],
});

const workflow = createWorkflow({
  name: "release",
  on: {
    push: { tags: ["v*"] },
    // Re-run the release for an existing tag, e.g. after a flaky build.
    workflow_dispatch: {
      inputs: {
        tag: {
          description: "Existing release tag to build, e.g. v2026.10.14",
          type: "string",
          required: true,
        },
      },
    },
  },
  permissions: { contents: "read" },
  concurrency: {
    group: `release-${releaseTag}`,
    cancelInProgress: false,
  },
  env: {
    RELEASE_TAG: releaseTag,
  },
  jobs: [
    verifyJob,
    buildRuntimeJob,
    runtimeSumsJob,
    buildJob,
    releaseJob,
    dlJob,
  ],
});

const header = "# GENERATED BY ./release.ts -- DO NOT DIRECTLY EDIT";

export function generate() {
  return workflow.toYamlString({ header });
}

export const RELEASE_YML_URL = new URL(
  "./release.generated.yml",
  import.meta.url,
);

if (import.meta.main) {
  workflow.writeOrLint({ filePath: RELEASE_YML_URL, header });
}
