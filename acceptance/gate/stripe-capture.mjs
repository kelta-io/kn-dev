// P6.16's test-only Stripe request recorder. The gate runner starts this alongside its
// loopback on the private stack network. It forwards only kn-billing's four Stripe API
// operations to stripe-mock. It never forwards to Stripe or accepts an upstream from a request.
// The loopback-only evidence endpoint carries only return URL fields and a digest of an
// idempotency key (no auth headers, customer/member/tenant metadata or other form values).
import { createHash } from "node:crypto";
import http from "node:http";

const SESSION_PATHS = new Set(["/v1/checkout/sessions", "/v1/billing_portal/sessions"]);
const BODY_LIMIT = 1024 * 1024;
const RECORD_LIMIT = 1024;
const URL_LIMIT = 4096;
const IDEMPOTENCY_LIMIT = 128;

const digest = (value) => createHash("sha256").update(value).digest("hex");

function jsonReply(status, value) {
  return { status, type: "application/json", body: Buffer.from(JSON.stringify(value)) };
}

function send(response, answer) {
  response.writeHead(answer.status, { "Content-Type": answer.type, "Content-Length": answer.body.length });
  response.end(answer.body);
}

async function readBody(stream) {
  const chunks = [];
  let length = 0;
  for await (const chunk of stream) {
    const bytes = Buffer.from(chunk);
    length += bytes.length;
    if (length > BODY_LIMIT) throw new Error("fixture body limit");
    chunks.push(bytes);
  }
  return Buffer.concat(chunks);
}

function operationAllowed(method, path) {
  return (method === "POST" && SESSION_PATHS.has(path))
    || (method === "GET" && /^\/v1\/(prices|subscriptions)\/[A-Za-z0-9_-]+$/.test(path));
}

function callerHeaders(request) {
  const headers = {};
  for (const key of ["authorization", "content-type", "stripe-version", "idempotency-key", "accept"]) {
    const value = request.headers[key];
    if (typeof value === "string") headers[key] = value;
  }
  return headers;
}

async function forward(request, target, body) {
  const response = await fetch(target, {
    method: request.method,
    headers: callerHeaders(request),
    ...(request.method === "POST" ? { body } : {}),
    redirect: "manual",
    signal: AbortSignal.timeout(20_000),
  });
  return {
    status: response.status,
    type: response.headers.get("content-type") ?? "application/json",
    body: await readBody(response.body ?? []),
  };
}

// stripe-mock's successful portal response uses a canned dev.stripe.me URL with a literal
// session-secret placeholder. The armed P6.16 fixture needs the normal provider answer shape
// so that Core can exercise its unchanged billing.stripe.com allowlist and the suite can
// assert the captured return URL. Only this exact canned response gets a synthetic URL.
function portalFixtureAnswer(answer) {
  if (answer.status < 200 || answer.status >= 300 || !answer.type.startsWith("application/json")) return answer;
  try {
    const session = JSON.parse(answer.body.toString("utf8"));
    if (session?.object !== "billing_portal.session" || typeof session.id !== "string"
      || !/^bps_[A-Za-z0-9_]+$/.test(session.id) || typeof session.url !== "string") return answer;
    const url = new URL(session.url);
    if (url.protocol !== "https:" || !url.hostname.endsWith(".dev.stripe.me")
      || url.username || url.password || url.port || url.search || url.hash
      || !["/session/{SESSION_SECRET}", "/session/%7BSESSION_SECRET%7D"].includes(url.pathname)) return answer;
    return jsonReply(answer.status, { ...session, url: "https://billing.stripe.com/p/session/kn-gate-fixture" });
  } catch {
    return answer;
  }
}

/** Start the test proxy. The CLI caller uses the fixed stripe-mock origin; unit tests may
 * supply an isolated HTTP stand-in to verify forwarding, capture and idempotency. */
