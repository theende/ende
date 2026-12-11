// Copyright 2018-2026 the Deno authors. MIT license.
import {
  assert,
  assertEquals,
  assertStrictEquals,
  assertStringIncludes,
  assertThrows,
} from "./test_util.ts";

Deno.test(function eventInitializedWithType() {
  const type = "click";
  const event = new Event(type);

  assertEquals(event.isTrusted, false);
  assertEquals(event.target, null);
  assertEquals(event.currentTarget, null);
  assertEquals(event.type, "click");
  assertEquals(event.bubbles, false);
  assertEquals(event.cancelable, false);
});

Deno.test(function eventInitializedWithTypeAndDict() {
  const init = "submit";
  const eventInit = { bubbles: true, cancelable: true } as EventInit;
  const event = new Event(init, eventInit);

  assertEquals(event.isTrusted, false);
  assertEquals(event.target, null);
  assertEquals(event.currentTarget, null);
  assertEquals(event.type, "submit");
  assertEquals(event.bubbles, true);
  assertEquals(event.cancelable, true);
});

Deno.test(function eventSubclassWithReadOnlyToStringTag() {
  class SubclassedEvent extends Event {}
  Object.defineProperty(SubclassedEvent.prototype, Symbol.toStringTag, {
    value: "SubclassedEvent",
    configurable: true,
  });

  const event = new SubclassedEvent("test");
  assertEquals(
    Object.prototype.toString.call(event),
    "[object SubclassedEvent]",
  );
  assertEquals(Object.hasOwn(event, Symbol.toStringTag), false);
});

Deno.test(function interfacePrototypesHaveToStringTag() {
  const interfaces = [
    BroadcastChannel,
    CloseEvent,
    CustomEvent,
    ErrorEvent,
    EventSource,
    MessageEvent,
    Navigator,
    ProgressEvent,
    PromiseRejectionEvent,
    Worker,
  ];
  for (const iface of interfaces) {
    const descriptor = Object.getOwnPropertyDescriptor(
      iface.prototype,
      Symbol.toStringTag,
    );
    assertEquals(descriptor, {
      value: iface.name,
      writable: false,
      enumerable: false,
      configurable: true,
    }, iface.name);
  }

  const event = new CustomEvent("test");
  assertEquals(Object.hasOwn(event, Symbol.toStringTag), false);
  assertEquals(
    Object.prototype.toString.call(event),
    "[object CustomEvent]",
  );
  assertEquals(
    Object.prototype.toString.call(navigator),
    "[object Navigator]",
  );

  class MyEvent extends CustomEvent<unknown> {
    get [Symbol.toStringTag]() {
      return "MyEvent";
    }
  }
  assertEquals(
    Object.prototype.toString.call(new MyEvent("test")),
    "[object MyEvent]",
  );
});

Deno.test(function eventComposedPathSuccess() {
  const type = "click";
  const event = new Event(type);
  const composedPath = event.composedPath();

  assertEquals(composedPath, []);
});

Deno.test(function eventStopPropagationSuccess() {
  const type = "click";
  const event = new Event(type);

  assertEquals(event.cancelBubble, false);
  event.stopPropagation();
  assertEquals(event.cancelBubble, true);
});

Deno.test(function eventStopImmediatePropagationSuccess() {
  const type = "click";
  const event = new Event(type);

  assertEquals(event.cancelBubble, false);
  event.stopImmediatePropagation();
  assertEquals(event.cancelBubble, true);
});

Deno.test(function eventPreventDefaultSuccess() {
  const type = "click";
  const event = new Event(type);

  assertEquals(event.defaultPrevented, false);
  event.preventDefault();
  assertEquals(event.defaultPrevented, false);

  const eventInit = { bubbles: true, cancelable: true } as EventInit;
  const cancelableEvent = new Event(type, eventInit);
  assertEquals(cancelableEvent.defaultPrevented, false);
  cancelableEvent.preventDefault();
  assertEquals(cancelableEvent.defaultPrevented, true);
});

Deno.test(function eventInitializedWithNonStringType() {
  // deno-lint-ignore no-explicit-any
  const type: any = undefined;
  const event = new Event(type);

  assertEquals(event.isTrusted, false);
  assertEquals(event.target, null);
  assertEquals(event.currentTarget, null);
  assertEquals(event.type, "undefined");
  assertEquals(event.bubbles, false);
  assertEquals(event.cancelable, false);
});

