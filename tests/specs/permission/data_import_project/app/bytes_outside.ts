import bytes from "../outside/secret.txt" with { type: "bytes" };
console.log(new TextDecoder().decode(bytes).trim());
