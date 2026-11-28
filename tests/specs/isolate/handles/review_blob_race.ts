import { revoke, workerPlugin } from "./vendor/none/review.ts";

// A sandbox's blob: URL never runs in an app worker, even when the sandbox
// revokes it right after `new Worker` captured it, before the worker loads.
const type = Ende.args[0] === "classic" ? "classic" : "module";
const outcomes: string[] = [];
for (let i = 0; i < 5; i++) {
  const url = await workerPlugin();
  const outcome = new Promise<string>((resolve) => {
    let worker: Worker;
    try {
      worker = new Worker(url, { type });
    } catch {
      return resolve("refused");
    }
    worker.onmessage = (event) => {
      worker.terminate();
      resolve(`ran: ${event.data}`);
    };
    worker.onerror = (event) => {
      event.preventDefault();
      resolve("refused");
    };
  });
  await revoke(url);
  outcomes.push(await outcome);
}
console.log(type, outcomes.join(", "));
