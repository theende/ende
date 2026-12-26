/// <reference types="./client.d.ts" />
import type { ViteHotContext } from "./hot.d.ts";

const hot: ViteHotContext | undefined = import.meta.hot;
// Only Vite's type has this event.
import.meta.hot?.on("vite:ws:connect", (event) => event.webSocket.close());
// Libraries written for either type work with it.
const ours: Ende.HotContext | undefined = hot;
console.log(ours);
