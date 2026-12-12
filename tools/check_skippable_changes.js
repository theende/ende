// Copyright 2018-2026 the Deno authors. MIT license.

// deno-lint-ignore-file no-console

// Checks whether a change can skip CI's build and test jobs. Two kinds can:
//
// - docs_only: every changed file is under the `doc/` directory, so there is
//   no code to compile or test.
// - lock_only: the only changed file is `tools/ende_version.lock`, the pin of
//   the Ende that CI's tooling jobs install (the PR post_publish opens after
//   each release, and its merge). Only `pre-build` and `lint` run that Ende,
//   and they still run.
//
// In both cases CI skips the build, test, bench, ende_core and Windows test
// jobs and runs `lint` alone (markdown formatting + lint).
//
// Usage: ende run --allow-run=git --allow-env --allow-write check_skippable_changes.js <base_sha>
// Compares <base_sha> with HEAD: a PR's base, or the commit a push to
// `primary` replaced (`github.event.before`). An all-zero SHA (no previous
// commit), a SHA git can't read, or an empty diff runs the full CI. Writes
// "docs_only=true|false" and "lock_only=true|false" to $GITHUB_OUTPUT when
// running in GitHub Actions.

const DOCS_DIR = "doc/";
const ENDE_LOCK_FILE = "tools/ende_version.lock";

/**
 * Which skippable kind the changed files are.
 * @param {string[]} changedFiles paths relative to the repo root
 * @returns {{ docsOnly: boolean, lockOnly: boolean }}
 */
export function classifyChanges(changedFiles) {
  // An empty diff defaults to running the full CI to be safe.
  const nonEmpty = changedFiles.length > 0;
  return {
    docsOnly: nonEmpty &&
      changedFiles.every((file) => file.startsWith(DOCS_DIR)),
    lockOnly: nonEmpty && changedFiles.every((file) => file === ENDE_LOCK_FILE),
  };
}

if (import.meta.main) {
  const baseSha = Deno.args[0];
  if (!baseSha) {
    console.error("Usage: check_skippable_changes.js <base_sha>");
    Deno.exit(1);
  }

  const result = await changedFilesSince(baseSha);
  if (result.error != null) {
    console.log(result.error);
    console.log("Defaulting to running the full CI");
    await writeOutput({ docsOnly: false, lockOnly: false });
  } else {
    const { changedFiles } = result;
    const kind = classifyChanges(changedFiles);
    console.log(`Changed files (${changedFiles.length}):`);
    for (const f of changedFiles) {
      console.log(`  ${f}`);
    }
    console.log(`docs_only: ${kind.docsOnly}`);
    console.log(`lock_only: ${kind.lockOnly}`);
    await writeOutput(kind);
  }
}

/**
 * @param {string} baseSha
 * @returns {Promise<{ changedFiles: string[], error?: undefined } | { error: string }>}
 */
async function changedFilesSince(baseSha) {
  // A push that created the branch has no previous commit.
  if (/^0+$/.test(baseSha)) {
    return { error: `No previous commit (${baseSha})` };
  }
  const { code, stdout, stderr } = await Deno.spawnAndWait("git", [
    "diff",
    "--name-only",
    `${baseSha}..HEAD`,
  ]);
  if (code !== 0) {
    const decoder = new TextDecoder();
    return { error: `git diff failed: ${decoder.decode(stderr)}` };
  }
  const stdoutText = new TextDecoder().decode(stdout);
  return { changedFiles: stdoutText.trim().split("\n").filter(Boolean) };
}

/** @param {{ docsOnly: boolean, lockOnly: boolean }} kind */
async function writeOutput({ docsOnly, lockOnly }) {
  const outputFile = Deno.env.get("GITHUB_OUTPUT");
  if (outputFile) {
    await Deno.writeTextFile(
      outputFile,
      `docs_only=${docsOnly}\nlock_only=${lockOnly}\n`,
      { append: true },
    );
  }
}