export async function startStripeCapture({ upstream = "http://stripe-mock:12111", host = "0.0.0.0", port = 12112 } = {}) {
  const base = new URL(upstream);
  const records = [];
  const idempotency = new Map();
  let sequence = 0;
  let active = false;

  // The upstream Stripe mock is stateless. Model its idempotency contract at the test
  // proxy for checkout only: equivalent requests share one result, changed parameters
  // with the same account/key conflict, including simultaneous first attempts.
  async function checkout(request, target, body, key) {
    const accountKey = digest((request.headers.authorization ?? "") + "\0" + key);
    const bodyHash = digest(body);
    const prior = idempotency.get(accountKey);
    if (prior) {
      if (prior.bodyHash !== bodyHash) {
        return { forwarded: false, answer: jsonReply(400, { error: { type: "idempotency_error", code: "idempotency_key_in_use" } }) };
      }
      return { forwarded: false, answer: await prior.answer };
    }
    // A test capacity error cannot silently drop the first session's idempotency evidence.
    if (idempotency.size >= IDEMPOTENCY_LIMIT) {
      return { forwarded: false, answer: jsonReply(503, { error: { type: "fixture_capacity" } }) };
    }
    const answer = forward(request, target, body).catch(() => jsonReply(502, { error: { type: "fixture_upstream" } }));
    idempotency.set(accountKey, { bodyHash, answer });
    return { forwarded: true, answer: await answer };
  }

  const server = http.createServer(async (request, response) => {
    try {
      // Only the suite running in this same runner may inspect or reset fixture evidence.
      if (request.url === "/_stripe-capture/records" || request.url === "/_stripe-capture/health") {
        if (!["127.0.0.1", "::1", "::ffff:127.0.0.1"].includes(request.socket.remoteAddress)) {
          send(response, jsonReply(403, {}));
          return;
        }
        if (request.url.endsWith("/health") && request.method === "GET") {
          send(response, jsonReply(200, { ready: true }));
        } else if (request.url.endsWith("/records") && request.method === "GET") {
          send(response, jsonReply(200, { records }));
        } else if (request.url.endsWith("/records") && ["POST", "DELETE"].includes(request.method)) {
          records.length = 0;
          idempotency.clear();
          // Other Phase 6+ groups are transparent passthrough. Only the P6.16 suite records
          // and emulates checkout idempotency, between its loopback arm/disarm requests.
          active = request.method === "POST";
          send(response, jsonReply(200, { records }));
        } else {
          send(response, jsonReply(405, {}));
        }
        return;
      }

      // No absolute, scheme-relative or encoded-authority URL can leave the fixed mock.
      const raw = request.url ?? "/";
      const target = new URL(raw, base);
      if (!raw.startsWith("/") || raw.startsWith("//") || raw.includes("\\")
        || target.origin !== base.origin || target.search || target.hash || !operationAllowed(request.method, target.pathname)) {
        send(response, jsonReply(404, {}));
        return;
      }
      const body = await readBody(request);
      if (!active || !SESSION_PATHS.has(target.pathname)) {
        send(response, await forward(request, target, body));
        return;
      }
      const form = new URLSearchParams(body.toString("utf8"));
      if (["success_url", "cancel_url", "return_url"].some((field) => (form.get(field)?.length ?? 0) > URL_LIMIT)) {
        send(response, jsonReply(400, { error: { type: "fixture_url_limit" } }));
        return;
      }
      const key = request.headers["idempotency-key"];
      const keyText = typeof key === "string" ? key : null;
      const result = target.pathname === "/v1/checkout/sessions" && keyText !== null
        ? await checkout(request, target, body, keyText)
        : { forwarded: true, answer: await forward(request, target, body) };
      records.push({
        sequence: ++sequence,
        path: target.pathname,
        successUrl: form.get("success_url"),
        cancelUrl: form.get("cancel_url"),
        returnUrl: form.get("return_url"),
        idempotencyKeyDigest: keyText === null ? null : digest(keyText),
        forwarded: result.forwarded,
        status: result.answer.status,
      });
      if (records.length > RECORD_LIMIT) records.shift();
      send(response, target.pathname === "/v1/billing_portal/sessions"
        ? portalFixtureAnswer(result.answer) : result.answer);
    } catch {
      // Never log request URLs, headers, body values or an upstream response on error.
      if (!response.headersSent) send(response, jsonReply(502, { error: { type: "fixture_upstream" } }));
      else response.destroy();
    }
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, host, resolve);
  });
  return server;
}
