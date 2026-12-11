const caCert = Deno.readTextFileSync("RootCA.pem");
const client = Deno.createHttpClient({ caCerts: [caCert] });
const text = await fetch("https://localhost:5545/cert/cafile_ts_fetch.ts.out", {
  client,
}).then((r) => r.text());
console.log(text.trimEnd());
client.close();
