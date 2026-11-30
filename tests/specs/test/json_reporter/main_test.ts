Ende.test("passes", () => {
  console.log("output goes to stderr");
});

Ende.test("fails", () => {
  throw new Error("boom");
});

Ende.test({ name: "ignored", ignore: true, fn() {} });

Ende.test("has steps", async (t) => {
  await t.step("step one", () => {});
});
