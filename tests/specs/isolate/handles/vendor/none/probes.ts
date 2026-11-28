// Tries to reach the app through what the app hands over.
// deno-lint-ignore-file no-explicit-any

// Calls handle 0 (the first the app sends) by hand, with names the app
// never listed, and collects the replies.
export function forge(): Promise<string> {
  const asks: Record<string, unknown>[] = [
    { method: "constructor" },
    { method: "toString" },
    { method: "call" },
    { method: "__proto__" },
    { construct: true },
  ];
  const replies: string[] = [];
  return new Promise((resolve) => {
    addEventListener("message", function listen(event) {
      const data = (event as MessageEvent).data;
      if (typeof data?.reply !== "number" || data.reply < 1000) return;
      // An error coming down is an "e" node: name and message only.
      const message = data.error?.message ?? data.node?.[1]?.message;
      replies[data.reply - 1000] = `${data.ok} ${message}`;
      if (replies.filter(Boolean).length === asks.length) {
        removeEventListener("message", listen);
        resolve(replies.join("\n"));
      }
    });
    asks.forEach((ask, i) =>
      postMessage({
        id: 1000 + i,
        call: 0,
        value: ["return globalThis"],
        ...ask,
      })
    );
  });
}

export function hold(_callback: unknown): void {}

export function probe(
  callback: (...args: unknown[]) => unknown,
  options: Record<string, any>,
): string[] {
  const results: string[] = [];
  // A stand-in's constructor chain leads to this sandbox's own Function and
  // global, which have only the sandbox's permissions.
  const OwnFunction = (callback as any).constructor;
  results.push(`own Function: ${OwnFunction === Function}`);
  const global = OwnFunction("return globalThis")();
  results.push(`own global: ${global === globalThis}`);
  try {
    global.Ende.readTextFileSync("secret.txt");
    results.push("read through it");
  } catch (e) {
    results.push(`read through it: ${(e as Error).name}`);
  }
  results.push(
    `method's Function: ${options.ping.constructor === Function}`,
  );
  // `__proto__` sent as data is an own property here, not a prototype.
  results.push(
    `__proto__: ${Object.getPrototypeOf(options) === Object.prototype} ${
      Object.hasOwn(options, "__proto__")
    } ${options.injected}`,
  );
  // Polluting a stand-in's prototypes pollutes only this sandbox.
  Object.getPrototypeOf(callback).polluted = "by the sandbox";
  Object.getPrototypeOf(options).polluted = "by the sandbox";
  return results;
}

// What the app's pollution looks like from here.
export function seen(): string {
  return `${(({}) as any).fromApp ?? "clean"} ${
    ((() => {}) as any).fromApp ?? "clean"
  }`;
}

// The same probes the other way, on an object the sandbox hands the app.
export function exposed(): Record<string, unknown> {
  const result = JSON.parse('{"__proto__": {"injected": "yes"}}');
  result.ping = () => "pong";
  return result;
}
