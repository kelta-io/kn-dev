// The module fixture's own checks (./module-fixture.mjs): `npm run test:helpers`, which the
// acceptance workflow runs. No stack: the fixture listens on loopback on a free port, and each
// check connects with the test-only CA and the server name `module-fixture`.
import assert from 'node:assert/strict';
import { randomBytes } from 'node:crypto';
import { request } from 'node:https';
import { after, before, describe, test } from 'node:test';

import { fixtureConfig, sha256Hex, startModuleFixture } from './module-fixture.mjs';

let fixture;

before(async () => {
  fixture = await startModuleFixture({ origin: 'https://module-fixture:8443', port: 0, bind: '127.0.0.1' });
});

after(async () => {
  await fixture.close();
});

/** One request to the fixture over TLS, checked against its CA and name. */
function get(urlPath, { method = 'GET', headers = {}, body } = {}) {
  return new Promise((resolve, reject) => {
    const req = request(
      { host: '127.0.0.1', port: fixture.port, path: urlPath, method, headers, servername: 'module-fixture', ca: fixture.caPem },
      (res) => {
        const chunks = [];
        res.on('data', (chunk) => chunks.push(chunk));
        res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks), at: Date.now() }));
        res.on('error', reject);
      },
    );
    req.on('error', reject);
    if (body !== undefined) req.write(body);
    req.end();
  });
}

/** One masked client frame (RFC 6455 §5.3). */
function clientFrame(opcode, payload) {
  const mask = randomBytes(4);
  const masked = Buffer.from(payload);
  for (let i = 0; i < masked.length; i += 1) masked[i] ^= mask[i % 4];
  return Buffer.concat([Buffer.from([0x80 | opcode, 0x80 | masked.length]), mask, masked]);
}

/** Opens a WebSocket to the fixture; resolves with the handshake's status, headers and socket. */
function openSocket(urlPath, protocols) {
  return new Promise((resolve, reject) => {
    const req = request({
      host: '127.0.0.1',
      port: fixture.port,
      path: urlPath,
      servername: 'module-fixture',
      ca: fixture.caPem,
      headers: {
        Connection: 'Upgrade',
        Upgrade: 'websocket',
        'Sec-WebSocket-Version': '13',
        'Sec-WebSocket-Key': randomBytes(16).toString('base64'),
        'Sec-WebSocket-Protocol': protocols.join(', '),
      },
    });
    req.on('upgrade', (res, socket) => resolve({ status: res.statusCode, headers: res.headers, socket }));
    req.on('response', (res) => {
      res.resume();
      resolve({ status: res.statusCode, headers: res.headers, socket: null });
    });
    req.on('error', reject);
    req.end();
  });
}

/** The next whole server frame on `socket`: its opcode and payload. */
function nextFrame(socket) {
  return new Promise((resolve) => {
    let buffered = Buffer.alloc(0);
    const onData = (chunk) => {
      buffered = Buffer.concat([buffered, chunk]);
      if (buffered.length < 2) return;
      const length = buffered[1] & 0x7f;
      if (buffered.length < 2 + length) return;
      socket.off('data', onData);
      resolve({ opcode: buffered[0] & 0x0f, payload: buffered.subarray(2, 2 + length) });
    };
    socket.on('data', onData);
  });
}

describe('fixtureConfig', () => {
  test('defaults to https://module-fixture:8443 on every address', () => {
    assert.deepEqual(fixtureConfig({}), { origin: 'https://module-fixture:8443', port: 8443, bind: '0.0.0.0' });
  });

  test('takes the port from the origin, or MODULE_FIXTURE_PORT', () => {
    assert.equal(fixtureConfig({ MODULE_FIXTURE_ORIGIN: 'https://module-fixture:9443' }).port, 9443);
    assert.equal(fixtureConfig({ MODULE_FIXTURE_ORIGIN: 'https://module-fixture' }).port, 443);
    assert.equal(fixtureConfig({ MODULE_FIXTURE_PORT: '18443' }).port, 18443);
  });

  test('refuses an origin the certificate cannot serve', () => {
    for (const origin of ['http://module-fixture:8443', 'https://localhost:8443', 'https://module-fixture:8443/x']) {
      assert.throws(() => fixtureConfig({ MODULE_FIXTURE_ORIGIN: origin }), /MODULE_FIXTURE_ORIGIN/);
    }
  });
});

