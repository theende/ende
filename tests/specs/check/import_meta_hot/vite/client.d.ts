// Declares `hot` like `vite/client` does.
interface ImportMeta {
  url: string;

  readonly hot?: import("./hot.d.ts").ViteHotContext;
}
