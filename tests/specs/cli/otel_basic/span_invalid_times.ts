// Copyright 2018-2026 the Deno authors. MIT license.

import { trace } from "./otel_api.ts";

const tracer = trace.getTracer("example-tracer");

// Times that can't be represented fall back to now instead of aborting.
tracer.startActiveSpan("span", (span) => {
  span.addEvent("infinity", Infinity);
  span.addEvent("negative", -1);
  span.end(-1);
});

// A start time that can't be represented is a JS error, not an abort.
let threw = false;
try {
  tracer.startSpan("bad", { startTime: -5 });
} catch {
  threw = true;
}
console.log("startSpan threw:", threw);
