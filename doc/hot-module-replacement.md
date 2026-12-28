# Hot module replacement

A program can replace its own modules when their files change, while the process
keeps running and keeps its state. The API is `import.meta.hot`, as in
[Vite](https://vite.dev/guide/api-hmr). It is Ende only; Deno doesn't have it.

| Command                        | If a module can't be replaced     |
| ------------------------------ | --------------------------------- |
| `ende watch main.ts`           | the program restarts              |
| `ende run --watch-hmr main.ts` | the same; also with `ende serve`  |
| `ende desktop --hmr main.ts`   | the app is rebuilt and relaunched |

Otherwise `import.meta.hot` is `undefined`: in a normal run, in a packaged app,
in workers, and in modules that aren't local files. So always check it first.

## Example

`greet.ts`:

```ts
export function greet(name: string): string {
  return `Hello, ${name}!`;
}
```

`main.ts`:

```ts
import { greet } from "./greet.ts";

let current = greet;
let requests = 0;

Ende.serve(() => new Response(`${current("world")} (${++requests})\n`));

if (import.meta.hot) {
  import.meta.hot.accept("./greet.ts", (mod) => {
    if (mod) current = mod.greet;
  });
}
```

Run `ende watch --allow-net main.ts`, or `ende desktop --hmr main.ts` for a
window that shows the response. Change the greeting and save. The server isn't
restarted and `requests` keeps its value. In a desktop app the windows then
reload their page.

`main.ts` doesn't run again, so its import of `greet` still is the old function.
That is why the callback stores the new one.

Now change `main.ts`. Nothing accepts that, so the program restarts and counts
from 1.

## How an update works

When a file changes, Ende looks for modules that accept the update: the changed
module itself, or else the modules that import it, and so on upwards. The
changed module and those between it and the accepting ones run again. All others
keep running as they are. If one of the ways up reaches the main module without
meeting a module that accepts, the program restarts.

Files that are saved together are one update. Either all of them are applied, or
none.

A module that accepts itself has to hand its state to the new copy, and clean up
what it started:

```ts
export let count: number = import.meta.hot?.data.count ?? 0;
const timer = setInterval(() => count++, 1000);

if (import.meta.hot) {
  import.meta.hot.accept();
  import.meta.hot.dispose((data) => {
    clearInterval(timer);
    data.count = count;
  });
}
```

**Clean up in `dispose`.** Ende doesn't stop what the old copy started. Its
timers, event listeners and servers keep running, next to those of the new copy.
A second `Ende.serve` on the same port fails, for example, and the program
restarts.

**Old copies use memory.** They stay loaded until the program restarts, so
memory use grows a little with each update. That is fine for development.

## API

The types are in `Ende.HotContext`.

- `data`: an object that is kept when the module is replaced. Change its
  properties; it can't be assigned to.
- `accept()`, `accept(cb)`: accept updates of this module. `cb` receives the new
  module, or `undefined` if the new code failed.
- `accept(dep, cb)`: accept updates of a module that this one imports, without
  running this one again.
- `accept(deps, cb)`: the same for several. `cb` is called once for each that
  was updated and receives an array, with `undefined` in place of the others.
- `acceptExports(names, cb?)`: accept updates of this module if nothing uses
  other exports than `names`.
- `dispose(cb)`: call `cb(data)` before this module is replaced. A promise is
  awaited. The last call counts.
- `prune(cb)`: call `cb(data)` after `dispose` when nothing imports this module
  any more. The last call counts.
- `invalidate(message?)`: pass the update on to the modules that import this
  one. Usually called in the callback of `accept`, when the module finds out
  that it can't handle the update.
- `on(event, cb)`, `off(event, cb)`: listen to `vite:beforeUpdate`,
  `vite:afterUpdate`, `vite:beforeFullReload`, `vite:beforePrune`,
  `vite:invalidate` or `vite:error`. Listeners are removed when the module is
  replaced.
- `send(event, data?)`: does nothing.

## Errors

If the new code has a syntax error or throws while it loads, the error is
printed and the old code stays in use. Save a fixed version to try again.

If it throws, `dispose` of the old copy has already run, so what that cleaned up
is gone. What the new copy started before the error isn't cleaned up. If that is
a server, it keeps its port, and the fixed version can't use it. The program
then restarts.

## When it restarts

- Nothing accepts the update, or `invalidate()` reaches the main module.
- The file was removed.
- A worker uses the file.
- The file is imported as data: JSON, text or bytes. The same goes for Wasm.
- The new code fails because an address is in use (`Ende.errors.AddrInUse`).
- Modules are still loading and don't finish within about 2 seconds, or files
  change again while an update hangs.

An app of `ende desktop --hmr` also restarts when

- the new code imports a file that isn't part of the app yet,
- the module isn't embedded in the app, such as one that a framework's dev
  server loads or that an import map resolves,
- the compiler options can't be told from the nearest `ende.json`, because a
  flag, or a workspace root, sets some, or
- the main module hasn't finished yet, because it awaits something at the top
  level.

Files that a desktop app reads itself, with `Ende.readTextFile` for example,
aren't tracked: the app has to be restarted by hand.

`vite:beforeFullReload` is fired before a restart. A listener can save state in
that moment, but has at most half a second. In a desktop app the build comes
after it. If the build fails, the old app keeps running.

## Differences from Vite

- A full reload restarts the program instead of reloading a page.
- There is no Vite server: `send()` does nothing, and there are no custom events
  from plugins and no CSS updates.
- `acceptExports` can't tell what importers use. Unless `names` are all the
  exports, the importers have to accept the update as well.
- Files saved together are applied together. Vite applies each on its own.
- Updated modules aren't type-checked, also not with `--check`. A restart does
  check them again.