Deno.test(function eventInspectOutput() {
  // deno-lint-ignore no-explicit-any
  const cases: Array<[any, (event: any) => string]> = [
    [
      new Event("test"),
      (event: Event) =>
        `Event {\n  bubbles: false,\n  cancelable: false,\n  composed: false,\n  currentTarget: null,\n  defaultPrevented: false,\n  eventPhase: 0,\n  srcElement: null,\n  target: null,\n  returnValue: true,\n  timeStamp: ${event.timeStamp},\n  type: "test"\n}`,
    ],
    [
      new ErrorEvent("error"),
      (event: Event) =>
        `ErrorEvent {\n  bubbles: false,\n  cancelable: false,\n  composed: false,\n  currentTarget: null,\n  defaultPrevented: false,\n  eventPhase: 0,\n  srcElement: null,\n  target: null,\n  returnValue: true,\n  timeStamp: ${event.timeStamp},\n  type: "error",\n  message: "",\n  filename: "",\n  lineno: 0,\n  colno: 0,\n  error: undefined\n}`,
    ],
    [
      new CloseEvent("close"),
      (event: Event) =>
        `CloseEvent {\n  bubbles: false,\n  cancelable: false,\n  composed: false,\n  currentTarget: null,\n  defaultPrevented: false,\n  eventPhase: 0,\n  srcElement: null,\n  target: null,\n  returnValue: true,\n  timeStamp: ${event.timeStamp},\n  type: "close",\n  wasClean: false,\n  code: 0,\n  reason: ""\n}`,
    ],
    [
      new CustomEvent("custom"),
      (event: Event) =>
        `CustomEvent {\n  bubbles: false,\n  cancelable: false,\n  composed: false,\n  currentTarget: null,\n  defaultPrevented: false,\n  eventPhase: 0,\n  srcElement: null,\n  target: null,\n  returnValue: true,\n  timeStamp: ${event.timeStamp},\n  type: "custom",\n  detail: undefined\n}`,
    ],
    [
      new ProgressEvent("progress"),
      (event: Event) =>
        `ProgressEvent {\n  bubbles: false,\n  cancelable: false,\n  composed: false,\n  currentTarget: null,\n  defaultPrevented: false,\n  eventPhase: 0,\n  srcElement: null,\n  target: null,\n  returnValue: true,\n  timeStamp: ${event.timeStamp},\n  type: "progress",\n  lengthComputable: false,\n  loaded: 0,\n  total: 0\n}`,
    ],
  ];

  for (const [event, outputProvider] of cases) {
    assertEquals(Deno.inspect(event), outputProvider(event));
  }
});

Deno.test(function inspectEvent() {
  // has a customInspect implementation that previously would throw on a getter
  assertEquals(
    Deno.inspect(Event.prototype),
    `Event {
  bubbles: [Getter],
  cancelable: [Getter],
  composed: [Getter],
  currentTarget: [Getter],
  defaultPrevented: [Getter],
  eventPhase: [Getter],
  srcElement: [Getter/Setter],
  target: [Getter],
  returnValue: [Getter/Setter],
  timeStamp: [Getter],
  type: [Getter]
}`,
  );

  // ensure this still works
  assertStringIncludes(
    Deno.inspect(new Event("test")),
    // check a substring because one property is a timestamp
    `Event {\n  bubbles: false,\n  cancelable: false,`,
  );

  class SubclassedEvent extends Event {}
  assertStringIncludes(
    Deno.inspect(SubclassedEvent.prototype),
    "bubbles: [Getter]",
  );
});

// Regression for https://github.com/denoland/deno/issues/36510
// Inspecting subclass prototypes must not evaluate their getters (and throw).
Deno.test(function inspectEventSubclassPrototypes() {
  for (
    const base of [
      ErrorEvent,
      CloseEvent,
      MessageEvent,
      CustomEvent,
      ProgressEvent,
      PromiseRejectionEvent,
    ]
  ) {
    assertStringIncludes(Deno.inspect(base.prototype), "Event {");
    // A subclass prototype passes the base prototype ancestry check without
    // being initialized.
    class Derived extends base {}
    assertStringIncludes(Deno.inspect(Derived.prototype), "bubbles: [Getter]");
  }

  // ensure instances still inspect normally
  assertStringIncludes(
    Deno.inspect(new ErrorEvent("err", { message: "boom" })),
    "ErrorEvent",
  );
  assertStringIncludes(
    Deno.inspect(
      new CustomEvent("evt", { detail: { hello: "world" } }),
    ),
    "detail:",
  );
});

Deno.test(function removeEventListenerWithEmptyObjectOptions() {
  const target = new EventTarget();
  let callCount = 0;
  const listener = () => {
    callCount++;
  };

  target.addEventListener("foo", listener);
  target.removeEventListener("foo", listener, {});
  target.dispatchEvent(new Event("foo"));
  assertEquals(callCount, 0);
});

