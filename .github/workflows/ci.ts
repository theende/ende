#!/usr/bin/env -S deno run --check --allow-write=. --allow-read=. --lock=./tools/deno.lock.json
// Copyright 2018-2026 the Deno authors. MIT license.
import { parse as parseToml } from "jsr:@std/toml@1";
import {
  Condition,
  conditions,
  createWorkflow,
  defineArtifact,
  defineExprObj,
  defineMatrix,
  expr,
  type ExpressionValue,
  job,
  literal,
  step,
} from "../../tools/gagen/mod.ts";
import {
  cacheVersion,
  cargoHomeCacheKeyPrefix,
  cargoHomeCachePaths,
  cloneStdSubmoduleStep,
  cloneSubmodule,
  getOsSpecificSteps,
  installDenoStep,
  installEndeStep,
  installMinifierDenoStep,
  installRustStep,
  sysRootConfig,
} from "./common.ts";

// Lean CI. While `fullMatrix` is false, CI only runs on pushes to and PRs
// against `primary` (plus the weekly schedule and manual dispatch), and only
// runs: pre-build, lint (linux and windows), the debug build/test/libs jobs
// for linux-x86_64 and macos-aarch64, the Windows-only tests, and the
// ci-status gate. The macOS jobs only run on the schedule and on manual
// dispatch, and the Windows-only tests not on PRs. Turned off: Windows builds
// and the full Windows tests, release builds (tag builds), WPT other than
// WebCryptoAPI (run on linux-x86_64 debug), benchmarks, ende_core
// nextest/miri.
// Restore the full matrix once Ende is fully operational by setting this to
// true and regenerating.
const fullMatrix = false;
const primaryBranch = "primary";

// Tests that fail by design until something outside this repo exists. They
// stay enabled (they run locally and in CI), but the CI test step tolerates
// exactly these failures; any other failing test still fails the job. Names
// are file_test_runner test names (`<test crate>::<path>`). Remove an entry as
// soon as the reason is gone.
const knownCiFailures: { name: string; reason: string }[] = [
  ...["unit::lint_plugin_test", "integration::coverage::no_snaps"].map(
    (name) => ({
      name,
      reason: "upstream @std/testing reads Deno.version.deno, which Ende " +
        "removed; fixed once std is published under @ende",
    }),
  ),
  ...[
    "stable",
    "out",
    "space_in_tmp",
    "specific_stable",
  ].map((name) => ({
    name: `specs::upgrade::${name}`,
    reason: "needs real releases at dl.ende.sh",
  })),
];

// The test crates use file_test_runner, which only supports a single
// positional substring filter (no libtest `--skip`). So instead of excluding
// the known failures up front, run the whole suite and then read the JSON
// report the harness writes on CI (target/test_results_<crate>.json): pass if
// every failed test is in `knownCiFailures`, fail otherwise (including when
// the report is missing or lists no failures, e.g. a build error or crash).
function runTestsToleratingKnownFailures(command: string, report: string) {
  const known = JSON.stringify(
    Object.fromEntries(knownCiFailures.map((f) => [f.name, f.reason])),
  );
  if (known.includes("'")) {
    throw new Error("knownCiFailures must not contain single quotes");
  }
  return [
    `report="${report}"`,
    // the target dir is cached, so never read a report from an earlier run
    'rm -f "$report"',
    "status=0",
    `${command} || status=$?`,
    'if [ "$status" -eq 0 ]; then exit 0; fi',
    'if [ ! -f "$report" ]; then',
    '  echo "::error::tests exited with $status and wrote no $report"',
    '  exit "$status"',
    "fi",
    `known='${known}'`,
    `failed=$(jq -r '.tests[] | select(.failed) | .name' "$report")`,
    `unexpected=$(jq -r --argjson known "$known" '.tests[] | select(.failed) | .name | select($known[.] == null)' "$report")`,
    'if [ -z "$failed" ] || [ -n "$unexpected" ]; then',
    '  echo "::error::tests exited with $status; failures not in knownCiFailures (.github/workflows/ci.ts):"',
    '  echo "${unexpected:-<none listed in $report>}"',
    '  exit "$status"',
    "fi",
    `jq -r --argjson known "$known" '.tests[] | select(.failed) | "::warning::tolerated known failure \\(.name): \\($known[.name])"' "$report"`,
  ].join("\n");
}

const ubuntuX86Runner = "ubuntu-24.04";
const ubuntuARMRunner = "ubuntu-24.04-arm";
const windowsX86Runner = "windows-2022";
const windowsArmRunner = "windows-11-arm";
const macosX86Runner = "macos-15-intel";
const macosArmRunner = "macos-15";

// shared conditions
const isMainBranch = conditions.isBranch(primaryBranch);
const isTag = conditions.isTag();
const isNotTag = isTag.not();
const isMainOrTag = isMainBranch.or(isTag);
const isPr = conditions.isPr();
const isSchedule = conditions.isEvent("schedule");
const isScheduleOrDispatch = isSchedule.or(
  conditions.isEvent("workflow_dispatch"),
);
const hasCiFullLabel = conditions.hasPrLabel("ci-full");
const hasCiBenchLabel = conditions.hasPrLabel("ci-bench");

const Runners = {
  linuxX86: {
    os: "linux",
    arch: "x86_64",
    runner: ubuntuX86Runner,
  },
  linuxArm: {
    os: "linux",
    arch: "aarch64",
    runner: ubuntuARMRunner,
  },
  macosX86: {
    os: "macos",
    arch: "x86_64",
    runner: macosX86Runner,
  },
  macosArm: {
    os: "macos",
    arch: "aarch64",
    runner: macosArmRunner,
  },
  windowsX86: {
    os: "windows",
    arch: "x86_64",
    runner: windowsX86Runner,
  },
  windowsArm: {
    os: "windows",
    arch: "aarch64",
    runner: windowsArmRunner,
  },
} as const;

const endeCorePackageDirs = [
  "libs/core_testing",
  "libs/core",
  "libs/core/examples/snapshot",
  "libs/ecore",
  "libs/ops",
  "libs/ops/compile_test_runner",
  "libs/serde_v8",
];

// discover test crates first so we know which workspace members are test packages
const { testCrates, testPackageMembers } = resolveTestCrateTests();
// discover workspace members for the libs test job, split by type
const { binCrates, libCrates } = resolveWorkspaceCrates(
  testPackageMembers,
);

function handleBuildItems(items: {
  skip_pr?: Condition | true;
  skip?: Condition | boolean;
  os: "linux" | "macos" | "windows";
  arch: "x86_64" | "aarch64";
  runner: string | ExpressionValue;
  profile: string;
  use_sysroot?: boolean;
  testRunner?: string | ExpressionValue;
  wpt?: Condition | boolean;
}[]) {
  return items.map(({ skip_pr, ...rest }) => {
    const defaultValues = {
      skip: false,
      "use_sysroot": false,
      wpt: false,
    };
    if (skip_pr == null) {
      return {
        ...defaultValues,
        ...rest,
        save_cache: true,
      };
    } else {
      // on PRs without the ci-full label, use a free runner and skip the job
      const shouldSkip = hasCiFullLabel.not().and(isPr).and(skip_pr);
      return {
        ...defaultValues,
        ...rest,
        testRunner: shouldSkip.then(ubuntuX86Runner).else(
          rest.testRunner ?? rest.runner,
        ),
        runner: shouldSkip.then(ubuntuX86Runner).else(rest.runner),
        skip: shouldSkip,
        // do not save the cache on main if it won't be used by prs most of the time
        save_cache: skip_pr !== true,
      };
    }
  });
}

// shared steps
const cloneRepoStep = step({
  name: "Configure git",
  run: [
    "git config --global core.symlinks true",
    "git config --global fetch.parallel 32",
  ],
}, {
  name: "Clone repository",
  uses: "actions/checkout@v6",
  with: {
    // Use depth > 1, because sometimes we need to rebuild main and if
    // other commits have landed it will become impossible to rebuild if
    // the checkout is too shallow.
    "fetch-depth": 5,
    submodules: false,
  },
});

