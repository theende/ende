// Writes the two rules in the other order.
Ende.writeTextFileSync(
  "ende.json",
  JSON.stringify({
    isolate: {
      "./vendor/a/b/": { permissions: [] },
      "./vendor/a/": { permissions: { read: ["./data"] } },
    },
  }),
);
