const lazy = await import("./vendor/lazy/mod.ts");
console.log("imported", Object.keys(lazy).join(","));
console.log(await lazy.hello("dynamic"), await lazy.later("dynamic"));