function createRestoreAndSaveCacheSteps(m: {
  name: string;
  cacheKeyPrefix: string;
  path: string[];
}) {
  // this must match for save and restore (https://github.com/actions/cache/issues/1444)
  const path = m.path.join("\n");
  const restoreCacheStep = step({
    name: `Restore cache ${m.name}`,
    uses: "actions/cache/restore@v5",
    with: {
      path,
      key: "never_saved",
      "restore-keys": `${m.cacheKeyPrefix}-`,
    },
  });
  const saveCacheStep = step({
    name: `Cache ${m.name}`,
    uses: "actions/cache/save@v5",
    with: {
      path,
      // We force saving a new cache on every main run so that PRs can
      // always be up to date with the freshest information. We do this
      // unconditionally because we don't want caches that only need updating
      // occassionally (like the cargo home cache) to be lost over time as
      // other caches that need to be updated frequently (like the cargo build
      // cache) get populated and purge old caches. The run id keeps the key
      // unique when a scheduled or manual run builds a sha that a push run
      // already cached (otherwise the save is rejected as a duplicate key).
      key: `${m.cacheKeyPrefix}-\${{ github.sha }}-\${{ github.run_id }}`,
    },
  });
  return { restoreCacheStep, saveCacheStep };
}

function createCargoCacheHomeStep(m: {
  os: ExpressionValue;
  arch: ExpressionValue;
  cachePrefix: string;
}) {
  const steps = createRestoreAndSaveCacheSteps({
    name: "cargo home",
    path: cargoHomeCachePaths,
    cacheKeyPrefix: cargoHomeCacheKeyPrefix(m.os, m.arch, m.cachePrefix),
  });

  return {
    restoreCacheStep: steps.restoreCacheStep.if(isNotTag),
    saveCacheStep: steps.saveCacheStep.if(isMainBranch.and(isNotTag)),
  };
}

// factory for cache steps parameterized by os/arch/profile/job
// works with both defineExprObj (inline values) and defineMatrix (matrix expressions)
//
// The target/ cache is multi-GB, so only a few jobs save one (`saveTarget`):
// the build jobs and the linux lint job (clippy's check-mode output shares
// little with a build). Every other job restores another job's cache
// (`targetCachePrefix`) and never saves its own, which keeps the number of
// target/ caches small enough for the repo's cache quota. All jobs restore on
// `primary` too, so pushes there build incrementally; to stop stale artifacts
// piling up across incremental builds, the saving jobs build cold on the
// weekly schedule and save a fresh cache. Likewise only the build jobs save the
// cargo home cache (`saveCargoHome`); every job restores the build job's one.
function createCacheSteps(m: {
  os: ExpressionValue;
  arch: ExpressionValue;
  profile: ExpressionValue;
  cachePrefix: string;
  // the job whose target/ cache to restore (defaults to `cachePrefix`)
  targetCachePrefix?: string;
  // save target/ under `cachePrefix` (on `primary` only)
  saveTarget?: true | Condition;
  saveCargoHome?: true;
}) {
  const cargoHomeCacheSteps = createCargoCacheHomeStep({
    ...m,
    cachePrefix: "build-main",
  });
  const buildCacheSteps = (cachePrefix: string) =>
    createRestoreAndSaveCacheSteps({
      name: "build output",
      path: [
        "./target",
        "!./target/*/gn_out",
        "!./target/*/gn_root",
        "!./target/*/*.zip",
        "!./target/*/*.tar.gz",
      ],
      cacheKeyPrefix:
        `${cacheVersion}-cargo-target-${m.os}-${m.arch}-${m.profile}-${cachePrefix}`,
    });
  const restoreBuildCacheStep =
    buildCacheSteps(m.targetCachePrefix ?? m.cachePrefix).restoreCacheStep;
  const saveSteps = [
    ...(m.saveCargoHome ? [cargoHomeCacheSteps.saveCacheStep] : []),
    ...(m.saveTarget == null ? [] : [
      buildCacheSteps(m.cachePrefix).saveCacheStep.if(
        isMainBranch.and(isNotTag).and(m.saveTarget),
      ),
    ]),
  ];
  const mtimeCacheAndRestoreStep = step({
    name: "Apply and update mtime cache",
    uses: "./.github/mtime_cache",
    with: {
      "cache-path": "./target",
    },
  });
  return {
    restoreCacheStep: step(
      cargoHomeCacheSteps.restoreCacheStep,
      restoreBuildCacheStep.if(
        // jobs that save build cold on the schedule (see above)
        m.saveTarget == null ? isNotTag : isNotTag.and(isSchedule.not()),
      ),
      // this should always be done when saving OR restoring
      mtimeCacheAndRestoreStep,
    ),
    // undefined for jobs that only restore
    saveCacheStep: saveSteps.length > 0 ? step(...saveSteps) : undefined,
  };
}
const installWasmStep = step({
  name: "Install wasm target",
  run: "rustup target add wasm32-unknown-unknown",
});

// === pre_build job ===
// The pre_build step is used to skip running the CI on draft PRs and to not even
// start the build job. This can be overridden by adding [ci] to the commit title

const preBuildCheckStep = step({
  id: "check",
  if: conditions.hasPrLabel("ci-draft").not(),
  run: [
    "GIT_MESSAGE=$(git log --format=%s -n 1 ${{github.event.after}})",
    "echo Commit message: $GIT_MESSAGE",
    "echo $GIT_MESSAGE | grep '\\[ci\\]' || (echo 'Exiting due to draft PR. Commit with [ci] to bypass or add the ci-draft label.' ; echo 'skip_build=true' >> $GITHUB_OUTPUT)",
  ],
  outputs: ["skip_build"] as const,
});

const endeCoreChangesCheckStep = step({
  id: "ende_core_changes",
  run: [
    // Fetch the base SHA so it's available even in shallow clones
    `git fetch --depth=1 origin \${{ github.event.pull_request.base.sha }}`,
    `ende run -A tools/check_ende_core_changes.js \${{ github.event.pull_request.base.sha }}`,
  ],
  outputs: ["skip_ende_core_test"] as const,
});

// Detects changes that only touch the `doc/` directory (docs_only) or only
// re-pin CI's Ende in tools/ende_version.lock (lock_only, the PR post_publish
// opens after a release). Such changes run the `lint` job alone (markdown is
// still formatted/linted, and lint runs the pinned Ende) and skip the build,
// test, bench, ende_core and Windows test jobs. A PR compares with its base,
// which the ende_core changes step above already fetched. A push to `primary`
// compares with the commit it replaced (`github.event.before`); a force push
// skips this step, and a `before` that can't be fetched or read makes the
// script answer false, so both run the full CI.
const isPushToPrimary = conditions.isEvent("push").and(isMainBranch);
const pushBeforeSha = "${{ github.event.before }}";
const skippableChangesCheckStep = step({
  id: "skippable_changes",
  if: isPr.or(
    isPushToPrimary.and(expr("github.event.forced").notEquals(true)),
  ),
  run: [
    `if [ "\${{ github.event_name }}" = push ]; then`,
    `  git fetch --depth=1 origin ${pushBeforeSha} || echo "Could not fetch ${pushBeforeSha}"`,
    `  base=${pushBeforeSha}`,
    "else",
    "  base=${{ github.event.pull_request.base.sha }}",
    "fi",
    'ende run -A tools/check_skippable_changes.js "$base"',
  ],
  outputs: ["docs_only", "lock_only"] as const,
});

const preBuildJob = job("pre_build", {
  name: "pre-build",
  runsOn: "ubuntu-latest",
  steps: step(
    step.if(isPr.or(isPushToPrimary))(cloneRepoStep, installEndeStep),
    step.if(isPr)(
      step.if(conditions.isDraftPr())(preBuildCheckStep),
      endeCoreChangesCheckStep,
    ),
    skippableChangesCheckStep,
  ),
  outputs: {
    skip_build: preBuildCheckStep.outputs.skip_build,
    skip_ende_core_test: endeCoreChangesCheckStep.outputs.skip_ende_core_test,
    docs_only: skippableChangesCheckStep.outputs.docs_only,
    lock_only: skippableChangesCheckStep.outputs.lock_only,
  },
});

// Jobs that compile or test code should not run when a change only edits
// docs or only re-pins CI's Ende.
const notDocsOrLockOnly = preBuildJob.outputs.docs_only.notEquals("true")
  .and(preBuildJob.outputs.lock_only.notEquals("true"));

// === build job ===