Deno.test("default argument is null prototype", () => {
  const event = new Event("test");
  assertEquals(event.bubbles, false);

  // @ts-ignore this is on purpose to check if overriding prototype
  // has effect on `Event.
  Object.prototype.bubbles = true;
  const event2 = new Event("test");
  assertEquals(event2.bubbles, false);

  // @ts-ignore this is done on purpose
  delete Object.prototype.bubbles;
});

// Regression test for https://github.com/denoland/deno/issues/17321
// `MessageEvent.source` used to be a getter that always returned `null`,
// so any value passed via `MessageEventInit.source` was lost.
Deno.test(function messageEventSourceIsRetainedFromInit() {
  const channel = new MessageChannel();
  try {
    const e = new MessageEvent("message", { source: channel.port1 });
    assertEquals(e.source, channel.port1);
  } finally {
    channel.port1.close();
    channel.port2.close();
  }

  const e2 = new MessageEvent("message");
  assertEquals(e2.source, null);

  const e3 = new MessageEvent("message", {});
  assertEquals(e3.source, null);
});

// (Ende only.) Web IDL readonly attributes are getters on the prototype,
// named "get <name>", enumerable and without a setter. MessageEvent and
// ProgressEvent used to store theirs as own, writable data properties.
function assertReadonlyAttributes(
  // deno-lint-ignore no-explicit-any
  Interface: { prototype: object; new (...args: any[]): object },
  event: object,
  values: Record<string, unknown>,
) {
  for (const [name, value] of Object.entries(values)) {
    assertEquals(Object.getOwnPropertyDescriptor(event, name), undefined);
    const descriptor = Object.getOwnPropertyDescriptor(
      Interface.prototype,
      name,
    );
    assert(descriptor, `${Interface.name}.prototype.${name} is missing`);
    assertEquals(typeof descriptor.get, "function");
    assertEquals(descriptor.get!.name, `get ${name}`);
    assertEquals(descriptor.set, undefined);
    assertEquals(descriptor.enumerable, true);
    assertEquals(descriptor.configurable, true);
    assertThrows(() => descriptor.get!.call({}), TypeError);

    assertStrictEquals(Reflect.get(event, name), value);
    // Strict mode (this module): assigning to a getter-only accessor throws.
    assertThrows(() => {
      (event as Record<string, unknown>)[name] = 1;
    }, TypeError);
    // Sloppy mode: the assignment is ignored.
    new Function("event", "name", "event[name] = 1;")(event, name);
    assertStrictEquals(Reflect.get(event, name), value);
  }
}

Deno.test(function messageEventAttributesAreReadonly() {
  const defaults = new MessageEvent("message");
  assertReadonlyAttributes(MessageEvent, defaults, {
    data: null,
    origin: "",
    lastEventId: "",
    ports: defaults.ports,
  });
  assert(Array.isArray(defaults.ports));
  assertEquals(defaults.ports.length, 0);
  assert(Object.isFrozen(defaults.ports));

  const channel = new MessageChannel();
  try {
    const data = { hello: "world" };
    const event = new MessageEvent("message", {
      data,
      origin: "https://example.com",
      lastEventId: "7",
      ports: [channel.port1],
    });
    const ports = event.ports;
    assertEquals(ports, [channel.port1]);
    assert(Object.isFrozen(ports));
    assertReadonlyAttributes(MessageEvent, event, {
      data,
      origin: "https://example.com",
      lastEventId: "7",
      // The same frozen array each time.
      ports,
    });
  } finally {
    channel.port1.close();
    channel.port2.close();
  }
});

Deno.test(function progressEventAttributesAreReadonly() {
  assertReadonlyAttributes(ProgressEvent, new ProgressEvent("progress"), {
    lengthComputable: false,
    loaded: 0,
    total: 0,
  });
  assertReadonlyAttributes(
    ProgressEvent,
    new ProgressEvent("progress", {
      lengthComputable: true,
      loaded: 123,
      total: 456,
    }),
    { lengthComputable: true, loaded: 123, total: 456 },
  );
});

Deno.test(function messageEventInspectOutput() {
  const event = new MessageEvent("message", {
    data: "hi",
    origin: "https://example.com",
    lastEventId: "1",
  });
  assertEquals(
    Deno.inspect(event),
    `MessageEvent {\n  bubbles: false,\n  cancelable: false,\n  composed: false,\n  currentTarget: null,\n  defaultPrevented: false,\n  eventPhase: 0,\n  srcElement: null,\n  target: null,\n  returnValue: true,\n  timeStamp: ${event.timeStamp},\n  type: "message",\n  data: "hi",\n  origin: "https://example.com",\n  lastEventId: "1"\n}`,
  );
});

