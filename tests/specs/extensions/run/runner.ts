import { overwrite } from "extension:@acme/runner";

try {
  await overwrite("tool.sh");
} catch (e) {
  const error = e as Error;
  console.log(`${error.name}: ${error.message}`);
}