describe('the fixture', () => {
  test('serves a file over TLS for module-fixture, with its type and length', async () => {
    const space = fixture.space('file');
    const manifest = JSON.stringify({ id: 'example' });
    const url = space.serve('kn-module.json', { body: manifest });
    assert.equal(url, `https://module-fixture:8443${space.prefix}kn-module.json`);
    const res = await get(`${space.prefix}kn-module.json`);
    assert.equal(res.status, 200);
    assert.equal(res.headers['content-type'], 'application/json');
    assert.equal(res.headers['content-length'], String(Buffer.byteLength(manifest)));
    assert.equal(sha256Hex(res.body), sha256Hex(manifest));
  });

  test('answers 404 for a path no one serves, and records every request', async () => {
    const space = fixture.space('log');
    const res = await get(`${space.prefix}missing.json?x=1`, { method: 'POST', headers: { 'X-Probe': 'yes' }, body: 'hello' });
    assert.equal(res.status, 404);
    const [recorded] = space.requests();
    assert.equal(recorded.method, 'POST');
    assert.equal(recorded.path, `${space.prefix}missing.json`);
    assert.equal(recorded.query, '?x=1');
    assert.equal(recorded.headers['x-probe'], 'yes');
    assert.equal(recorded.body.toString('utf-8'), 'hello');
  });

  test('keeps spaces apart', async () => {
    const one = fixture.space('one');
    const two = fixture.space('two');
    one.serve('a.json', { body: '1' });
    assert.notEqual(one.prefix, two.prefix);
    assert.equal((await get(`${two.prefix}a.json`)).status, 404);
    assert.equal(one.requests().length, 0);
    assert.equal(two.requests().length, 1);
    one.forget();
    assert.equal((await get(`${one.prefix}a.json`)).status, 404);
  });

  test('answers with a status, headers, a redirect and no content type when told to', async () => {
    const space = fixture.space('faults');
    space.serve('moved.json', { redirectTo: 'https://module-fixture:8443/elsewhere.json' });
    space.serve('typeless', { body: 'x', contentType: null, headers: { 'X-Extra': '1' }, status: 203 });
    const moved = await get(`${space.prefix}moved.json`);
    assert.equal(moved.status, 302);
    assert.equal(moved.headers.location, 'https://module-fixture:8443/elsewhere.json');
    const typeless = await get(`${space.prefix}typeless`);
    assert.equal(typeless.status, 203);
    assert.equal(typeless.headers['content-type'], undefined);
    assert.equal(typeless.headers['x-extra'], '1');
  });

  test('sends a large filler body without a length when told to', async () => {
    const space = fixture.space('big');
    space.serve('big.tgz', { filler: { bytes: 300_000, byte: 0x41 }, omitContentLength: true });
    const res = await get(`${space.prefix}big.tgz`);
    assert.equal(res.headers['content-length'], undefined);
    assert.equal(res.headers['transfer-encoding'], 'chunked');
    assert.equal(res.body.length, 300_000);
    assert.equal(res.body[299_999], 0x41);
  });

  test('delays the answer and trickles the body', async () => {
    const space = fixture.space('slow');
    space.serve('slow.json', { delayMs: 200, body: 'abcdef', trickle: { chunkBytes: 2, intervalMs: 50 } });
    const started = Date.now();
    const res = await get(`${space.prefix}slow.json`);
    assert.equal(res.body.toString('utf-8'), 'abcdef');
    assert.ok(res.at - started >= 300, `answered after ${res.at - started} ms`);
  });

  test('runs a handler per request, with the request it received', async () => {
    const space = fixture.space('handler');
    let calls = 0;
    space.serve('echo', (req) => {
      calls += 1;
      return { body: JSON.stringify({ calls, auth: req.headers.authorization ?? null }) };
    });
    await get(`${space.prefix}echo`);
    const second = await get(`${space.prefix}echo`, { headers: { Authorization: 'Bearer x' } });
    assert.deepEqual(JSON.parse(second.body.toString('utf-8')), { calls: 2, auth: 'Bearer x' });
  });

  test('answers a HEAD with the length and no body', async () => {
    const space = fixture.space('head');
    space.serve('a.wasm', { body: new Uint8Array([0, 97, 115, 109]) });
    const res = await get(`${space.prefix}a.wasm`, { method: 'HEAD' });
    assert.equal(res.status, 200);
    assert.equal(res.headers['content-type'], 'application/wasm');
    assert.equal(res.headers['content-length'], '4');
    assert.equal(res.body.length, 0);
  });

  test('accepts a WebSocket with the subprotocol it is told to pick and echoes messages', async () => {
    const space = fixture.space('socket');
    space.serveSocket('routes/live', { protocol: 'echo.v1' });
    const opened = await openSocket(`${space.prefix}routes/live?x=1`, ['other.v1', 'echo.v1']);
    assert.equal(opened.status, 101);
    assert.equal(opened.headers['sec-websocket-protocol'], 'echo.v1');
    const [recorded] = space.requests();
    assert.equal(recorded.path, `${space.prefix}routes/live`);
    assert.equal(recorded.query, '?x=1');
    assert.equal(recorded.headers['sec-websocket-protocol'], 'other.v1, echo.v1');
    opened.socket.write(clientFrame(0x1, Buffer.from('hello', 'utf8')));
    const echoed = await nextFrame(opened.socket);
    assert.equal(echoed.opcode, 0x1);
    assert.equal(echoed.payload.toString('utf8'), 'hello');
    opened.socket.write(clientFrame(0x8, Buffer.from([0x03, 0xe8])));
    const closed = await nextFrame(opened.socket);
    assert.equal(closed.opcode, 0x8);
    assert.deepEqual([...closed.payload], [0x03, 0xe8]);
    opened.socket.destroy();
  });

  test('refuses a handshake on a path that takes none, or when told to', async () => {
    const space = fixture.space('no-socket');
    space.serveSocket('routes/closed', { status: 403 });
    assert.equal((await openSocket(`${space.prefix}routes/missing`, ['echo.v1'])).status, 404);
    assert.equal((await openSocket(`${space.prefix}routes/closed`, ['echo.v1'])).status, 403);
  });
});
