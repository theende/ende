import type { Stats } from "node:fs";
const fs = require("node:fs");
const stats: Stats = fs.statSync(".");
module.exports = { isDirectory: stats.isDirectory() };