const allBuildItems = handleBuildItems([{
  ...Runners.macosX86,
  profile: "debug",
}, {
  ...Runners.macosX86,
  profile: "release",
  skip_pr: true,
}, {
  ...Runners.macosArm,
  profile: "debug",
}, {
  ...Runners.macosArm,
  profile: "release",
  skip_pr: true,
}, {
  ...Runners.windowsX86,
  profile: "debug",
}, {
  ...Runners.windowsX86,
  profile: "release",
  skip_pr: true,
}, {
  ...Runners.windowsArm,
  profile: "debug",
}, {
  ...Runners.windowsArm,
  profile: "release",
  skip_pr: true,
}, {
  ...Runners.linuxX86,
  profile: "release",
  use_sysroot: true,
  // Because CI is so slow on for OSX and Windows, we
  // currently run the Web Platform tests only on Linux.
  wpt: isNotTag,
}, {
  ...Runners.linuxX86,
  profile: "debug",
  use_sysroot: true,
  // (Ende only.) Lean CI runs the WebCryptoAPI WPT subset here, since it
  // drops the release build that runs the full suite.
  wpt: !fullMatrix && isNotTag,
}, {
  ...Runners.linuxArm,
  profile: "debug",
}, {
  ...Runners.linuxArm,
  profile: "release",
  use_sysroot: true,
  skip_pr: true,
}]);
// (Ende only.) The WPT tests the debug WPT job runs: everything with the full
// matrix, only WebCryptoAPI in lean CI.
const wptDebugFilter = fullMatrix ? "--all" : "-- WebCryptoAPI";

// Lean CI keeps only the debug builds for linux-x86_64 and macos-aarch64.
const buildItems = fullMatrix
  ? allBuildItems
  : allBuildItems.filter((item) =>
    item.profile === "debug" &&
    ((item.os === "linux" && item.arch === "x86_64") ||
      (item.os === "macos" && item.arch === "aarch64"))
  );

