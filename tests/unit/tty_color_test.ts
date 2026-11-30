// Copyright 2018-2026 the Deno authors. MIT license.
import { assertEquals } from "./test_util.ts";

// Note tests for Deno.stdin.setRaw is in integration tests.

Deno.test(
  { permissions: { run: true, read: true } },
  async function noColorIfNotTty() {
    const { stdout } = await new Deno.Command(Deno.execPath(), {
      args: ["eval", "console.log(1)"],
    }).output();
    const output = new TextDecoder().decode(stdout);
    assertEquals(output, "1\n");
  },
);

// (Ende only.) `Deno.noColor` follows stdout: it is true when stdout isn't
// a terminal, as here, unless `FORCE_COLOR` forces colour on, and the user's
// settings (`--no-color`, `ENDE_NO_COLOR`, `FORCE_COLOR=0`) turn it off
// whatever the terminal. Upstream reflects only `NO_COLOR`. Each run sets
// the variables it doesn't test to empty, which means unset, so the
// environment the tests run in doesn't decide.
async function noColorWith(
  env: Record<string, string>,
  flags: string[] = [],
): Promise<string> {
  const { stdout } = await new Deno.Command(Deno.execPath(), {
    args: ["eval", ...flags, "console.log(String(Deno.noColor))"],
    env: { NO_COLOR: "", FORCE_COLOR: "", ENDE_NO_COLOR: "", ...env },
  }).output();
  return new TextDecoder().decode(stdout);
}

Deno.test(
  { permissions: { run: true, read: true } },
  async function denoNoColorTrueWhenPiped() {
    assertEquals(await noColorWith({}), "true\n");
  },
);

Deno.test(
  { permissions: { run: true, read: true } },
  async function denoNoColorFalseWithForceColorWhenPiped() {
    assertEquals(await noColorWith({ FORCE_COLOR: "1" }), "false\n");
  },
);

Deno.test(
  { permissions: { run: true, read: true } },
  async function denoNoColorEmptyVarsAreUnset() {
    // https://no-color.org/ -- an empty NO_COLOR is unset, so it doesn't
    // turn off what FORCE_COLOR turned on
    assertEquals(
      await noColorWith({ NO_COLOR: "", FORCE_COLOR: "1" }),
      "false\n",
    );
    assertEquals(
      await noColorWith({ ENDE_NO_COLOR: "", FORCE_COLOR: "1" }),
      "false\n",
    );
  },
);

Deno.test(
  { permissions: { run: true, read: true } },
  async function denoNoColorUserSettingsWinOverForceColor() {
    assertEquals(
      await noColorWith({ FORCE_COLOR: "1" }, ["--no-color"]),
      "true\n",
    );
    assertEquals(
      await noColorWith({ ENDE_NO_COLOR: "1", FORCE_COLOR: "1" }),
      "true\n",
    );
    assertEquals(await noColorWith({ FORCE_COLOR: "0" }), "true\n");
  },
);

Deno.test(
  { permissions: { run: true, read: true } },
  async function denoNoColorTrueEmptyVar() {
    const { stdout } = await new Deno.Command(Deno.execPath(), {
      args: ["eval", "console.log(Deno.noColor)"],
      env: {
        NO_COLOR: "1",
      },
    }).output();
    const output = new TextDecoder().decode(stdout);
    assertEquals(output, "true\n");
  },
);
