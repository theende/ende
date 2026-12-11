// Copyright 2026 the Ende authors. MIT license.
import { assertEquals } from "./test_util.ts";

// (Ende only.) Runs `code` in a child after the desktop runtime's script
// (DESKTOP_JS in cli/rt/desktop.rs) and returns what the child logged, parsed
// as JSON. The child isn't a desktop app: the ops the script reads are in every
// runtime, but the native BrowserWindow, Dock and Tray can only be constructed
// in an app, so stand-ins replace them. What's tested is the script's own
// code, such as its wrappers around those classes.
async function runWithDesktopScript(code: string): Promise<unknown> {
  const desktopRs = new URL("../../cli/rt/desktop.rs", import.meta.url);
  const source = `
    const rust = Deno.readTextFileSync(new URL(${
    JSON.stringify(desktopRs.href)
  }));
    const desktopJs = rust
      .split('pub const DESKTOP_JS: &str = r#"')[1]
      .split('\\n"#;')[0];
    const ops = Deno[Deno.internal].core.ops;
    let id = 0;
    ops.BrowserWindow = class BrowserWindow { windowId = ++id; };
    ops.Dock = class Dock {};
    ops.Tray = class Tray { trayId = ++id; };
    (0, eval)(desktopJs);
    ${code}`;
  const { success, stdout, stderr } = await new Deno.Command(Deno.execPath(), {
    args: ["eval", source],
  }).output();
  const decoder = new TextDecoder();
  assertEquals(success, true, decoder.decode(stderr));
  return JSON.parse(decoder.decode(stdout));
}

Deno.test(async function desktopClassesConstructTheirOwnInstances() {
  const results = await runWithDesktopScript(`
    const results = {};
    for (const name of ["BrowserWindow", "Dock", "Tray"]) {
      const X = Ende[name];
      const x = new X();
      results[name] = [x instanceof X, x.constructor === X];
    }
    results.dock = [Ende.dock instanceof Ende.Dock];
    console.log(JSON.stringify(results));`);
  assertEquals(results, {
    BrowserWindow: [true, true],
    Dock: [true, true],
    Tray: [true, true],
    dock: [true],
  });
});

// Like the main runtime's, they use the global object for a nullish receiver
// and reject any other.
Deno.test(async function desktopDialogsRejectForeignReceiver() {
  const results = await runWithDesktopScript(`
    const results = {};
    for (const name of ["alert", "confirm", "prompt"]) {
      const operation = globalThis[name];
      const outcome = (receiver) => {
        try {
          operation.call(receiver, "message");
          return "returned";
        } catch (e) {
          return \`\${e.name}: \${e.message}\`;
        }
      };
      results[name] = [undefined, globalThis, {}, 1].map(outcome);
    }
    console.log(JSON.stringify(results));`);
  const expected = [
    "returned",
    "returned",
    "TypeError: Illegal invocation",
    "TypeError: Illegal invocation",
  ];
  assertEquals(results, {
    alert: expected,
    confirm: expected,
    prompt: expected,
  });
});