const buildJobs = buildItems.map((rawBuildItem) => {
  const buildItem = defineExprObj(rawBuildItem);
  // Linux release artifacts use frame pointers for stack walking, so their
  // DWARF unwind tables can be removed during packaging. Rebuild std to keep
  // the frame-pointer chain intact through Rust code.
  const usesFramePointerPanicTrace = rawBuildItem.profile === "release" &&
    rawBuildItem.os === "linux";
  const buildStdArgs = usesFramePointerPanicTrace
    ? " -Zbuild-std=core,alloc,std,proc_macro,panic_abort"
    : "";
  const panicTraceFeatures = usesFramePointerPanicTrace
    ? "ende/panic-trace-frame-pointer"
    : "ende/panic-trace";
  const usesStartupOrder = rawBuildItem.profile === "release" &&
    ((rawBuildItem.os === "linux" &&
      (rawBuildItem.arch === "x86_64" || rawBuildItem.arch === "aarch64")) ||
      (rawBuildItem.os === "macos" && rawBuildItem.arch === "aarch64"));
  const startupOrderTarget = rawBuildItem.os === "macos"
    ? "aarch64-apple-darwin"
    : `${rawBuildItem.arch}-unknown-linux-gnu`;
  const startupOrderPath =
    `target/release/startup-order-${startupOrderTarget}.order`;
  // The startup-order two-pass build (trace startup workloads, relink with the
  // generated order, then verify) adds several minutes to the release build,
  // most visibly to `release linux-x86_64` which is the only release build that
  // runs on PRs. The ordered binary is only shipped/benchmarked from main and
  // release tags, so restrict the extra passes to those; PRs (and anyone
  // iterating on the ordering tooling) can opt back in with the `ci-full` label.
  const runStartupOrder = isMainOrTag.or(hasCiFullLabel);
  const isLinux = buildItem.os.equals("linux");
  const isWindows = buildItem.os.equals("windows");
  const isMacos = buildItem.os.equals("macos");
  const profileName = `${buildItem.profile}-${buildItem.os}-${buildItem.arch}`;
  const jobIdForJob = (name: string) => `${name}-${profileName}`;
  const jobNameForJob = (name: string) =>
    `${name} ${buildItem.profile} ${buildItem.os}-${buildItem.arch}`;
  const createBinaryArtifact = (name: string) => {
    const directory = `target/${buildItem.profile}`;
    const exeExt = rawBuildItem.os === "windows" ? ".exe" : "";
    const fileName = `${name}${exeExt}`;
    const artifact = defineArtifact(
      `${profileName}-${name.replaceAll("_", "-")}`,
      {
        // gagen defaults to v6, whose download-artifact runs on Node 20.
        version: "v7",
        retentionDays: 3,
      },
    );
    const filePath = `${directory}/${fileName}`;
    return {
      upload() {
        return artifact.upload({
          path: filePath,
        });
      },
      download() {
        return step(
          artifact.download({
            dirPath: directory,
          }),
          step({
            name: `Set ${filePath} permissions`,
            if: isWindows.not(),
            run: `chmod +x ${filePath}`,
          }),
        );
      },
    };
  };

  const endeArtifact = createBinaryArtifact("ende");
  const endertArtifact = createBinaryArtifact("endert");
  const testServerArtifact = createBinaryArtifact("test_server");
  const env = {
    CARGO_TERM_COLOR: "always",
    RUST_BACKTRACE: "full",
    // disable anyhow's library backtrace
    RUST_LIB_BACKTRACE: 0,
  };
  const defaults = {
    run: {
      // GH actions does not fail fast by default on
      // Windows, so we set bash as the default shell
      shell: "bash",
    },
  };

  const {
    installPythonStep,
    installLldStep,
  } = getOsSpecificSteps({
    isWindows,
    isMacos,
    isAarch64: buildItem.arch.equals("aarch64"),
  });
  const isRelease = buildItem.profile.equals("release");
  const isDebug = buildItem.profile.equals("debug");
  const sysRootStep = step({
    if: buildItem.use_sysroot,
    ...sysRootConfig,
  });
  // Lean CI only builds (and so tests) macOS weekly and on manual dispatch.
  // The dependent test jobs are skipped with it, which ci-status accepts.
  const runOnThisEvent = !fullMatrix && rawBuildItem.os === "macos"
    ? isScheduleOrDispatch
    : true;
  // The rest of CI only exercises the default v8 backend. Make sure the
  // experimental QuickJS backend (the ende_v8 facade over the v8x crate)
  // keeps compiling for the ende + endert binaries so `ende compile`
  // and the desktop runtime don't silently regress (notably the
  // mutually-exclusive v8/quickjs feature guard). A `check` is enough to
  // catch feature/build-script breakage and does not clobber the v8
  // binary the build job produces. Lean CI runs it off the build job's
  // critical path (and out of its cache): in build-libs on linux-x86_64 and
  // in test-libs on macos-aarch64.
  const quickJsCheckStep = step({
    name: "Check QuickJS backend (ende + endert)",
    if: isDebug.and(
      isLinux.and(buildItem.arch.equals("x86_64")).or(
        isMacos.and(buildItem.arch.equals("aarch64")),
      ),
    ),
    run:
      `cargo check --locked -p ende -p endert --no-default-features --features quickjs`,
    env: { CARGO_PROFILE_DEV_DEBUG: 0 },
  });
  const buildJob = job(
    jobIdForJob("build"),
    {
      name: jobNameForJob("build"),
      needs: [preBuildJob],
      if: preBuildJob.outputs.skip_build.notEquals("true").and(
        notDocsOrLockOnly,
      )
        .and(runOnThisEvent),
      runsOn: buildItem.runner,
      timeoutMinutes: 240,
      defaults,
      env,
      steps: (() => {
        const {
          restoreCacheStep,
          saveCacheStep,
        } = createCacheSteps({
          ...buildItem,
          cachePrefix: "build-main",
          saveTarget: true,
          saveCargoHome: true,
        });
        const packagesToBuild = ["ende", "endert", "test_server"]
          .map((name) => `-p ${name}`).join(" ");
        const binsToBuild = ["ende", "endert", "test_server"]
          .map((name) => `--bin ${name}`).join(" ");
        const cargoBuildReleaseCommand =
          `cargo build${buildStdArgs} --release --locked ${packagesToBuild} ${binsToBuild} --features=${panicTraceFeatures}`;
        const cargoBuildReleaseStep = step
          .if(
            isRelease.and(buildItem.use_sysroot),
          )
          .dependsOn(
            installLldStep,
            installMinifierDenoStep,
            restoreCacheStep,
            installRustStep,
            sysRootStep,
          )(
            ...(usesFramePointerPanicTrace
              ? [{
                name: "Configure frame-pointer panic traces",
                run: [
                  // `build-std` is unstable, but keeping Ende's pinned stable
                  // compiler plus this narrow opt-in is preferable to moving
                  // release builds to a separate nightly toolchain.
                  'echo "RUSTC_BOOTSTRAP=1" >> "$GITHUB_ENV"',
                  // `RUSTFLAGS` is a multi-line value, but cargo splits it on
                  // spaces only (trimming each piece), so a newline is not a
                  // separator. Append on the same line as the tail of the
                  // existing value, otherwise the added flags fuse into one
                  // bogus token.
                  "{",
                  '  echo "RUSTFLAGS<<__ENDE_RUSTFLAGS"',
                  '  echo "$RUSTFLAGS -C force-frame-pointers=yes -C force-unwind-tables=no -C link-arg=-Wl,--no-eh-frame-hdr"',
                  '  echo "__ENDE_RUSTFLAGS"',
                  '} >> "$GITHUB_ENV"',
                ],
              }]
              : []),
            {
              name: "Build release",
              env: {
                ENDE_SNAPSHOT_MINIFY_SOURCES: "1",
              },
              run: [
                // output fs space before and after building
                "df -h",
                cargoBuildReleaseCommand,
                // Build the desktop runtime shared library (libendert cdylib) for
                // laufey-based desktop apps. It is a separate invocation, but
                // still needs the frame-pointer standard library before its
                // unwind sections can be removed during packaging.
                `cargo build${buildStdArgs} --release --locked -p endert_desktop`,
                "df -h",
              ],
            },
            ...(usesStartupOrder
              ? [{
                name: "Trace startup order",
                if: runStartupOrder,
                run: rawBuildItem.os === "macos"
                  ? [
                    "cp -p target/release/ende target/release/ende-before-startup-order",
                    "target/release/ende run -A tools/startup_order/generate_macos_function_orderfile.ts \\",
                    "  --binary $GITHUB_WORKSPACE/target/release/ende-before-startup-order \\",
                    `  --output $GITHUB_WORKSPACE/${startupOrderPath} \\`,
                    "  --repeats 3 \\",
                    "  --workload-profile run-first",
                  ]
                  : [
                    "cp -p target/release/ende target/release/ende-before-startup-order",
                    "target/release/ende run -A tools/startup_order/generate_linux_function_orderfile.ts \\",
                    "  --binary $GITHUB_WORKSPACE/target/release/ende-before-startup-order \\",
                    `  --output $GITHUB_WORKSPACE/${startupOrderPath} \\`,
                    "  --repeats 3 \\",
                    "  --workload-profile run-first",
                  ],
                env: { NO_COLOR: 1 },
              }, {
                name: "Relink release ende with startup order",
                if: runStartupOrder,
                run: cargoBuildReleaseCommand,
                env: {
                  ENDE_SNAPSHOT_MINIFY_SOURCES: "1",
                  ENDE_USE_STARTUP_ORDER: "1",
                  ENDE_STARTUP_ORDER_FILE:
                    `\${{ github.workspace }}/${startupOrderPath}`,
                },
              }, {
                name: "Verify startup order",
                if: runStartupOrder,
                run: [
                  "target/release/ende run -A tools/startup_order/verify_orderfile.ts \\",
                  "  --baseline-binary target/release/ende-before-startup-order \\",
                  "  --binary target/release/ende \\",
                  `  --order ${startupOrderPath} \\`,
                  `  --output ${startupOrderPath}.verify.json`,
                ],
                env: { NO_COLOR: 1 },
              }, {
                name: "Upload startup order",
                uses: "actions/upload-artifact@v6",
                if: runStartupOrder.and(conditions.status.always()),
                with: {
                  name: `startup-order-${profileName}`,
                  path: [
                    startupOrderPath,
                    `${startupOrderPath}.json`,
                    ...(rawBuildItem.os === "linux"
                      ? [`${startupOrderPath}.starts.json`]
                      : []),
                    `${startupOrderPath}.verify.json`,
                  ].join("\n"),
                  "retention-days": 7,
                  "if-no-files-found": "warn",
                },
              }]
              : []),
            {
              name: "Check release snapshot flags",
              if: isLinux,
              run: [
                "if strings target/release/ende | grep -F -- '--no-lazy --no-lazy-eval --no-lazy-streaming'; then",
                '  echo "release ende binary contains eager snapshot flags"',
                "  exit 1",
                "fi",
              ],
            },
            {
              name: "Generate symcache",
              run: [
                "target/release/ende -A tools/release/create_symcache.ts ./ende.symcache",
                "du -h ende.symcache",
                "du -h target/release/ende",
              ],
              env: { NO_COLOR: 1 },
            },
            {
              name: "Build product size info",
              if: isMainOrTag,
              run: [
                `du -hd1 "./target/${buildItem.profile}"`,
                `du -ha  "./target/${buildItem.profile}/ende"`,
                `du -ha  "./target/${buildItem.profile}/endert"`,
              ],
            },
          );
        const cargoBuildStep = step
          .dependsOn(
            installLldStep,
            restoreCacheStep,
            installRustStep,
            sysRootStep,
          )(
            {
              name: "Build debug",
              if: isDebug,
              run:
                `cargo build --locked ${packagesToBuild} ${binsToBuild} --features=ende/panic-trace`,
              env: { CARGO_PROFILE_DEV_DEBUG: 0 },
            },
            // lean CI runs this in build-libs / test-libs instead
            ...(fullMatrix ? [quickJsCheckStep] : []),
            cargoBuildReleaseStep,
            {
              // Run a minimal check to ensure that binary is not corrupted, regardless
              // of our build mode
              name: "Check ende binary",
              run:
                `target/${buildItem.profile}/ende eval "console.log(1+2)" | grep 3`,
              env: { NO_COLOR: 1 },
            },
            {
              // Verify that the binary actually works in the Ubuntu-16.04 sysroot.
              name: "Check ende binary (in sysroot)",
              if: buildItem.use_sysroot,
              run:
                `sudo chroot /sysroot "$(pwd)/target/${buildItem.profile}/ende" --version`,
            },
            endeArtifact.upload(),
            endertArtifact.upload(),
            testServerArtifact.upload(),
          );

        return step.if(buildItem.skip.not())(
          cloneRepoStep,
          cloneStdSubmoduleStep,
          {
            name: "Remove macOS cURL --ipv4 flag",
            run: [
              // cURL's --ipv4 flag is busted for now
              "curl --version",
              "which curl",
              "cat /etc/hosts",
              "rm ~/.curlrc || true",
            ],
            if: buildItem.os.equals("macos"),
          },
          step({
            name: "Log versions",
            run: [
              "echo '*** Python'",
              "command -v python && python --version || echo 'No python found or bad executable'",
              "echo '*** Rust'",
              "command -v rustc && rustc --version || echo 'No rustc found or bad executable'",
              "echo '*** Cargo'",
              "command -v cargo && cargo --version || echo 'No cargo found or bad executable'",
              "echo '*** Ende'",
              "command -v ende && ende --version || echo 'No ende found or bad executable'",
              "echo '*** Installed packages'",
              "command -v dpkg && dpkg -l || echo 'No dpkg found or bad executable'",
            ],
          }).comesAfter(
            installEndeStep,
            installPythonStep,
            installRustStep,
          ),
          cargoBuildStep,
          saveCacheStep!.if(buildItem.save_cache),
        );
      })(),
    },
  );

  const additionalJobs = [];

  {
    const shardedCrates = new Map([
      ["specs", 2],
      ["integration", 2],
    ]);
    const testMatrix = defineMatrix({
      include: testCrates.flatMap((tc) => {
        const total = shardedCrates.get(tc.name) ?? 1;
        return Array.from({ length: total }, (_, i) => ({
          test_crate: tc.name,
          test_package: tc.package,
          // make these strings so index isn't falsy when 0
          shard_index: i.toString(),
          shard_total: total.toString(),
          shard_label: total > 1 ? `(${i + 1}/${total}) ` : "",
        }));
      }),
    });
    const testCrateNameExpr = testMatrix.test_crate;
    const { restoreCacheStep } = createCacheSteps({
      ...buildItem,
      cachePrefix: `test-${testCrateNameExpr}`,
      targetCachePrefix: "build-main",
    });
    // Lean CI shards on every event. With the full matrix, shard_index > 0
    // jobs only run on PRs (main runs unsharded in shard 0). Each shard's
    // harness writes a report covering only its own tests, so the
    // knownCiFailures check works per shard.
    const isSharded = fullMatrix ? isPr : true;
    const isShardZero = testMatrix.shard_index.equals(0);
    const shouldRunShard = isShardZero.or(isSharded);
    const shardEnv = fullMatrix
      ? {
        CI_SHARD_INDEX: isPr.then(testMatrix.shard_index).else(""),
        CI_SHARD_TOTAL: isPr.then(testMatrix.shard_total).else(""),
      }
      : {
        CI_SHARD_INDEX: testMatrix.shard_index,
        CI_SHARD_TOTAL: testMatrix.shard_total,
      };
    // Some test shards can finish close to the default 30m job timeout
    // and get cancelled during harness shutdown.
    const timeoutMinutes = ((rawBuildItem.profile === "debug" &&
        ((rawBuildItem.os === "windows" &&
          rawBuildItem.arch === "aarch64") ||
          (rawBuildItem.os === "macos" &&
            rawBuildItem.arch === "x86_64"))) ||
        (rawBuildItem.os === "linux" &&
          rawBuildItem.arch === "x86_64"))
      ? 60
      : 30;
    additionalJobs.push(job(
      jobIdForJob("test"),
      {
        name:
          `test ${testMatrix.test_crate} ${testMatrix.shard_label}${buildItem.profile} ${buildItem.os}-${buildItem.arch}`,
        needs: [buildJob],
        runsOn: buildItem.testRunner ?? buildItem.runner,
        timeoutMinutes,
        defaults,
        env,
        strategy: {
          matrix: testMatrix,
          failFast: false,
        },
        steps: step.if(isNotTag.and(buildItem.skip.not()).and(shouldRunShard))(
          cloneRepoStep,
          cloneStdSubmoduleStep,
          restoreCacheStep,
          installRustStep,
          installLldStep,
          sysRootStep,
          {
            // Runs the tsc7 specs and watch test, which skip without
            // ENDE_TEST_TSC7_BIN. Same download and checks as release builds.
            // After sysRootStep, which overwrites $GITHUB_ENV.
            name: "Fetch TypeScript 7 compiler",
            if: isLinux.and(buildItem.arch.equals("x86_64")).and(
              testCrateNameExpr.equals("specs")
                .or(testCrateNameExpr.equals("integration")),
            ),
            run: [
              'dir="$(./tools/release/fetch_tsc7.sh x86_64-unknown-linux-gnu "$RUNNER_TEMP/tsc7")"',
              'echo "ENDE_TEST_TSC7_BIN=$dir/tsc" >> "$GITHUB_ENV"',
            ],
          },
          endeArtifact.download(),
          endertArtifact.download().if(
            testCrateNameExpr.equals("integration")
              .or(testCrateNameExpr.equals("specs")),
          ),
          testServerArtifact.download().if(
            testCrateNameExpr.equals("integration")
              .or(testCrateNameExpr.equals("specs"))
              .or(testCrateNameExpr.equals("unit")),
          ),
          {
            name: "Set up playwright cache",
            uses: "actions/cache@v5",
            with: {
              path: "./.ms-playwright",
              key: "playwright-${{ runner.os }}-${{ runner.arch }}",
            },
          },
          {
            if: buildItem.os.equals("linux").and(
              buildItem.arch.equals("aarch64"),
            ),
            name: "Load 'vsock_loopback; kernel module",
            run: "sudo modprobe vsock_loopback",
          },
          {
            name: "Build ffi (debug)",
            if: isDebug.and(testCrateNameExpr.equals("specs")),
            run: "cargo build -p test_ffi",
            // match the build and test steps so the restored cache is reused
            env: { CARGO_PROFILE_DEV_DEBUG: 0 },
          },
          {
            name: "Build ffi (release)",
            if: isRelease.and(testCrateNameExpr.equals("specs")),
            run: "cargo build --release -p test_ffi",
          },
          {
            name: "Test (debug)",
            if: isDebug,
            run: runTestsToleratingKnownFailures(
              `cargo test -p ${testMatrix.test_package} --test ${testMatrix.test_crate}`,
              `target/test_results_${testMatrix.test_crate}.json`,
            ),
            env: {
              CARGO_PROFILE_DEV_DEBUG: 0,
              ...shardEnv,
            },
          },
          {
            name: "Test (release)",
            if: isRelease.and(buildItem.use_sysroot),
            run: runTestsToleratingKnownFailures(
              `cargo test -p ${testMatrix.test_package} --test ${testMatrix.test_crate} --release`,
              `target/test_results_${testMatrix.test_crate}.json`,
            ),
            env: shardEnv,
          },
          {
            name: "Ensure no git changes",
            if: isPr,
            run: [
              'if [[ -n "$(git status --porcelain)" ]]; then',
              'echo "❌ Git working directory is dirty. Ensure `cargo test` is not modifying git tracked files."',
              'echo ""',
              'echo "📋 Status:"',
              "git status",
              'echo ""',
              "exit 1",
              "fi",
            ],
          },
          {
            name: "Upload test results",
            uses: "actions/upload-artifact@v6",
            if: conditions.status.always().and(isNotTag),
            with: {
              name:
                `test-results-${buildItem.os}-${buildItem.arch}-${buildItem.profile}-${testMatrix.test_crate}${
                  testMatrix.shard_total.greaterThan(1).then(
                    literal("-shard-").concat(testMatrix.shard_index),
                  ).else("")
                }.json`,
              path: `target/test_results_${testMatrix.test_crate}.json`,
            },
          },
        ),
      },
    ));
  }

  const libsCondition = isDebug.and(
    // aarc64 runner seems faster than x86
    isLinux.and(buildItem.arch.equals("aarch64"))
      .or(isMacos.and(buildItem.arch.equals("aarch64")))
      .or(isWindows.and(buildItem.arch.equals("x86_64"))),
  );
  if (libsCondition.isPossiblyTrue()) {
    const { restoreCacheStep } = createCacheSteps({
      ...buildItem,
      cachePrefix: "test-libs",
      targetCachePrefix: "build-main",
    });
    additionalJobs.push(job(jobIdForJob("test-libs"), {
      name: jobNameForJob("test libs"),
      needs: [buildJob],
      runsOn: buildItem.testRunner ?? buildItem.runner,
      timeoutMinutes: 30,
      steps: step.if(isNotTag.and(buildItem.skip.not()))(
        cloneRepoStep,
        restoreCacheStep,
        installRustStep,
        installLldStep,
        sysRootStep,
        endeArtifact.download(),
        testServerArtifact.download(),
        ...(fullMatrix ? [] : [quickJsCheckStep]),
        {
          name: "Test libs",
          run: `cargo test --locked --lib ${
            [...binCrates, ...libCrates].map((p) => `-p ${p}`).join(" ")
          }`,
          env: { CARGO_PROFILE_DEV_DEBUG: 0 },
        },
      ),
    }));
  }
  if (
    isDebug.and(isLinux).and(buildItem.arch.equals("x86_64")).isPossiblyTrue()
  ) {
    const { restoreCacheStep } = createCacheSteps({
      ...buildItem,
      cachePrefix: "build-libs",
      // Like lint, this job runs `cargo check` without the sysroot RUSTFLAGS,
      // so the linux lint cache is the closest match (the build cache is not).
      targetCachePrefix: "lint",
    });
    additionalJobs.push(job(jobIdForJob("build-libs"), {
      name: jobNameForJob("build libs"),
      needs: [preBuildJob],
      if: preBuildJob.outputs.skip_build.notEquals("true").and(
        notDocsOrLockOnly,
      ),
      runsOn: buildItem.runner,
      timeoutMinutes: 30,
      steps: step.if(isNotTag.and(buildItem.skip.not()))(
        cloneRepoStep,
        installRustStep,
        restoreCacheStep,
        installWasmStep,
        // we want these crates to be Wasm compatible
        {
          name: "Cargo check (ende_resolver)",
          run:
            "cargo check --target wasm32-unknown-unknown -p ende_resolver && cargo check --target wasm32-unknown-unknown -p ende_resolver --features graph && cargo check --target wasm32-unknown-unknown -p ende_resolver --features graph --features deno_ast",
        },
        {
          name: "Cargo check (ende_config)",
          run: [
            "cargo check --no-default-features -p ende_config",
            "cargo check --no-default-features --features workspace -p ende_config",
            "cargo check --no-default-features --features workspace --features sync -p ende_config",
            "cargo check --target wasm32-unknown-unknown --all-features -p ende_config",
            "cargo check -p ende --features=lsp-tracing",
          ],
        },
        ...(fullMatrix ? [] : [quickJsCheckStep]),
      ),
    }));
  }

  if (buildItem.wpt.isPossiblyTrue()) {
    const buildCacheSteps = createRestoreAndSaveCacheSteps({
      name: "wpt and autobahn test run hashes",
      path: [
        "./target/wpt_input_hash",
        "./target/autobahn_input_hash",
      ],
      cacheKeyPrefix:
        `${cacheVersion}-wpt-target-${buildItem.os}-${buildItem.arch}-${buildItem.profile}`,
    });
    additionalJobs.push(job(
      jobIdForJob("wpt"),
      {
        name: jobNameForJob("wpt"),
        needs: [buildJob],
        runsOn: buildItem.testRunner ?? buildItem.runner,
        timeoutMinutes: 30,
        defaults,
        env,
        steps: step.if(isNotTag.and(buildItem.skip.not()))(
          cloneRepoStep,
          cloneStdSubmoduleStep,
          cloneSubmodule("./tests/wpt/suite"),
          buildCacheSteps.restoreCacheStep,
          // Upstream Deno: tests/wpt/wpt.ts hasn't been tried under Ende.
          installDenoStep,
          installPythonStep,
          endeArtifact.download(),
          {
            name: "Configure hosts file for WPT",
            run: "./wpt make-hosts-file | sudo tee -a /etc/hosts",
            workingDirectory: "tests/wpt/suite/",
          },
          {
            name: "Run web platform tests (debug)",
            if: isDebug,
            env: { ENDE_BIN: "./target/debug/ende" },
            run: [
              "deno run -RWNE --allow-run --lock=tools/deno.lock.json --config tests/config/ende.json \\",
              "    ./tests/wpt/wpt.ts setup",
              "deno run -RWNE --allow-run --lock=tools/deno.lock.json --config tests/config/ende.json --unsafely-ignore-certificate-errors \\",
              `    ./tests/wpt/wpt.ts run --quiet --binary="$ENDE_BIN" ${wptDebugFilter}`,
            ],
          },
          {
            name: "Run web platform tests (release)",
            if: isRelease,
            env: {
              ENDE_BIN: "./target/release/ende",
            },
            run: [
              "deno run -RWNE --allow-run --lock=tools/deno.lock.json --config tests/config/ende.json \\",
              "    ./tests/wpt/wpt.ts setup",
              "deno run -RWNE --allow-run --lock=tools/deno.lock.json --config tests/config/ende.json --unsafely-ignore-certificate-errors \\",
              '    ./tests/wpt/wpt.ts run --all --quiet --release --binary="$ENDE_BIN" --json=wpt.json --wptreport=wptreport.json',
            ],
          },
          {
            name: "Autobahn testsuite",
            if: isRelease,
            run:
              "target/release/ende run -A --config tests/config/ende.json ext/websocket/autobahn/fuzzingclient.js",
          },
          buildCacheSteps.saveCacheStep.if(isMainBranch.and(isNotTag)),
        ),
      },
    ));
  }

  return {
    buildJob,
    additionalJobs,
  };
});

