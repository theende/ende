// Copyright 2026 the Ende authors. MIT license.

// Run with: ende test --config tools/ende.json tools/check_skippable_changes_test.ts

import { assertEquals } from "@ende/assert";
import { classifyChanges } from "./check_skippable_changes.js";

Deno.test("classifyChanges: only the Ende lock is lock-only", () => {
  assertEquals(classifyChanges(["tools/ende_version.lock"]), {
    docsOnly: false,
    lockOnly: true,
  });
});

Deno.test("classifyChanges: the lock plus anything else is neither", () => {
  for (
    const other of ["doc/ci.md", "tools/dprint_version.lock", "Cargo.lock"]
  ) {
    assertEquals(classifyChanges(["tools/ende_version.lock", other]), {
      docsOnly: false,
      lockOnly: false,
    });
  }
});

Deno.test("classifyChanges: files under doc/ are docs-only", () => {
  assertEquals(classifyChanges(["doc/ci.md", "doc/img/flow.svg"]), {
    docsOnly: true,
    lockOnly: false,
  });
});

Deno.test("classifyChanges: Markdown outside doc/ is not docs-only", () => {
  assertEquals(classifyChanges(["doc/ci.md", "README.md"]), {
    docsOnly: false,
    lockOnly: false,
  });
});

Deno.test("classifyChanges: lookalike paths are neither", () => {
  for (
    const file of [
      "docs/ci.md",
      "tools/ende_version.lock.bak",
      "other/tools/ende_version.lock",
    ]
  ) {
    assertEquals(classifyChanges([file]), {
      docsOnly: false,
      lockOnly: false,
    });
  }
});

Deno.test("classifyChanges: an empty diff runs the full CI", () => {
  assertEquals(classifyChanges([]), { docsOnly: false, lockOnly: false });
});
