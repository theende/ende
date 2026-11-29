// A hostile sandbox answers its own load request (id 0) before the real
// reply, with an export whose description isn't a string.
postMessage({
  reply: 0,
  ok: true,
  value: [["evil", "unsupported", { toString: 1 }]],
});

export function f() {
  return "real f";
}