// === bench job ===

const benchProfile = defineExprObj(Runners.linuxX86);
const benchCacheSteps = createCargoCacheHomeStep({
  ...benchProfile,
  cachePrefix: "bench",
});
const benchJob = job(
  "bench",
  {
    name: `bench release ${benchProfile.os}-${benchProfile.arch}`,
    needs: [preBuildJob],
    if: preBuildJob.outputs.skip_build.notEquals("true").and(notDocsOrLockOnly),
    runsOn: benchProfile.runner,
    timeoutMinutes: 240,
    defaults: {
      run: {
        // GH actions does not fail fast by default on
        // Windows, so we set bash as the default shell
        shell: "bash",
      },
    },
    steps: step
      .if(
        (hasCiBenchLabel.or(isMainBranch)).and(isNotTag),
      )(
        cloneRepoStep,
        benchCacheSteps.restoreCacheStep,
        installRustStep,
        cloneSubmodule("./tests/bench/testdata/lsp_benchdata"),
        cloneStdSubmoduleStep,
        step(sysRootConfig),
        installEndeStep,
        installMinifierDenoStep,
        {
          name: "Install benchmark tools",
          env: { GITHUB_TOKEN: "${{ secrets.GITHUB_TOKEN }}" },
          run:
            "ende run --allow-write --allow-read --allow-net --allow-env --config=tests/config/ende.json tools/install_prebuilt.js wrk hyperfine",
        },
        // We currently do a full ende build instead of getting this from the build
        // job because the benchmarks inspect the target folder to see the sizes of
        // libraries like v8 and swc as well as the snapshot sizes. Maybe in the future
        // we could optimize this to not need this.
        {
          name: "Build ende",
          env: {
            ENDE_SNAPSHOT_MINIFY_SOURCES: "1",
          },
          run: "cargo build --release -p ende",
        },
        {
          name: "Run benchmarks",
          run: "cargo bench -p bench_tests --bench ende_bench --locked",
        },
        {
          name: "Worker info",
          run: ["cat /proc/cpuinfo", "cat /proc/meminfo"],
        },
        benchCacheSteps.saveCacheStep,
      ),
  },
);

