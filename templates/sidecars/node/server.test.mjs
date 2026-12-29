// Tests for server.mjs: `node --test` in this folder.

import assert from "node:assert/strict";
import { createServer, request } from "node:http";
import { after, before, test } from "node:test";

import { handler, processText, refused, warmUp } from "./server.mjs";

let server;
let base;

before(async () => {
  await warmUp();
  server = createServer(handler);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  base = `http://127.0.0.1:${server.address().port}`;
});

after(() => server.close());

test("process upper-cases", async () => {
  assert.equal(await processText("abc"), "ABC");
});

test("health is ready", async () => {
  const r = await fetch(`${base}/health`);
  assert.deepEqual(await r.json(), { ready: true });
});

test("POST /process answers text", async () => {
  const r = await fetch(`${base}/process`, { method: "POST", body: "héllo" });
  assert.equal(r.status, 200);
  assert.equal(await r.text(), "HÉLLO");
});

/** The status and body of one request with these headers. fetch would not send Host. */
function send(method, path, headers) {
  return new Promise((resolve, reject) => {
    const req = request(`${base}${path}`, { method, headers }, (res) => {
      let body = "";
      res.setEncoding("utf8");
      res.on("data", (chunk) => (body += chunk));
      res.on("end", () => resolve({ status: res.statusCode, body }));
    });
    req.on("error", reject);
    req.end();
  });
}

test("refused lets a plain loopback request through", () => {
  for (const host of ["127.0.0.1:8700", "localhost:8700", "LOCALHOST:8700", "[::1]:8700"]) {
    assert.equal(refused({ host }, 8700), null, host);
  }
  const same = { host: "127.0.0.1:8700", origin: "http://localhost:8700", "sec-fetch-site": "same-origin" };
  assert.equal(refused(same, 8700), null);
  assert.equal(refused({ host: "127.0.0.1:8700", "sec-fetch-site": "none" }, 8700), null);
});

test("refused names a host that is not this sidecar", () => {
  const hosts = [undefined, "", "evil.example:8700", "127.0.0.1.evil.example:8700", "127.0.0.1", "127.0.0.1:9999"];
  for (const host of hosts) {
    assert.match(refused({ host }, 8700), /loopback only/, host);
  }
});

test("refused names a request from another site", () => {
  const extras = [
    { origin: "https://evil.example" },
    { origin: "null" },
    { origin: "http://127.0.0.1:9999" },
    { "sec-fetch-site": "cross-site" },
    { "sec-fetch-site": "same-site" },
  ];
  for (const extra of extras) {
    assert.equal(refused({ host: "127.0.0.1:8700", ...extra }, 8700), "cross-site request refused");
  }
});

test("a cross-site request gets 403", async () => {
  const port = server.address().port;
  const all = [{ Origin: "https://evil.example" }, { "Sec-Fetch-Site": "cross-site" }, { Host: `evil.example:${port}` }];
  for (const headers of all) {
    const r = await send("POST", "/process", headers);
    assert.equal(r.status, 403);
    assert.ok(JSON.parse(r.body).error);
  }
});

test("a same-origin request is answered", async () => {
  const r = await send("GET", "/health", { Origin: base, "Sec-Fetch-Site": "same-origin" });
  assert.equal(r.status, 200);
});
