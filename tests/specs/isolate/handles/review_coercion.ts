// deno-lint-ignore-file no-explicit-any
import { price, shadows } from "./vendor/none/review.ts";

// Names Object.prototype or Function.prototype already have, and toJSON,
// are never a handle's methods, so coercion stays in the app: an honest
// class's toString, valueOf and toJSON are left off its handle.
const money: any = await price();
console.log(
  JSON.stringify(money),
  `${money}`,
  money + 1,
  typeof money.toJSON,
  money.toString === Object.prototype.toString,
  await money.format(),
);
// Even when a sandbox lists them by hand.
const { inner, cls }: any = await shadows();
console.log(
  inner.toString === Object.prototype.toString,
  inner.valueOf === Object.prototype.valueOf,
  inner.hasOwnProperty === Object.prototype.hasOwnProperty,
  inner.toLocaleString === Object.prototype.toLocaleString,
  inner.constructor === Object,
  Object.getPrototypeOf(inner) === Object.prototype,
  typeof inner.toJSON,
  typeof inner.describe,
);
console.log(
  cls.call === Function.prototype.call,
  cls.apply === Function.prototype.apply,
  cls.bind === Function.prototype.bind,
  cls.toString === Function.prototype.toString,
  typeof cls.make,
);
console.log(JSON.stringify(inner), String(inner));
await new Promise((resolve) => setTimeout(resolve, 100));
console.log("app alive");