// === lint job ===

const lintMatrix = defineMatrix({
  include: [{
    ...Runners.linuxX86,
    profile: "debug",
    job: "lint",
  }, {
    // Full matrix only. installEndeStep fails on this runner: Ende has no
    // x86_64-apple-darwin release.
    ...Runners.macosX86,
    profile: "debug",
    job: "lint",
  }, {
    ...Runners.windowsX86,
    profile: "debug",
    job: "lint",
  }].filter((item) =>
    // Lean CI builds no Windows, so Windows lint is the only check that
    // compiles Windows-only code before a release.
    fullMatrix || item.os === "linux" || item.os === "windows"
  ),
});

const lintJob = job("lint", {
  name: `lint ${lintMatrix.profile} ${lintMatrix.os}-${lintMatrix.arch}`,
  needs: [preBuildJob],
  if: preBuildJob.outputs.skip_build.notEquals("true"),
  runsOn: lintMatrix.runner,
  // Windows clippy is slow, and in lean CI it has no build cache to start from.
  timeoutMinutes: 60,
  defaults: {
    run: {
      shell: "bash",
    },
  },
  strategy: {
    matrix: lintMatrix,
  },
  steps: (() => {
    const {
      restoreCacheStep,
      saveCacheStep,
    } = createCacheSteps({
      ...lintMatrix,
      cachePrefix: "lint",
      // clippy (check mode, all workspace features, no sysroot RUSTFLAGS)
      // shares little with the build cache, so linux lint keeps its own.
      // Lean CI has no Windows build cache, so Windows lint keeps its own too.
      saveTarget: lintMatrix.os.equals("linux").or(
        lintMatrix.os.equals("windows"),
      ),
    });
    return step(
      cloneRepoStep,
      cloneStdSubmoduleStep,
      restoreCacheStep,
      installRustStep,
      installEndeStep,
      step.if(lintMatrix.os.equals("linux"))(
        {
          name: "test_format.js",
          run:
            "ende run --allow-write --allow-read --allow-run --allow-net ./tools/format.js --check",
        },
        {
          name: "jsdoc_checker.js",
          run:
            "ende run --allow-read --allow-env --allow-sys ./tools/jsdoc_checker.js",
        },
      ),
      {
        name: "lint.js",
        env: { GITHUB_TOKEN: "${{ secrets.GITHUB_TOKEN }}" },
        run:
          "ende run --allow-write --allow-read --allow-run --allow-net --allow-env ./tools/lint.js",
      },
      saveCacheStep!,
    );
  })(),
});

