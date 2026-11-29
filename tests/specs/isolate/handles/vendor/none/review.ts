// Probes from the 5a security review.
// deno-lint-ignore-file no-explicit-any
function show(label: string, e: any): string {
  return `${label}: ${e?.constructor?.name} stack=${
    JSON.stringify(e?.stack)
  } extra=${e?.extra}`;
}

// Errors anywhere in what comes down keep only name, message and cause.
export function takeArgs(
  direct: any,
  inMap: any,
  inSet: any,
  viaGetter: any,
): string {
  return [
    show("direct arg", direct),
    show("Map value", inMap.get("e")),
    show("Set item", [...inSet][0]),
    show("getter", viaGetter.e),
    show("Map cause", inMap.get("c")?.cause),
  ].join("\n");
}

export async function thrownMap(cb: () => Promise<any>): Promise<string> {
  try {
    await cb();
    return "no error";
  } catch (e: any) {
    return show("thrown Map", e instanceof Map ? e.get("e") : e);
  }
}

export async function returnedGetter(cb: () => Promise<any>): Promise<string> {
  return show("returned getter", (await cb()).e);
}

// Replies to the app's pending call by hand, as a hostile sandbox could.
let pending: any;
addEventListener("message", (e: any) => {
  if (e.data?.call !== undefined) pending = e.data.id;
});
const later = () => new Promise((resolve) => setTimeout(resolve, 0));
function deepNode(): unknown {
  let node: unknown = ["v", 1];
  for (let i = 0; i < 200000; i++) node = ["a", [node]];
  return node;
}
const malformed: ((id: unknown) => unknown)[] = [
  (id) => ({
    reply: id,
    ok: false,
    error: { name: "x", message: { toString: 1 } },
  }),
  (id) => ({
    reply: id,
    ok: false,
    error: { name: { toString: 1 }, message: "m", stack: {} },
  }),
  (id) => ({
    reply: id,
    ok: false,
    error: { name: "TypeError", message: ["m"], isDOMException: true },
  }),
  (id) => ({ reply: id, ok: false, error: 5 }),
  (id) => ({
    reply: id,
    ok: true,
    node: ["e", { name: { toString: 1 }, message: 1 }],
  }),
  (id) => ({
    reply: id,
    ok: true,
    node: ["o", [["a", ["h", {
      id: 1,
      kind: "class",
      name: { toString: 1 },
      methods: [{}, 1],
    }]]]],
  }),
  (id) => ({ reply: id, ok: true, node: deepNode() }),
  (id) => ({ reply: id, ok: false, node: ["zz"] }),
];
export async function answer(shape: number): Promise<string> {
  await later();
  postMessage(malformed[shape](pending));
  return "the real reply, dropped";
}
export const shapes = malformed.length;

// Messages no call asked for.
// Calls whose id isn't a number: one a port, transferred, which the
// refusal can't echo back.
export function badIds(): string {
  const { port1 } = new MessageChannel();
  postMessage({ call: 12345, id: port1 }, [port1]);
  for (const id of [NaN, 1.5, -1, "1", { toString: 1 }, 2 ** 60]) {
    postMessage({ call: 12345, id });
  }
  return "sent";
}

export function unsolicited(): string {
  for (
    const message of [
      null,
      "text",
      [1, 2],
      { ready: true },
      { load: "file:///x.ts", id: 1 },
      { release: {}, count: {} },
      { release: 0, count: Infinity },
      { call: {}, id: {} },
      { call: 0, id: 99, method: { toString: 1 }, value: 5 },
      { call: 0, id: 98, construct: true, node: ["zz"] },
      { reply: 12345, ok: false, error: { name: {}, message: {} } },
    ]
  ) {
    postMessage(message);
  }
  return "sent";
}

// A forged handle listing names Object.prototype and Function.prototype
// already have.
export async function shadows(): Promise<string> {
  await later();
  postMessage({
    reply: pending,
    ok: true,
    node: ["o", [
      ["inner", ["o", [], {
        id: 9998,
        kind: "object",
        methods: [
          "toString",
          "valueOf",
          "toJSON",
          "toLocaleString",
          "hasOwnProperty",
          "constructor",
          "__proto__",
          "describe",
        ],
      }]],
      ["cls", ["h", {
        id: 9997,
        kind: "class",
        name: "C",
        methods: ["call", "apply", "bind", "toString", "make"],
      }]],
    ]],
  });
  return "the real reply, dropped";
}

// An honest class with coercion hooks.
export class Money {
  constructor(public cents: number) {}
  toJSON() {
    return { amount: this.cents / 100 };
  }
  toString(): string {
    throw new Error("not reached from the app");
  }
  valueOf(): number {
    return this.cents;
  }
  format(): string {
    return `$${(this.cents / 100).toFixed(2)}`;
  }
}
export function price(): Money {
  return new Money(150);
}

export function keep(_value: unknown): string {
  return "crossed";
}

// Blob URLs: one with code the sandbox writes, and revoking the app's.
export function plugin(): string {
  const code =
    `export const run = () => Ende.readTextFileSync("secret.txt").trim();`;
  return URL.createObjectURL(new Blob([code], { type: "text/javascript" }));
}
export async function ownBlob(): Promise<string> {
  const url = URL.createObjectURL(
    new Blob(["export const x = 'its own blob'"], { type: "text/javascript" }),
  );
  return (await import(url)).x;
}
export function revoke(url: string): string {
  try {
    URL.revokeObjectURL(url);
    return "revoked";
  } catch (e) {
    return `${(e as Error).name}: ${(e as Error).message}`;
  }
}

// A port the sandbox hands up is a handle, not a port.
export function port(): MessagePort {
  const { port1, port2 } = new MessageChannel();
  port1.onmessage = () => {};
  return port2;
}

// Code for a worker: reads secret.txt with whatever the worker has.
const WORKER_CODE =
  `try { postMessage("READ " + Ende.readTextFileSync("secret.txt").trim()); } catch (e) { postMessage("denied " + e.name); }`;
export function workerPlugin(): string {
  return URL.createObjectURL(
    new Blob([WORKER_CODE], { type: "text/javascript" }),
  );
}
