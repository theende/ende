import { readData } from "https://localhost:5545/isolate/pkg";

console.log("pkg:", await readData());