// === windows tests job (lean CI only) ===
// Lean CI builds and tests nothing on Windows, so tests that only run there
// (`cfg(windows)` lib tests, and unit tests that ignore every other OS) would
// never run. This job runs them on pushes to primary and on the weekly and
// manual runs, not on PRs. The full matrix tests Windows in its own build and
// test jobs, so it doesn't add this one.
//
// Crates with `cfg(windows)` lib tests, or Windows code that the listed tests
// exercise there. Add a crate here when it gains a Windows-only test.
const windowsTestLibCrates = [
  "ende", // job_object, path, transpile, net flags (+ desktop's Windows code)
  "endert", // hot updates of desktop apps: paths and file watching
  "endert_desktop", // WebView2 user data folder, dev-run console attach
  "ende_os", // env vars kept from child processes (case-insensitive keys)
  "ende_fs", // Windows file ops, and their race tests (verified.rs)
  "ende_io", // winpipe
  "ende_ffi", // dlopen error formatting
  "ende_runtime", // tty raw mode, fs_events missing-path message
  "ende_permissions", // named pipes, case-insensitive and verbatim paths
  "ende_config", // invalid file name errors
  "ende_resolver", // file URL segments with drive letters
  "eszip", // relative base on another drive
];
// tests/unit files whose Windows-only tests have no other home. Each file runs
// whole, in a step of its own, so every file reports.
const windowsUnitTests = [
  "chmod_test", // read-only attribute set through a checked handle (ende_fs)
  "command_test", // .bat/.cmd argument escaping, raw arguments, env key case
  "copy_file_test", // copy from a checked handle to a checked one (ende_fs)
  "dir_test", // chdir keeps the path as asked for (ende_fs verified chdir)
  "fs_root_test", // Ende.openRoot: device names, drive-letter escapes
  "link_test", // hard links made relative to a checked folder (ende_fs)
  "mkdir_test", // folders made relative to a checked folder (ende_fs)
  "os_test", // case-insensitive env vars in child processes
  "path_from_url_test", // drive-letter file URLs
  "process_test", // kill() pid and signal validation
  "read_dir_test", // readDir listed through a checked handle (ende_fs)
  "read_link_test", // readLink of a checked link handle (ende_fs)
  "real_path_test", // realPath of a checked path (ende_fs)
  "remove_test", // file and folder symlinks removed through a checked handle
  "rename_test", // Windows rename errors
  "serve_test", // unix socket listen rejected
  "signal_test", // unsupported signals, kill() pid validation
  "stat_test", // stat fields that are null on Windows
  "symlink_test", // junctions
  "truncate_test", // truncate through a checked handle (ende_fs)
  "utime_test", // read-only files (ende_fs, denoland/deno#37078)
];
const windowsTestProfile = defineExprObj({
  ...Runners.windowsX86,
  profile: "debug",
});
const windowsTestJob = job("windows-tests", {
  name:
    `windows tests ${windowsTestProfile.profile} ${windowsTestProfile.os}-${windowsTestProfile.arch}`,
  needs: [preBuildJob],
  if: preBuildJob.outputs.skip_build.notEquals("true").and(notDocsOrLockOnly)
    .and(isPr.not()),
  runsOn: windowsTestProfile.runner,
  // The weekly run builds cold.
  timeoutMinutes: 120,
  defaults: {
    run: {
      // GH actions does not fail fast by default on
      // Windows, so we set bash as the default shell
      shell: "bash",
    },
  },
  env: {
    CARGO_TERM_COLOR: "always",
    RUST_BACKTRACE: "full",
    // disable anyhow's library backtrace
    RUST_LIB_BACKTRACE: 0,
    // as in the build and test jobs
    CARGO_PROFILE_DEV_DEBUG: 0,
  },
  steps: (() => {
    const { restoreCacheStep, saveCacheStep } = createCacheSteps({
      ...windowsTestProfile,
      cachePrefix: "windows-tests",
      // Lean CI has no Windows build to restore from, so this job keeps its
      // own target/ cache. It also saves the Windows cargo home, which the
      // Windows lint job restores.
      saveTarget: true,
      saveCargoHome: true,
    });
    const testLibsCommand = `cargo test --locked --lib ${
      windowsTestLibCrates.map((p) => `-p ${p}`).join(" ")
    }`;
    const testUnitCommand = "cargo test --locked -p unit_tests --test unit";
    return step(
      cloneRepoStep,
      cloneStdSubmoduleStep,
      restoreCacheStep,
      installRustStep,
      {
        // Everything is built before the cache is saved and the tests run,
        // so a failing test doesn't leave the next run to build cold.
        id: "build",
        name: "Build",
        run: [
          `${testLibsCommand} --no-run`,
          // the unit tests run the ende binary and need test_server
          "cargo build --locked -p ende -p test_server --bin ende --bin test_server",
          `${testUnitCommand} --no-run`,
        ],
      },
      saveCacheStep!,
      {
        name: "Test libs",
        // one test binary per crate; report every crate, not just the first
        // that fails
        run: `${testLibsCommand} --no-fail-fast`,
      },
      ...windowsUnitTests.map((name) => ({
        name: `Test unit (${name})`,
        // run even if the lib tests failed
        if: conditions.status.cancelled().not().and(
          expr("steps.build.outcome").equals("success"),
        ),
        run: `${testUnitCommand} ${name}`,
      })),
    );
  })(),
});
// Jobs that only run in lean CI.
const leanOnlyJobs = fullMatrix ? [] : [windowsTestJob];

// === ende_core test job ===
// Ported from denoland/deno_core .github/workflows/ci-test/action.yml
// Tests the merged ende_core crates (libs/*) using cargo nextest.

// Cargo package names for the libs/* workspace members (merged from ende_core).
const endeCorePackageNames = [
  "ende_core",
  "ende_v8",
  "build-your-own-js-snapshot",
  "ecore",
  "ende_ops",
  "ende_ops_compile_test_runner",
  "serde_v8",
  "ende_core_testing",
];
const endeCoreTestProfile = defineExprObj({
  ...Runners.linuxX86,
  profile: "release",
});
const endeCoreTestCacheSteps = createCacheSteps({
  ...endeCoreTestProfile,
  cachePrefix: "ende-core-test",
  // release nextest of libs/* shares little with the release build (which
  // adds frame-pointer flags and build-std), so it keeps its own cache
  saveTarget: true,
});
const endeCoreTestJob = job("ende-core-test", {
  name: `ende_core test linux-x86_64`,
  needs: [preBuildJob],
  if: preBuildJob.outputs.skip_build.notEquals("true")
    .and(preBuildJob.outputs.skip_ende_core_test.notEquals("true"))
    .and(notDocsOrLockOnly),
  runsOn: endeCoreTestProfile.runner,
  timeoutMinutes: 60,
  defaults: {
    run: {
      shell: "bash",
    },
  },
  env: {
    CARGO_TERM_COLOR: "always",
    RUST_BACKTRACE: "full",
    RUST_LIB_BACKTRACE: 0,
  },
  steps: step.if(isNotTag)(
    {
      // Frees several GB of preinstalled toolchains this job never uses
      // (.NET, Android SDK, GHC, Boost), fixing recurring "No space left
      // on device" failures while compiling ende_core's doctests.
      name: "Free disk space",
      run: [
        'sudo rm -rf /usr/share/dotnet /usr/local/lib/android /opt/ghc /usr/local/share/boost "$AGENT_TOOLSDIRECTORY" || true',
        "df -h",
      ],
    },
    cloneRepoStep,
    endeCoreTestCacheSteps.restoreCacheStep,
    installRustStep,
    // Upstream Deno, kept from upstream deno_core's CI. No step here runs
    // `deno`, but this full-matrix-only job hasn't been run without it.
    installDenoStep,
    step(sysRootConfig),
    {
      name: "Install cargo-binstall",
      uses: "cargo-bins/cargo-binstall@main",
    },
    {
      name: "Install nextest",
      run: "cargo binstall cargo-nextest --secure --locked",
    },
    {
      name: "Cargo nextest (release)",
      run: [
        `cargo nextest run --release`,
        `  --features "ende_core/default ende_core/unsafe_use_unprotected_platform ende_core/v8"`,
        `  --tests --examples`,
        `  ${endeCorePackageNames.map((p) => `-p ${p}`).join(" ")}`,
      ].join(" \\\n    "),
    },
    {
      // Ported from denoland/deno_core .github/workflows/ci-test-ops/action.yml
      name: "Cargo nextest ops compile test runner (release)",
      run:
        "cargo nextest run --release -p ende_ops_compile_test_runner -p ende_v8",
    },
    {
      name: "Cargo doc test",
      run: `cargo test --doc --release ${
        endeCorePackageNames.filter((p) =>
          p !== "ende_ops_compile_test_runner" && p !== "ecore"
        ).map((p) => `-p ${p}`).join(" ")
      }`,
    },
    {
      // Regression test for https://github.com/denoland/deno/pull/19615.
      name: "Run examples (regression tests)",
      run: [
        "cargo run -p ende_core --example op2 --features v8",
      ],
    },
    endeCoreTestCacheSteps.saveCacheStep!,
  ),
});

// === ende_core miri test job ===
// Ported from denoland/deno_core .github/workflows/ci-test-miri/action.yml
// Runs miri tests for ende_core using a nightly Rust toolchain.

