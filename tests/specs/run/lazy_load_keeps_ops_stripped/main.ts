import { opsAddedByLazyLoad, report } from "./ops_added_by_lazy_load.ts";

report("main", opsAddedByLazyLoad());

const worker = new Worker(
  `data:application/javascript,${
    encodeURIComponent(`postMessage((${opsAddedByLazyLoad})());`)
  }`,
  { type: "module" },
);
report(
  "worker",
  await new Promise((resolve) => {
    worker.onmessage = (event) => resolve(event.data);
  }),
);
worker.terminate();
