// Test-only browser push service (kn-dev spec p6/14 R16). The admin port makes subscriptions as a
// browser would, holds their private halves, and scripts and reports each one's messages. The
// HTTPS port takes what kn-notify sends: it checks the VAPID signature (RFC 8292), decrypts the
// body (RFC 8188, RFC 8291) and answers as scripted. No dependency.
import {
  createDecipheriv, createECDH, createPublicKey, hkdfSync, randomBytes, verify,
} from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createServer as createHttp } from 'node:http';
import { createServer as createHttps } from 'node:https';
import { pathToFileURL } from 'node:url';

export const ORIGIN = 'https://push.stand-in.test';
const ANSWERS = new Set([201, 404, 410, 429, 503]);
const MAX_BODY = 4096;

const decode = (text) => Buffer.from(text, 'base64url');
const encode = (bytes) => Buffer.from(bytes).toString('base64url');
const hkdf = (salt, key, info, length) => Buffer.from(hkdfSync('sha256', key, salt, info, length));

function reply(response, status, body, headers = {}) {
  response.writeHead(status, { 'content-type': 'application/json', ...headers });
  response.end(body === undefined ? undefined : JSON.stringify(body));
}

async function read(request, limit) {
  const chunks = [];
  let size = 0;
  for await (const chunk of request) {
    size += chunk.length;
    if (size > limit) throw new Error('request too large');
    chunks.push(chunk);
  }
  return Buffer.concat(chunks);
}

/** RFC 8188's one record under RFC 8291's keys: the plaintext, or a throw. */
export function decrypt(body, subscription) {
  const salt = body.subarray(0, 16);
  const keyLength = body[20];
  if (body.readUInt32BE(16) < 18 || keyLength !== 65) throw new Error('bad header');
  const sender = body.subarray(21, 21 + keyLength);
  const record = body.subarray(21 + keyLength);
  const shared = subscription.ecdh.computeSecret(sender);
  const info = Buffer.concat([Buffer.from('WebPush: info\0'), subscription.ecdh.getPublicKey(), sender]);
  const ikm = hkdf(subscription.auth, shared, info, 32);
  const key = hkdf(salt, ikm, Buffer.from('Content-Encoding: aes128gcm\0'), 16);
  const nonce = hkdf(salt, ikm, Buffer.from('Content-Encoding: nonce\0'), 12);
  const opener = createDecipheriv('aes-128-gcm', key, nonce);
  opener.setAuthTag(record.subarray(-16));
  const padded = Buffer.concat([opener.update(record.subarray(0, -16)), opener.final()]);
  const end = padded.lastIndexOf(2);
  if (end < 0 || padded.subarray(end + 1).some((byte) => byte !== 0)) throw new Error('bad padding');
  return padded.subarray(0, end);
}

/** RFC 8292: the verified claims and the key, or null. */
export function vapid(header, now = Date.now()) {
  const found = /^vapid t=([\w-]+)\.([\w-]+)\.([\w-]+), k=([\w-]{87})$/.exec(header ?? '');
  if (!found) return null;
  const [, head, claims, signature, key] = found;
  const point = decode(key);
  const publicKey = createPublicKey({
    format: 'jwk',
    key: { kty: 'EC', crv: 'P-256', x: encode(point.subarray(1, 33)), y: encode(point.subarray(33)) },
  });
  const signed = verify('sha256', Buffer.from(`${head}.${claims}`),
    { key: publicKey, dsaEncoding: 'ieee-p1363' }, decode(signature));
  const { aud, exp, sub } = JSON.parse(decode(claims));
  const seconds = now / 1000;
  if (!signed || JSON.parse(decode(head)).alg !== 'ES256' || aud !== ORIGIN ||
    exp <= seconds || exp > seconds + 86_400 || typeof sub !== 'string') return null;
  return { aud, exp, sub, key };
}

