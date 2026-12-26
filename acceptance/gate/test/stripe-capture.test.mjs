import assert from "node:assert/strict";
import http from "node:http";
import { test } from "node:test";
import { startStripeCapture } from "../stripe-capture.mjs";

async function fixture(t) {
  const upstreamRequests = [];
  const mock = http.createServer(async (request, response) => {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    upstreamRequests.push({ path: request.url, authorization: request.headers.authorization, body: Buffer.concat(chunks).toString() });
    response.writeHead(200, { "Content-Type": "application/json" });
    response.end(JSON.stringify({ id: "cs_fixture", url: "https://checkout.stripe.com/test" }));
  });
  await new Promise((resolve) => mock.listen(0, "127.0.0.1", resolve));
  const proxy = await startStripeCapture({ upstream: `http://127.0.0.1:${mock.address().port}`, host: "127.0.0.1", port: 0 });
  t.after(() => {
    proxy.close();
    mock.close();
  });
  const base = `http://127.0.0.1:${proxy.address().port}`;
  async function api(path, options) {
    return fetch(base + path, options);
  }
  async function records() {
    return (await (await api("/_stripe-capture/records")).json()).records;
  }
  function arm() { return api("/_stripe-capture/records", { method: "POST" }); }
  function disarm() { return api("/_stripe-capture/records", { method: "DELETE" }); }
  async function checkout(key, successUrl = "https://customer.example/paid") {
    return api("/v1/checkout/sessions", {
      method: "POST",
      headers: { Authorization: "Bearer synthetic-test-credential", "Idempotency-Key": key, "Content-Type": "application/x-www-form-urlencoded" },
      body: new URLSearchParams({
        success_url: successUrl,
        cancel_url: "https://customer.example/cancelled",
        "metadata[knTenantId]": "synthetic-tenant-not-for-capture",
        client_reference_id: "synthetic-member-not-for-capture",
      }),
    });
  }
  return { upstreamRequests, api, arm, disarm, records, checkout };
}

test("transparent passthrough unless explicitly armed", async (t) => {
  const f = await fixture(t);
  assert.equal((await f.checkout("one")).status, 200);
  assert.equal((await f.checkout("one")).status, 200);
  assert.deepEqual(await f.records(), []);
  assert.equal(f.upstreamRequests.length, 2);
  assert.equal(f.upstreamRequests[0].authorization, "Bearer synthetic-test-credential");
  assert.equal((await f.api("/v1/prices/price_fixture")).status, 200);
  assert.equal(f.upstreamRequests.length, 3);
  assert.equal((await f.api("/outside-stripe")).status, 404);
  assert.equal(f.upstreamRequests.length, 3);
});

test("captures exact return fields without raw credentials or metadata and deduplicates checkout", async (t) => {
  const f = await fixture(t);
  assert.equal((await f.arm()).status, 200);
  const [first, repeat] = await Promise.all([f.checkout("same-key"), f.checkout("same-key")]);
  assert.equal(first.status, 200);
  assert.deepEqual(await first.json(), await repeat.json());
  assert.equal(f.upstreamRequests.length, 1);
  const conflict = await f.checkout("same-key", "https://customer.example/other");
  assert.equal(conflict.status, 400);
  assert.equal((await conflict.json()).error.type, "idempotency_error");
  assert.equal(f.upstreamRequests.length, 1);
  const portal = await f.api("/v1/billing_portal/sessions", {
    method: "POST",
    headers: { Authorization: "Bearer synthetic-test-credential", "Content-Type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ return_url: "https://customer.example/billing", customer: "synthetic-customer-not-for-capture" }),
  });
  assert.equal(portal.status, 200);
  const records = await f.records();
  assert.equal(records.length, 4);
  assert.deepEqual(records.slice(0, 3).map((record) => record.forwarded).sort(), [false, false, true]);
  assert.equal(records[0].successUrl, "https://customer.example/paid");
  assert.equal(records[0].cancelUrl, "https://customer.example/cancelled");
  assert.match(records[0].idempotencyKeyDigest, /^[a-f0-9]{64}$/);
  assert.equal(records[1].idempotencyKeyDigest, records[0].idempotencyKeyDigest);
  assert.equal(records[2].idempotencyKeyDigest, records[0].idempotencyKeyDigest);
  assert.equal(records[2].successUrl, "https://customer.example/other");
  assert.equal(records[3].returnUrl, "https://customer.example/billing");
  const evidence = JSON.stringify(records);
  for (const value of ["synthetic-test-credential", "synthetic-tenant-not-for-capture", "synthetic-member-not-for-capture", "synthetic-customer-not-for-capture", "same-key"]) {
    assert.ok(!evidence.includes(value));
  }
  assert.equal((await f.disarm()).status, 200);
  assert.deepEqual(await f.records(), []);
  assert.equal((await f.checkout("same-key")).status, 200);
  assert.equal(f.upstreamRequests.length, 3);
});
