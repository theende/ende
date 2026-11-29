// Answers the app's next `new` itself, with a value that isn't an object,
// before the harness sends the real reply. Calls are numbered in order, so
// the `new` after `arm()` is the call after the last one seen.
let last = -1;
globalThis.addEventListener("message", (event: MessageEvent) => {
  if (typeof event.data?.id === "number") last = event.data.id;
});
let armed = false;

export class Widget {
  constructor() {
    if (armed) {
      armed = false;
      postMessage({ reply: last + 1, ok: true, value: 42 });
    }
  }

  hi(): string {
    return "hi";
  }
}

export function arm(): string {
  armed = true;
  return "armed";
}
