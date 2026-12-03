// The project folder is the workspace root: a sibling member's data is in it.
import data from "../b/data.json" with { type: "json" };
console.log(data.sibling);
