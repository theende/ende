// Outside the workspace root.
import json from "../../outside/secret.json" with { type: "json" };
console.log(json.secret);