const miriNightlyToolchain = "nightly-2025-11-12";
const endeCoreMiriJob = job("ende-core-miri", {
  name: "ende_core miri linux-x86_64",
  needs: [preBuildJob],
  if: preBuildJob.outputs.skip_build.notEquals("true").and(notDocsOrLockOnly),
  runsOn: Runners.linuxX86.runner,
  timeoutMinutes: 60,
  defaults: {
    run: {
      shell: "bash",
    },
  },
  env: {
    CARGO_TERM_COLOR: "always",
    RUST_BACKTRACE: "full",
    RUST_LIB_BACKTRACE: 0,
  },
  steps: step.if(isNotTag)(
    cloneRepoStep,
    {
      name: "Install Rust (nightly)",
      uses: "dtolnay/rust-toolchain@master",
      with: {
        toolchain: miriNightlyToolchain,
      },
    },
    {
      name: "Cargo test (miri)",
      run: [
        "cargo clean",
        `rustup component add --toolchain ${miriNightlyToolchain} miri`,
        "# This somehow prints errors in CI that don't show up locally",
        `RUSTFLAGS=-Awarnings cargo +${miriNightlyToolchain} miri test -p ende_core --features v8`,
      ],
    },
  ),
});

// === ci status job (status check gate) ===

// Jobs that only run with the full matrix (see `fullMatrix`).
const fullMatrixOnlyJobs = fullMatrix
  ? [benchJob, endeCoreTestJob, endeCoreMiriJob]
  : [];

const ciStatusJob = job("ci-status", {
  name: "ci status",
  // We use this job in the primary branch rule status checks for PRs.
  // All jobs that are required to pass on a PR should be listed here.
  needs: [
    ...fullMatrixOnlyJobs,
    ...buildJobs.map((j) => [j.buildJob, ...j.additionalJobs]).flat(),
    lintJob,
    ...leanOnlyJobs,
  ],
  if: preBuildJob.outputs.skip_build.notEquals("true")
    .and(conditions.status.always()),
  runsOn: "ubuntu-latest",
  steps: step({
    name: "Ensure CI success",
    run: [
      // skipped jobs (e.g. macOS on push/PR in lean CI, or all but lint on a
      // docs- or lock-only change) are not failures
      "if [[ \"${{ contains(needs.*.result, 'failure') || contains(needs.*.result, 'cancelled') }}\" == \"true\" ]]; then",
      "  echo 'CI failed'",
      "  exit 1",
      "fi",
    ],
  }),
});

// === generate workflow ===

// Skip CI for docs-only changes. GitHub can't combine `paths` with
// `paths-ignore`, so this is one ordered `paths` list where the last matching
// pattern wins and a run starts if any changed file ends up included. Markdown
// that code or tests read is re-included: formatter/test fixtures under
// `tests/` and `libs/config/testdata/`, and the op2 tables that `libs/ops`
// embeds with `include_str!`. Workflow files are not Markdown, so they always
// trigger CI.
const ciPaths = [
  "**",
  "!**/*.md",
  "!doc/**",
  "tests/**",
  "libs/config/testdata/**",
  "libs/ops/op2/*.md",
];

const workflow = createWorkflow({
  name: "ci",
  permissions: {
    contents: "write",
    // Uncomment for Azure Trusted Signing, which authenticates with GitHub
    // OIDC (see windowsSignStep in release.ts).
    // "id-token": "write",
  },
  on: {
    push: {
      branches: [primaryBranch],
      // tag pushes run the release build jobs (GitHub does not
      // evaluate path filters for tag pushes)
      ...(fullMatrix ? { tags: ["*"] } : {}),
      paths: ciPaths,
    },
    pull_request: {
      branches: [primaryBranch],
      paths: ciPaths,
      types: [
        "opened",
        "reopened",
        "synchronize",
        // need to re-run the action when converting from draft because
        // draft PRs will not necessarily run all the steps
        "ready_for_review",
      ],
    },
    // Weekly cold build: resets the target/ caches (see createCacheSteps) and,
    // in lean CI, is when the macOS jobs run.
    schedule: [{ cron: "0 6 * * 1" }],
    workflow_dispatch: {},
  },
  concurrency: {
    group:
      "${{ github.workflow }}-${{ !contains(github.event.pull_request.labels.*.name, 'ci-test-flaky') && github.head_ref || github.run_id }}",
    cancelInProgress: true,
  },
  jobs: [
    preBuildJob,
    ...buildJobs.map((j) => [j.buildJob, ...j.additionalJobs]).flat(),
    lintJob,
    ...leanOnlyJobs,
    ...fullMatrixOnlyJobs,
    ciStatusJob,
  ],
});

export function generate() {
  return workflow.toYamlString({
    header: "# GENERATED BY ./ci.ts -- DO NOT DIRECTLY EDIT",
  });
}

export const CI_YML_URL = new URL("./ci.generated.yml", import.meta.url);

if (import.meta.main) {
  workflow.writeOrLint({
    filePath: CI_YML_URL,
    header: "# GENERATED BY ./ci.ts -- DO NOT DIRECTLY EDIT",
  });
}

function resolveTestCrateTests() {
  const rootCargoToml = parseToml(
    Deno.readTextFileSync(new URL("../../Cargo.toml", import.meta.url)),
  ) as { workspace: { members: string[] } };

  const testCrates: { name: string; package: string }[] = [];
  const testPackageMembers = new Set<string>();

  for (const member of rootCargoToml.workspace.members) {
    if (!member.startsWith("tests")) continue;
    const cargoToml = parseToml(
      Deno.readTextFileSync(
        new URL(`../../${member}/Cargo.toml`, import.meta.url),
      ),
    ) as {
      package: { name: string; autotests?: boolean };
      test?: { name: string; path: string }[];
    };
    // only include crates that explicitly disable auto-test discovery,
    // indicating they are intentional test packages (not helper libraries
    // like tests/ffi or tests/util/server)
    if (cargoToml.package.autotests !== false) continue;
    const tests = cargoToml.test ?? [];
    if (tests.length > 0) {
      testPackageMembers.add(member);
      for (const test of tests) {
        testCrates.push({ name: test.name, package: cargoToml.package.name });
      }
    }
  }

  return { testCrates, testPackageMembers };
}

function resolveWorkspaceCrates(testPackageMembers: Set<string>) {
  // discover workspace members for the libs test job, split by type
  const rootCargoToml = parseToml(
    Deno.readTextFileSync(new URL("../../Cargo.toml", import.meta.url)),
  ) as { workspace: { members: string[] } };

  const libCrates: string[] = [];
  const binCrates: string[] = [];
  for (const member of rootCargoToml.workspace.members) {
    const cargoToml = parseToml(
      Deno.readTextFileSync(
        new URL(`../../${member}/Cargo.toml`, import.meta.url),
      ),
    ) as {
      package: { name: string };
      bin?: unknown[];
      test?: { path?: string }[];
    };

    if (member.startsWith("tests")) {
      if (!testPackageMembers.has(member)) {
        ensureNoIntegrationTests(member, cargoToml);
      }
    } else if (endeCorePackageDirs.includes(member)) {
      // libs/* crates (merged from ende_core) have their own dedicated
      // ende-core-test CI job, so skip them here.
      continue;
    } else if (cargoToml.bin) {
      ensureNoIntegrationTests(member, cargoToml);
      binCrates.push(cargoToml.package.name);
    } else {
      libCrates.push(cargoToml.package.name);
    }
  }
  return { libCrates, binCrates };
}

function ensureNoIntegrationTests(
  member: string,
  cargoToml: {
    package: { name: string };
    test?: { path?: string }[];
  },
) {
  const errors: string[] = [];
  if (existsSync(new URL(`../../${member}/tests/`, import.meta.url))) {
    errors.push("has a tests/ folder");
  }
  const hasNonRunnerTests = cargoToml.test?.some(
    // this path is allowed because it's only used by ende and endert
    // to cause the ende and endert binaries to be built when running
    // tests, but it doesn't actually run any tests itself
    (t) => t.path !== "integration_tests_runner.rs",
  );
  if (hasNonRunnerTests) {
    errors.push("has a [[test]] section in Cargo.toml");
  }
  if (errors.length > 0) {
    throw new Error(
      `crate "${cargoToml.package.name}" (${member}) ${
        errors.join(" and ")
      }. ` +
        `Integration tests in these crates won't run on CI because we build ` +
        `binaries on one runner then test on another. ` +
        `Move them to spec tests, the test crates in tests/, or use #[cfg(test)] lib tests instead.`,
    );
  }
}

function existsSync(path: string | URL) {
  try {
    Deno.statSync(path);
    return true;
  } catch (e) {
    if (!(e instanceof Deno.errors.NotFound)) throw e;
    return false;
  }
}
