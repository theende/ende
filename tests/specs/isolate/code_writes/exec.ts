import { chmod, writeExecutable } from "./vendor/granted/mod.ts";
import { writeExecutable as writeExecutableThrough } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// Nor does a sandbox make a file executable outside its own folder.
await show("chmod +x data2/run.sh", () => chmod("data2/run.sh", 0o755));
await show(
  "write data2/run2.sh with mode 755",
  () => writeExecutable("data2/run2.sh"),
);
await show(
  "write run3.sh through a root with mode 755",
  async () =>
    writeExecutableThrough(
      await Ende.openRoot("data", { write: true }),
      "run3.sh",
    ),
);
await show(
  "chmod +x its own tool.sh",
  () => chmod("vendor/granted/tool.sh", 0o755),
);
