import { write } from "./vendor/none/mod.ts";
import { show } from "./show.ts";

// A FIFO (or socket, or device) in a folder isn't opened to look into it:
// the folder is refused, naming it.
await show(
  "write root on fifo",
  async () => write(await Ende.openRoot("fifo", { write: true }), "note.txt"),
);
