import { value } from "./config.ts";

Deno.test("entry import", () => {
  console.log(value);
});
