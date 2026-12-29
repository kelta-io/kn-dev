import assert from 'node:assert/strict';
import { createCipheriv, createECDH, generateKeyPairSync, hkdfSync, randomBytes, sign } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { request as https } from 'node:https';
import { after, before, test } from 'node:test';
import { ORIGIN, createStandIn, decrypt } from '../server.mjs';

const ca = readFileSync(new URL('../certs/root.test-only.pem', import.meta.url));
const b64 = (bytes) => Buffer.from(bytes).toString('base64url');
const hkdf = (salt, key, info, length) => Buffer.from(hkdfSync('sha256', key, salt, info, length));
let fixture, admin;
const listen = (server) => new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));

before(async () => {
  fixture = createStandIn();
  await Promise.all([listen(fixture.admin), listen(fixture.service)]);
  admin = `http://127.0.0.1:${fixture.admin.address().port}/_admin`;
});
after(() => {
  fixture.admin.close();
  fixture.service.close();
});

const subscribe = async () => (await fetch(`${admin}/subscriptions`, { method: 'POST' })).json();
const messages = async (id) => (await (await fetch(`${admin}/subscriptions/${id}`)).json()).messages;
const script = (id, controls) => fetch(`${admin}/subscriptions/${id}`, { method: 'PUT', body: JSON.stringify(controls) });

function encrypt(text, { p256dh, auth }) {
  const sender = createECDH('prime256v1');
  sender.generateKeys();
  const receiver = Buffer.from(p256dh, 'base64url');
  const salt = randomBytes(16);
  const info = Buffer.concat([Buffer.from('WebPush: info\0'), receiver, sender.getPublicKey()]);
  const ikm = hkdf(Buffer.from(auth, 'base64url'), sender.computeSecret(receiver), info, 32);
  const cipher = createCipheriv('aes-128-gcm', hkdf(salt, ikm, 'Content-Encoding: aes128gcm\0', 16),
    hkdf(salt, ikm, 'Content-Encoding: nonce\0', 12));
  const sealed = Buffer.concat([cipher.update(text), cipher.update(Buffer.from([2])), cipher.final(), cipher.getAuthTag()]);
  const size = Buffer.alloc(5);
  size.writeUInt32BE(4096);
  size[4] = 65;
  return Buffer.concat([salt, size, sender.getPublicKey(), sealed]);
}

const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
function authorization(claims = {}) {
  const { x, y } = publicKey.export({ format: 'jwk' });
  const point = Buffer.concat([Buffer.from([4]), Buffer.from(x, 'base64url'), Buffer.from(y, 'base64url')]);
  const input = [{ typ: 'JWT', alg: 'ES256' },
    { aud: ORIGIN, exp: Math.floor(Date.now() / 1000) + 600, sub: 'mailto:push@example.test', ...claims }]
    .map((part) => b64(JSON.stringify(part))).join('.');
  return `vapid t=${input}.${b64(sign('sha256', Buffer.from(input), { key: privateKey, dsaEncoding: 'ieee-p1363' }))}, k=${b64(point)}`;
}

function push(subscription, { headers = {}, body } = {}) {
  return new Promise((resolve, reject) => {
    const req = https({
      hostname: '127.0.0.1', port: fixture.service.address().port, servername: 'push.stand-in.test', ca,
      method: 'POST', path: new URL(subscription.endpoint).pathname,
      headers: { ttl: '60', 'content-encoding': 'aes128gcm', authorization: authorization(), ...headers },
    }, (response) => { response.resume(); response.on('end', () => resolve(response)); });
    req.on('error', reject);
    req.end(body ?? encrypt(JSON.stringify({ title: 'T' }), subscription));
  });
}

// RFC 8291 §5 and Appendix A.
test('decrypts the RFC 8291 example', () => {
  const ecdh = createECDH('prime256v1');
  ecdh.setPrivateKey(Buffer.from('q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94', 'base64url'));
  const body = Buffer.from('DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN', 'base64url');
  const auth = Buffer.from('BTBZMqHH6r4Tts7J_aSIgg', 'base64url');
  assert.equal(decrypt(body, { ecdh, auth }).toString(), 'When I grow up, I want to be a watermelon');
});

test('takes a message, checks it and reports it decrypted', async () => {
  const { id, subscription } = await subscribe();
  assert.equal((await push(subscription, { headers: { topic: 'abc' } })).statusCode, 201);
  const [message, ...rest] = await messages(id);
  assert.equal(rest.length, 0);
  assert.deepEqual({ ...message, vapid: message.vapid.sub },
    { status: 201, ttl: 60, topic: 'abc', vapid: 'mailto:push@example.test', payload: { title: 'T' } });
});

test('answers as scripted', async () => {
  const { id, subscription } = await subscribe();
  for (const status of [404, 410, 429, 503]) {
    assert.equal((await script(id, { status, times: 1, retryAfter: 2 })).status, 200);
    const answer = await push(subscription);
    assert.deepEqual([answer.statusCode, answer.headers['retry-after']], [status, '2']);
    assert.equal((await push(subscription)).statusCode, 201);
  }
  assert.equal((await script(id, { status: 500 })).status, 400);
});

test('refuses a bad signature, audience, body, encoding or endpoint', async () => {
  const { id, subscription } = await subscribe();
  const other = (await subscribe()).subscription;
  const forged = authorization().replace(/\.([\w-]{4})([\w-]+), k=/, (_, head, tail) => `.${head === 'AAAA' ? 'BBBB' : 'AAAA'}${tail}, k=`);
  assert.equal((await push(subscription, { headers: { authorization: forged } })).statusCode, 403);
  assert.equal((await push(subscription, { headers: { authorization: authorization({ aud: 'https://other.test' }) } })).statusCode, 403);
  assert.equal((await push(subscription, { headers: { ttl: 'soon' } })).statusCode, 400);
  assert.equal((await push(subscription, { headers: { 'content-encoding': 'aesgcm' } })).statusCode, 415);
  assert.equal((await push(subscription, { body: encrypt('{}', other) })).statusCode, 400);
  assert.equal((await push({ ...subscription, endpoint: `${ORIGIN}/push/${'A'.repeat(43)}` })).statusCode, 404);
  assert.deepEqual(await messages(id), []);
});
