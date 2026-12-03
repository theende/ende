import text from "../outside/secret.txt" with { type: "text" };

Deno.test("outside", () => {
  console.log(text.trim());
});
