// A classic worker's global object: its event handlers work when assigned
// unqualified in sloppy mode, and the WorkerGlobalScope members, including
// `importScripts`, are on WorkerGlobalScope.prototype.
const code = `
var log = [];
var hasOwn = Object.prototype.hasOwnProperty;

onerror = function (message, filename, lineno, colno, error) {
  log.push("onerror: " + error.message);
  return true;
};
onunhandledrejection = function (e) {
  log.push("onunhandledrejection: " + e.reason);
  e.preventDefault();
};
onmessageerror = function (e) {
  log.push("onmessageerror: " + e.type);
};
onmessage = function () {
  dispatchEvent(new MessageEvent("messageerror"));
  Promise.reject("rejected");
  setTimeout(function () {
    throw new Error("thrown");
  });
  setTimeout(function () {
    postMessage({
      log: log,
      onGlobal: ["onmessage", "onmessageerror", "postMessage", "close"].filter(
        function (name) {
          return hasOwn.call(self, name);
        },
      ),
      onWorkerGlobalScope: ["importScripts", "onerror", "setTimeout"].filter(
        function (name) {
          return !hasOwn.call(self, name) &&
            hasOwn.call(WorkerGlobalScope.prototype, name);
        },
      ),
    });
  }, 50);
};
`;
const url = URL.createObjectURL(new Blob([code], { type: "text/javascript" }));
const worker = new Worker(url, { type: "classic" });
URL.revokeObjectURL(url);
worker.onmessage = (e) => {
  console.log(JSON.stringify(e.data, null, 2));
  worker.terminate();
};
worker.postMessage("start");
