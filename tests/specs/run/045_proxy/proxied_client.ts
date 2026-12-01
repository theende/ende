// Copyright 2018-2026 the Deno authors. MIT license.
// (Ende only.) Not this machine, so through the proxy.
const res = await fetch("http://proxied.invalid:4545/run/045_mod.ts");
console.log(`Response http: ${await res.text()}`);
