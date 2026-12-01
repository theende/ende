// Copyright 2018-2026 the Deno authors. MIT license.
const addr = Deno.args[1] || "localhost:4555";

function proxyServer() {
  const [hostname, p] = addr.split(":");
  const port = parseInt(p ?? 4555);
  Deno.serve({ hostname, port }, handler);
}

// (Ende only.) A name that doesn't resolve, so only this proxy can serve
// it (from localhost). It stands for a host that isn't this machine.
const PROXIED = "proxied.invalid";

async function handler(req: Request): Promise<Response> {
  console.log(`Proxy request to: ${req.url}`);
  const headers = new Headers(req.headers);
  const proxyAuthorization = headers.get("proxy-authorization");
  if (proxyAuthorization) {
    console.log(`proxy-authorization: ${proxyAuthorization}`);
    headers.delete("proxy-authorization");
  }
  // (Ende only.) An auth token that reached the proxy.
  const authorization = headers.get("authorization");
  if (authorization) {
    console.log(`authorization: ${authorization}`);
  }
  const url = new URL(req.url);
  if (url.hostname === PROXIED) {
    url.hostname = "localhost";
  }
  const resp = await fetch(url, {
    method: req.method,
    headers: headers,
  });
  return new Response(await resp.bytes(), {
    status: resp.status,
    headers: resp.headers,
  });
}

// (Ende only.) The request went direct, not through the proxy: the name
// doesn't resolve, which the proxy would have served.
function assertWentDirect(output: Deno.CommandOutput) {
  const stderr = new TextDecoder().decode(output.stderr);
  if (output.code === 0 || !stderr.includes("dns error")) {
    console.error("STDOUT", new TextDecoder().decode(output.stdout));
    console.error("STDERR", stderr);
    throw new Error("Expected the request to go direct and fail to resolve");
  }
}

function assertSuccessOutput(output: Deno.CommandOutput) {
  if (output.code !== 0) {
    console.error("STDOUT", new TextDecoder().decode(output.stdout));
    console.error("STDERR", new TextDecoder().decode(output.stderr));
    throw new Error(`Expected exit code 0, was ${output.code}`);
  }
}

// (Ende only.) proxy_client.ts fetches from localhost, so not through the
// proxy; proxied_client.ts from another host, so through it.
async function testFetch() {
  for (const client of ["proxy_client.ts", "proxied_client.ts"]) {
    const output = await new Deno.Command(Deno.execPath(), {
      args: [
        "run",
        "--quiet",
        "--reload",
        "--allow-net",
        client,
      ],
      env: {
        HTTP_PROXY: `http://${addr}`,
      },
    }).output();

    assertSuccessOutput(output);
  }
}

// (Ende only.) A proxy from the environment isn't used for this machine
// (localhost, a name under it, a loopback IP), as in browsers, so an auth
// token for it doesn't reach the proxy. It's used for other hosts.
async function testModuleDownload() {
  for (const host of ["localhost", "app.localhost", "127.0.0.1", PROXIED]) {
    const output = await new Deno.Command(Deno.execPath(), {
      args: [
        "cache",
        "--reload",
        "--quiet",
        `--allow-import=${host}:4545`,
        `http://${host}:4545/run/045_mod.ts`,
      ],
      env: {
        HTTP_PROXY: `http://${addr}`,
        ENDE_AUTH_TOKENS: `tok@${host}:4545`,
      },
    }).output();

    assertSuccessOutput(output);
  }
}

// (Ende only.) This machine never goes through a proxy from the
// environment, so NO_PROXY names another host, which then goes direct.
async function testFetchNoProxy() {
  const output = await new Deno.Command(Deno.execPath(), {
    args: [
      "run",
      "--quiet",
      "--reload",
      "--allow-net",
      "proxied_client.ts",
    ],
    env: {
      HTTP_PROXY: `http://${addr}`,
      NO_PROXY: PROXIED,
    },
  }).output();

  assertWentDirect(output);
}

async function testModuleDownloadNoProxy() {
  const output = await new Deno.Command(Deno.execPath(), {
    args: [
      "cache",
      "--reload",
      "--quiet",
      `--allow-import=${PROXIED}:4545`,
      `http://${PROXIED}:4545/run/045_mod.ts`,
    ],
    env: {
      HTTP_PROXY: `http://${addr}`,
      NO_PROXY: PROXIED,
    },
  }).output();

  assertWentDirect(output);
}

async function testFetchProgrammaticProxy() {
  const output = await new Deno.Command(Deno.execPath(), {
    args: [
      "run",
      "--quiet",
      "--reload",
      "--allow-net=localhost:4545,localhost:4555",
      "programmatic_proxy_client.ts",
    ],
  }).output();

  assertSuccessOutput(output);
}

proxyServer();
await testFetch();
await testModuleDownload();
await testFetchNoProxy();
await testModuleDownloadNoProxy();
await testFetchProgrammaticProxy();
Deno.exit(0);