export function createStandIn() {
  const subscriptions = new Map();
  const refused = [];

  const admin = createHttp((request, response) => {
    (async () => {
      const path = new URL(request.url, 'http://localhost').pathname;
      if (request.method === 'GET' && path === '/_admin/health') return reply(response, 200, { ok: true });
      if (request.method === 'GET' && path === '/_admin/refused') return reply(response, 200, { refused });
      if (request.method === 'POST' && path === '/_admin/subscriptions') {
        const ecdh = createECDH('prime256v1');
        ecdh.generateKeys();
        const id = encode(randomBytes(32));
        const auth = randomBytes(16);
        subscriptions.set(id, { ecdh, auth, status: 201, times: 0, retryAfter: null, delayMs: 0, messages: [] });
        return reply(response, 201, {
          id,
          subscription: { endpoint: `${ORIGIN}/push/${id}`, p256dh: encode(ecdh.getPublicKey()), auth: encode(auth) },
        });
      }
      const id = /^\/_admin\/subscriptions\/([\w-]{43})$/.exec(path)?.[1];
      const subscription = id && subscriptions.get(id);
      if (!subscription) return reply(response, 404, { error: 'unknown subscription' });
      if (request.method === 'GET') return reply(response, 200, { messages: subscription.messages });
      if (request.method === 'PUT') {
        // `times` 0 answers `status` always; n answers it n times, then 201.
        // `delayMs` holds each scripted answer back after the message is recorded.
        const { status, times = 0, retryAfter = null, delayMs = 0 } = JSON.parse(await read(request, 4096));
        if (!ANSWERS.has(status) || !Number.isInteger(times) || times < 0 ||
          !Number.isInteger(delayMs) || delayMs < 0 || delayMs > 5000 ||
          (retryAfter !== null && !Number.isInteger(retryAfter))) {
          return reply(response, 400, { error: 'invalid script' });
        }
        Object.assign(subscription, { status, times, retryAfter, delayMs });
        return reply(response, 200, { ok: true });
      }
      return reply(response, 405, { error: 'unsupported method' });
    })().catch(() => reply(response, 400, { error: 'invalid request' }));
  });

  const cert = (file) => readFileSync(new URL(`./certs/${file}.test-only.pem`, import.meta.url));
  const service = createHttps({ key: cert('push-stand-in-key'), cert: cert('push-stand-in') }, (request, response) => {
    const refuse = (status, reason) => {
      refused.push({ path: request.url, status, reason });
      return reply(response, status);
    };
    (async () => {
      const id = /^\/push\/([\w-]{43})$/.exec(request.url)?.[1];
      const subscription = id && subscriptions.get(id);
      const body = await read(request, MAX_BODY).catch(() => null);
      if (request.method !== 'POST' || !subscription) return refuse(404, 'unknown subscription');
      if (body === null) return refuse(413, 'too large');
      const { headers } = request;
      const signer = vapid(headers.authorization);
      if (!signer) return refuse(403, 'bad VAPID signature');
      if (!/^\d+$/.test(headers.ttl ?? '')) return refuse(400, 'no TTL');
      if (headers['content-encoding'] !== 'aes128gcm') return refuse(415, 'bad encoding');
      const payload = JSON.parse(decrypt(body, subscription));
      let { status } = subscription;
      const wait = status === 201 ? 0 : subscription.delayMs;
      if (status !== 201 && subscription.times > 0) {
        subscription.times -= 1;
        if (subscription.times === 0) subscription.status = 201;
      }
      subscription.messages.push({
        status, ttl: Number(headers.ttl), topic: headers.topic ?? null, vapid: signer, payload,
      });
      const retry = status !== 201 && subscription.retryAfter !== null
        ? { 'retry-after': String(subscription.retryAfter) } : {};
      if (wait > 0) await new Promise((resolve) => setTimeout(resolve, wait));
      return reply(response, status, undefined, retry);
    })().catch(() => refuse(400, 'body does not decrypt'));
  });

  return { admin, service };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { admin, service } = createStandIn();
  admin.listen(Number(process.env.PUSH_ADMIN_PORT ?? 8080), '0.0.0.0');
  service.listen(Number(process.env.PUSH_SERVICE_PORT ?? 443), '0.0.0.0');
}