// (Ende only.) The init dictionary is a MessageEventInit: its members are
// read in Web IDL order and converted to their types.
Deno.test(function messageEventInitIsConverted() {
  assertEquals(MessageEvent.length, 1);
  // ports is a sequence<MessagePort>: null isn't one.
  assertThrows(
    // deno-lint-ignore no-explicit-any
    () => new MessageEvent("message", { ports: null as any }),
    TypeError,
  );
  // deno-lint-ignore no-explicit-any
  assertThrows(() => new MessageEvent("message", 1 as any), TypeError);

  const stringish = { toString: () => "converted" };
  const event = new MessageEvent("message", {
    // origin is a USVString, lastEventId a DOMString.
    origin: "a\uD800b",
    lastEventId: "c\uD800d",
    // deno-lint-ignore no-explicit-any
    data: stringish as any,
  });
  assertStrictEquals(event.origin, "a�b");
  assertStrictEquals(event.lastEventId, "c\uD800d");
  assertStrictEquals(event.data, stringish);
  assertStrictEquals(
    // deno-lint-ignore no-explicit-any
    new MessageEvent("message", { origin: stringish as any }).origin,
    "converted",
  );
  assertThrows(
    // deno-lint-ignore no-explicit-any
    () => new MessageEvent("message", { lastEventId: Symbol() as any }),
    TypeError,
  );

  // Each event has its own ports array.
  assert(new MessageEvent("message").ports !== new MessageEvent("x").ports);
});

Deno.test(function messageEventInitMemberOrder() {
  const read: string[] = [];
  const init = new Proxy({}, {
    get(_target, key) {
      if (typeof key === "string") read.push(key);
      return undefined;
    },
  });
  new MessageEvent("message", init);
  assertEquals(read, [
    "bubbles",
    "cancelable",
    "composed",
    "data",
    "lastEventId",
    "origin",
    "ports",
    "source",
  ]);
});

Deno.test(function initMessageEventInitializesTheEvent() {
  const init = MessageEvent.prototype.initMessageEvent;
  assertEquals(typeof init, "function");
  assertEquals(init.length, 1);
  assertEquals(
    Object.getOwnPropertyDescriptor(MessageEvent.prototype, "initMessageEvent")
      ?.enumerable,
    true,
  );
  assertThrows(() => init.call(new Event("x"), "x"), TypeError);

  const event = new MessageEvent("before", {
    cancelable: true,
    data: 1,
    origin: "o",
    lastEventId: "l",
  });
  event.preventDefault();
  assertEquals(event.defaultPrevented, true);
  // deno-lint-ignore no-explicit-any
  assertThrows(() => (event as any).initMessageEvent(), TypeError);

  // Defaults.
  const oldPorts = event.ports;
  event.initMessageEvent("after");
  assertEquals(event.type, "after");
  assertEquals(event.bubbles, false);
  assertEquals(event.cancelable, false);
  assertEquals(event.defaultPrevented, false);
  assertEquals(event.isTrusted, false);
  assertStrictEquals(event.data, null);
  assertStrictEquals(event.origin, "");
  assertStrictEquals(event.lastEventId, "");
  assertStrictEquals(event.source, null);
  assertEquals(event.ports, []);
  assert(Object.isFrozen(event.ports));
  assert(event.ports !== oldPorts);

  const channel = new MessageChannel();
  try {
    event.initMessageEvent(
      "again",
      true,
      true,
      "data",
      "a\uD800b",
      "id",
      channel.port1,
      [channel.port2],
    );
    assertEquals(event.type, "again");
    assertEquals(event.bubbles, true);
    assertEquals(event.cancelable, true);
    assertEquals(event.data, "data");
    assertEquals(event.origin, "a�b");
    assertEquals(event.lastEventId, "id");
    assertStrictEquals(event.source, channel.port1);
    assertEquals(event.ports, [channel.port2]);
    assert(Object.isFrozen(event.ports));
  } finally {
    channel.port1.close();
    channel.port2.close();
  }

  assertThrows(
    () =>
      event.initMessageEvent(
        "x",
        false,
        false,
        null,
        "",
        "",
        null,
        // deno-lint-ignore no-explicit-any
        null as any,
      ),
    TypeError,
  );
  // The failed call changed nothing.
  assertEquals(event.type, "again");
});

Deno.test(function initMessageEventDoesNothingWhileDispatching() {
  const target = new EventTarget();
  const event = new MessageEvent("message", { data: 1 });
  target.addEventListener("message", () => {
    event.initMessageEvent("other", true, true, 2);
  });
  target.dispatchEvent(event);
  assertEquals(event.type, "message");
  assertEquals(event.bubbles, false);
  assertEquals(event.data, 1);

  // After the dispatch it initializes again, and clears the target.
  event.initMessageEvent("other", false, false, 2);
  assertEquals(event.type, "other");
  assertEquals(event.data, 2);
  assertStrictEquals(event.target, null);
});
