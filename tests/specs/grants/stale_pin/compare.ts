const before = Ende.readTextFileSync("lock.before");
const after = Ende.readTextFileSync("ende.lock");
console.log(before === after ? "ende.lock unchanged" : "ende.lock changed");
