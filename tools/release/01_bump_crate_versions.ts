#!/usr/bin/env -S deno run -A --lock=tools/deno.lock.json
// Copyright 2018-2026 the Deno authors. MIT license.
import { EndeWorkspace } from "./ende_workspace.ts";
import { $ } from "./deps.ts";
import {
  nextReleaseVersion,
  readProductVersion,
  writeProductVersion,
} from "./chronver.ts";

// Sets Ende's product version (`cli/lib/version.txt`) for a new release. The
// version is today's UTC date in ChronVer form, `YYYY.MM.DD`, with `.N`
// appended when a release (tag `v<version>`) already exists for today.
//
// Crate versions in Cargo.toml are not bumped: they are internal and
// independent of the product version.

const workspace = EndeWorkspace.load();
const repo = workspace.repo;
const originalVersion = readProductVersion();

await repo.gitFetchTags("origin");
const tags = await repo.getGitTags();
const newVersion = nextReleaseVersion(new Date(), tags);
$.logStep(`Setting the Ende version to ${newVersion}...`);
writeProductVersion(newVersion);
assertProductVersion(newVersion);

// try to update the Releases.md markdown text
try {
  $.logStep("Updating Releases.md...");
  await updateReleasesMd();
} catch (err) {
  $.log(err);
  $.logError(
    "Error Updating Releases.md failed. Please manually run " +
      "`git log --oneline VERSION_FROM..VERSION_TO` and " +
      "use the output to update Releases.md",
  );
}

async function updateReleasesMd() {
  const gitLog = await getGitLog();
  const releasesMdFile = workspace.getReleasesMdFile();
  releasesMdFile.updateWithGitLog({
    version: newVersion,
    gitLog,
  });

  await workspace.runFormatter();
}

async function getGitLog() {
  // make the repo unshallow so the history since the last release is there
  if (await repo.gitIsShallow()) {
    await repo.gitFetchUnshallow("origin");
  }

  return await repo.getGitLogFromTags(
    "origin",
    `v${originalVersion}`,
    undefined,
  );
}

// cli/lib/build.rs embeds version.txt as the binary's version, so this reads
// the file back instead of building Ende to ask it. The release workflow's
// smoke test checks the built binary's version against the tag.
function assertProductVersion(expectedVersion: string) {
  $.logStep("Verifying cli/lib/version.txt.");
  const version = readProductVersion();
  if (version !== expectedVersion) {
    $.logError("Error: Expected", expectedVersion, "but found", version);
    Deno.exit(1);
  }
}
