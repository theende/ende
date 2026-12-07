// A missing module outside the project folder, imported dynamically with
// no read access: reported as missing, as without the project folder.
try {
  await import("../outside/missing.js");
} catch (err) {
  console.log(err.message.split("\n")[0]);
}
