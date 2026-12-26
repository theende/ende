export const count = 1;

if (import.meta.hot) {
  const hot: Ende.HotContext = import.meta.hot;

  hot.accept();
  hot.accept((mod) => {
    const kind: "Module" | undefined = mod?.[Symbol.toStringTag];
    console.log(kind, mod?.count);
  });
  hot.accept("./a.ts", (mod) => mod?.run());
  hot.accept(["./a.ts", "./b.ts"], ([a, b]) => {
    a?.run();
    b?.run();
  });
  hot.accept(["./a.ts"] as const, (mods) => console.log(mods.length));

  hot.acceptExports("count");
  hot.acceptExports(["count"], (mod) => mod?.count);
  hot.dispose((data) => data.count = count);
  hot.dispose(async (data) => await data.server.shutdown());
  hot.prune(() => {});
  hot.invalidate();
  hot.invalidate("message");
  hot.send("my:event", { a: 1 });

  hot.on("vite:beforeUpdate", (event) => {
    const paths: string[] = event.updates.map((update) => update.path);
    console.log(paths);
  });
  const onError = (event: Ende.HotEventMap["vite:error"]) =>
    console.log(event.err.message.length);
  hot.on("vite:error", onError);
  hot.off("vite:error", onError);
  hot.on("my:event", (data) => console.log(data.anything));
}
