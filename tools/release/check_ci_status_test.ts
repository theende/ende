// Copyright 2026 the Ende authors. MIT license.

// Run with: ende test --config tools/ende.json tools/release/check_ci_status_test.ts

import { assert, assertEquals, assertStringIncludes } from "@ende/assert";
import {
  type CheckRun,
  ciStatusError,
  listCheckRuns,
} from "./check_ci_status.ts";

const SHA = "1ba94c1fd902d41707a841656b0e252380d45198";

function run(overrides: Partial<CheckRun>): CheckRun {
  return {
    name: "ci status",
    status: "completed",
    conclusion: "success",
    started_at: "2026-12-12T17:15:23Z",
    completed_at: "2026-12-12T17:15:27Z",
    html_url: "https://github.com/theende/ende/actions/runs/1/job/1",
    ...overrides,
  };
}

Deno.test("ciStatusError passes one successful run", () => {
  assertEquals(ciStatusError([run({})], SHA), undefined);
});

Deno.test("ciStatusError refuses a commit without a ci status run", () => {
  const error = ciStatusError([run({ name: "lint debug linux-x86_64" })], SHA);
  assert(error != null);
  assertStringIncludes(error, 'No "ci status" check run');
  assertStringIncludes(error, SHA);
});

Deno.test("ciStatusError refuses a run that hasn't finished", () => {
  for (const status of ["queued", "in_progress", "waiting", "pending"]) {
    const error = ciStatusError(
      [run({ status, conclusion: null, completed_at: null })],
      SHA,
    );
    assert(error != null);
    assertStringIncludes(error, `is ${status}`);
  }
});

Deno.test("ciStatusError refuses any conclusion but success", () => {
  for (
    const conclusion of [
      "failure",
      "cancelled",
      "skipped",
      "neutral",
      "timed_out",
      "action_required",
    ]
  ) {
    const error = ciStatusError([run({ conclusion })], SHA);
    assert(error != null);
    assertStringIncludes(error, `concluded ${conclusion}`);
  }
});

Deno.test("ciStatusError takes the latest of several runs", () => {
  const failedFirst = run({
    conclusion: "failure",
    started_at: "2026-12-12T10:00:00Z",
    completed_at: "2026-12-12T10:40:00Z",
  });
  const passedLater = run({
    started_at: "2026-12-12T11:00:00Z",
    completed_at: "2026-12-12T11:40:00Z",
  });
  assertEquals(ciStatusError([passedLater, failedFirst], SHA), undefined);
  const failedLater = run({
    conclusion: "failure",
    started_at: "2026-12-12T12:00:00Z",
    completed_at: "2026-12-12T12:40:00Z",
  });
  assert(ciStatusError([passedLater, failedLater, failedFirst], SHA) != null);
});

Deno.test("ciStatusError refuses an unfinished re-run after a pass", () => {
  const passed = run({});
  const rerun = run({
    status: "in_progress",
    conclusion: null,
    started_at: "2026-12-12T18:00:00Z",
    completed_at: null,
  });
  assert(ciStatusError([passed, rerun], SHA) != null);
});

Deno.test("ciStatusError refuses when runs tied for latest disagree", () => {
  assert(
    ciStatusError([run({}), run({ conclusion: "failure" })], SHA) != null,
  );
});

Deno.test("listCheckRuns follows the pages", async () => {
  const pages = [
    [run({ html_url: "a" }), run({ html_url: "b" })],
    [run({ html_url: "c" })],
  ];
  const paths: string[] = [];
  const runs = await listCheckRuns(
    (path) => {
      paths.push(path);
      const page = Number(new URL(path, "https://x").searchParams.get("page"));
      return Promise.resolve({
        total_count: 3,
        check_runs: pages[page - 1] ?? [],
      });
    },
    { owner: "theende", repo: "ende" },
    SHA,
    "ci status",
  );
  assertEquals(runs.map((r) => r.html_url), ["a", "b", "c"]);
  assertEquals(paths.length, 2);
  assertStringIncludes(
    paths[0],
    `/repos/theende/ende/commits/${SHA}/check-runs?check_name=ci%20status&filter=all&per_page=100&page=1`,
  );
});

Deno.test("listCheckRuns stops at an empty page", async () => {
  let calls = 0;
  const runs = await listCheckRuns(
    () => {
      calls++;
      // claims more runs than it ever returns
      return Promise.resolve({
        total_count: 5,
        check_runs: calls === 1 ? [run({})] : [],
      });
    },
    { owner: "theende", repo: "ende" },
    SHA,
    "ci status",
  );
  assertEquals(runs.length, 1);
  assertEquals(calls, 2);
});
