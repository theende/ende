import type { Stats } from "node:fs";
import fs = require("node:fs");
const stats: Stats = fs.statSync(".");
console.log(stats.isDirectory());
