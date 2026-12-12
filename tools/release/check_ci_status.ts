#!/usr/bin/env -S ende run --allow-env=GITHUB_TOKEN,GITHUB_REPOSITORY --allow-net=api.github.com
// Copyright 2026 the Ende authors. MIT license.
// deno-lint-ignore-file no-console camelcase

// Fails unless CI passed on the given commit: its `ci status` check run (the
// aggregate job in .github/workflows/ci.ts) completed with success. When the
// commit has several (re-runs, or a push and a manual run), the latest one
// counts, and any that hasn't finished yet refuses. The release_tag workflow
// runs this before it pushes a release tag.
//
// Usage: check_ci_status.ts <sha>
// Reads GITHUB_TOKEN (needs `checks: read`) and GITHUB_REPOSITORY.

import { createGitHubClient, getGitHubRepository } from "./github.ts";

/** The `name:` of ci.ts's ci-status job, which its check run carries. */
export const CI_STATUS_CHECK_NAME = "ci status";

/** The fields of a GitHub check run this reads. */
export interface CheckRun {
  name: string;
  status: string;
  conclusion: string | null;
  started_at: string | null;
  completed_at: string | null;
  html_url: string | null;
}

/** Every check run named `name` on `sha`, following the pages. */
export async function listCheckRuns(
  get: (path: string) => Promise<Record<string, unknown>>,
  { owner, repo }: { owner: string; repo: string },
  sha: string,
  name: string,
): Promise<CheckRun[]> {
  const runs: CheckRun[] = [];
  for (let page = 1;; page++) {
    const body = await get(
      `/repos/${owner}/${repo}/commits/${sha}/check-runs` +
        `?check_name=${encodeURIComponent(name)}&filter=all` +
        `&per_page=100&page=${page}`,
    );
    const pageRuns = body.check_runs as CheckRun[];
    runs.push(...pageRuns);
    if (pageRuns.length === 0 || runs.length >= (body.total_count as number)) {
      return runs;
    }
  }
}

/**
 * Why `sha` must not be released given its check runs, or `undefined` when
 * CI passed on it.
 */
export function ciStatusError(
  checkRuns: CheckRun[],
  sha: string,
): string | undefined {
  const runs = checkRuns.filter((run) => run.name === CI_STATUS_CHECK_NAME);
  if (runs.length === 0) {
    return `No "${CI_STATUS_CHECK_NAME}" check run on ${sha}: CI hasn't run ` +
      `on this commit. Run the ci workflow on it, or tag a commit CI passed on.`;
  }
  const unfinished = runs.filter((run) => run.status !== "completed");
  if (unfinished.length > 0) {
    return `CI hasn't finished on ${sha} ` +
      `(${describe(unfinished[0])}). Wait for it, then re-run this workflow.`;
  }
  // ISO 8601 UTC timestamps compare as strings.
  const key = (run: CheckRun) =>
    `${run.completed_at ?? ""} ${run.started_at ?? ""}`;
  const latestKey = runs.map(key).reduce((a, b) => a > b ? a : b);
  const failed = runs.filter((run) =>
    key(run) === latestKey && run.conclusion !== "success"
  );
  if (failed.length > 0) {
    return `CI didn't pass on ${sha}: the latest "${CI_STATUS_CHECK_NAME}" ` +
      `check run ${describe(failed[0])}. Fix CI or re-run it, then re-run ` +
      `this workflow.`;
  }
  return undefined;
}

function describe(run: CheckRun) {
  const state = run.status === "completed"
    ? `concluded ${run.conclusion}`
    : `is ${run.status}`;
  return run.html_url == null ? state : `${state}: ${run.html_url}`;
}

if (import.meta.main) {
  const sha = Deno.args[0];
  if (!sha) {
    console.error("Usage: check_ci_status.ts <sha>");
    Deno.exit(1);
  }
  const github = createGitHubClient();
  const runs = await listCheckRuns(
    (path) => github.get(path),
    getGitHubRepository(),
    sha,
    CI_STATUS_CHECK_NAME,
  );
  const error = ciStatusError(runs, sha);
  if (error != null) {
    console.error(`::error::${error}`);
    Deno.exit(1);
  }
  console.error(`CI passed on ${sha}.`);
}
