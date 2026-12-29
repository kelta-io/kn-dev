// The module fixture's own checks (./module-fixture.mjs): `npm run test:helpers`, which the
// acceptance workflow runs. No stack: the fixture listens on loopback on a free port, and each
// check connects with the test-only CA and the server name `module-fixture`.
import assert from 'node:assert/strict';
import { createHash, randomBytes } from 'node:crypto';
import { createServer } from 'node:http';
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

  test('binds the localhost TLS fixture to loopback', () => {
    assert.deepEqual(fixtureConfig({ MODULE_FIXTURE_ORIGIN: 'https://localhost:18443' }), {
      origin: 'https://localhost:18443', port: 18443, bind: '127.0.0.1',
    });
  });

  test('refuses an origin the certificate cannot serve', () => {
    for (const origin of ['http://module-fixture:8443', 'https://other-host:8443', 'https://module-fixture:8443/x']) {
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

  test('records a client abort before a response and leaves a completed response unmarked', async () => {
    const space = fixture.space('abort');
    let received;
    const arrived = new Promise((resolve) => { received = resolve; });
    let answer;
    const response = new Promise((resolve) => { answer = resolve; });
    space.serve('slow', () => {
      received();
      return response;
    });
    try {
      const aborted = new Promise((resolve, reject) => {
        const req = request(
          { host: '127.0.0.1', port: fixture.port, path: `${space.prefix}slow`, servername: 'module-fixture', ca: fixture.caPem },
          (res) => { res.resume(); reject(new Error('the delayed response arrived')); },
        );
        req.on('error', resolve);
        req.end();
        arrived.then(() => req.destroy());
      });
      await aborted;
      const [record] = space.requests();
      const deadline = Date.now() + 2000;
      while (record.responseAbortedAt === undefined && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 10));
      }
      assert.ok(record.responseAbortedAt >= record.at, 'the fixture saw the response abandoned by the client');
    } finally {
      answer({ body: 'late' });
    }
    space.serve('complete', { body: 'ok' });
    assert.equal((await get(`${space.prefix}complete`)).status, 200);
    assert.equal(space.requests()[1].responseAbortedAt, undefined);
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

/** A plain-HTTP upstream on loopback; `onRequest` and `onUpgrade` are its handlers. */
async function startUpstream({ onRequest, onUpgrade } = {}) {
  const server = createServer(onRequest);
  if (onUpgrade !== undefined) server.on('upgrade', onUpgrade);
  const sockets = new Set();
  server.on('connection', (socket) => {
    sockets.add(socket);
    socket.on('close', () => sockets.delete(socket));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    close: () => {
      const closing = new Promise((resolve) => server.close(() => resolve()));
      for (const socket of sockets) socket.destroy();
      return closing;
    },
  };
}

/** Every byte value 0–255, `times` times over. */
function everyByte(times = 1) {
  const bytes = Buffer.alloc(256 * times);
  for (let i = 0; i < bytes.length; i += 1) bytes[i] = i % 256;
  return bytes;
}

describe('the proxy (spec p4/10 C35)', () => {
  test('proxy forwards raw path, query, headers and body and streams the answer', async () => {
    let seen;
    let release;
    const released = new Promise((resolve) => {
      release = resolve;
    });
    const upstream = await startUpstream({
      onRequest: (req, res) => {
        const chunks = [];
        req.on('data', (chunk) => chunks.push(chunk));
        req.on('end', async () => {
          seen = { method: req.method, url: req.url, rawHeaders: req.rawHeaders, body: Buffer.concat(chunks) };
          res.writeHead(207, { 'X-Upstream': 'Kept As-Is', 'Content-Type': 'application/octet-stream' });
          res.write('first');
          await released;
          res.end('-last');
        });
      },
    });
    try {
      const base = fixture.proxy('/proxy-raw/', upstream.url);
      assert.equal(base, `${fixture.origin}/proxy-raw`);
      const rawTarget = '/a%2Fb/../c/./d%2e%2E//e?x=1&x=2&a%5Bb%5D=%20+y&x=3&=&k&%3D=%26';
      const body = everyByte(4);
      const answer = await new Promise((resolve, reject) => {
        const req = request(
          {
            host: '127.0.0.1',
            port: fixture.port,
            path: `/proxy-raw${rawTarget}`,
            method: 'PATCH',
            servername: 'module-fixture',
            ca: fixture.caPem,
            headers: { 'X-Case-Header': 'MiXeD value', Authorization: 'DPoP not-a-token', 'Content-Length': String(body.length) },
          },
          (res) => {
            const chunks = [];
            res.once('data', (chunk) => {
              chunks.push(chunk);
              // The first chunk arrived while the upstream still holds the rest: the answer streams.
              assert.equal(Buffer.concat(chunks).toString('utf8'), 'first');
              res.on('data', (more) => chunks.push(more));
              release();
            });
            res.on('end', () => resolve({ status: res.statusCode, rawHeaders: res.rawHeaders, body: Buffer.concat(chunks) }));
            res.on('error', reject);
          },
        );
        req.on('error', reject);
        req.end(body);
      });
      assert.equal(seen.method, 'PATCH');
      assert.equal(seen.url, rawTarget);
      const sent = [];
      for (let i = 0; i < seen.rawHeaders.length; i += 2) sent.push(`${seen.rawHeaders[i]}: ${seen.rawHeaders[i + 1]}`);
      assert.ok(sent.includes('X-Case-Header: MiXeD value'), sent.join('\n'));
      assert.ok(sent.includes('Authorization: DPoP not-a-token'), sent.join('\n'));
      assert.ok(sent.includes(`Host: 127.0.0.1:${fixture.port}`), sent.join('\n'));
      assert.deepEqual(seen.body, body);
      assert.equal(answer.status, 207);
      assert.equal(answer.body.toString('utf8'), 'first-last');
      const back = [];
      for (let i = 0; i < answer.rawHeaders.length; i += 2) back.push(`${answer.rawHeaders[i]}: ${answer.rawHeaders[i + 1]}`);
      assert.ok(back.includes('X-Upstream: Kept As-Is'), back.join('\n'));
      // The prefix alone, and a query right after it, reach the upstream's root.
      await get('/proxy-raw');
      assert.equal(seen.url, '/');
      await get('/proxy-raw?q=%2F');
      assert.equal(seen.url, '/?q=%2F');
      // A path that only starts with the prefix's text is not proxied.
      assert.equal((await get('/proxy-rawer')).status, 404);
    } finally {
      release();
      await upstream.close();
    }
  });

  test('proxy does not record or cap the body', async () => {
    const upstream = await startUpstream({
      onRequest: (req, res) => {
        const hash = createHash('sha256');
        let size = 0;
        req.on('data', (chunk) => {
          size += chunk.length;
          hash.update(chunk);
        });
        req.on('end', () => {
          res.writeHead(200, { 'Content-Type': 'application/json' });
          res.end(JSON.stringify({ size, sha256: hash.digest('hex') }));
        });
      },
    });
    try {
      fixture.proxy('/proxy-big', upstream.url);
      fixture.clearRequests();
      const body = everyByte(5 * 4096);
      assert.equal(body.length, 5 * 1024 * 1024);
      const answer = await get('/proxy-big/hook?sig=1', { method: 'POST', headers: { 'Stub-Signature': 'sha256=00' }, body });
      assert.equal(answer.status, 200);
      assert.deepEqual(JSON.parse(answer.body.toString('utf8')), { size: body.length, sha256: sha256Hex(body) });
      assert.deepEqual(fixture.requests(), []);
      // A request the fixture itself answers is still recorded.
      await get('/not-proxied');
      assert.deepEqual(
        fixture.requests().map((r) => r.path),
        ['/not-proxied'],
      );
    } finally {
      await upstream.close();
    }
  });

  test('proxy tunnels a websocket', async () => {
    let seenUrl;
    const upstream = await startUpstream({
      onRequest: (_req, res) => res.writeHead(426).end(),
      onUpgrade: (req, socket) => {
        seenUrl = req.url;
        const accept = createHash('sha1').update(`${req.headers['sec-websocket-key']}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest('base64');
        socket.write(
          `HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\nSec-WebSocket-Protocol: stub.v1\r\n\r\n`,
        );
        // Echo one small masked client frame back unmasked.
        let buffered = Buffer.alloc(0);
        socket.on('data', (chunk) => {
          buffered = Buffer.concat([buffered, chunk]);
          if (buffered.length < 6) return;
          const length = buffered[1] & 0x7f;
          if (buffered.length < 6 + length) return;
          const mask = buffered.subarray(2, 6);
          const payload = Buffer.from(buffered.subarray(6, 6 + length));
          for (let i = 0; i < payload.length; i += 1) payload[i] ^= mask[i % 4];
          buffered = buffered.subarray(6 + length);
          socket.write(Buffer.concat([Buffer.from([0x81, payload.length]), payload]));
        });
        socket.on('error', () => socket.destroy());
      },
    });
    try {
      fixture.proxy('/proxy-ws', upstream.url);
      fixture.clearRequests();
      const opened = await openSocket('/proxy-ws/socket?t=%2F&t=2', ['stub.v1']);
      assert.equal(opened.status, 101);
      assert.equal(opened.headers['sec-websocket-protocol'], 'stub.v1');
      assert.equal(seenUrl, '/socket?t=%2F&t=2');
      opened.socket.write(clientFrame(0x1, Buffer.from('ping through', 'utf8')));
      const echoed = await nextFrame(opened.socket);
      assert.equal(echoed.opcode, 0x1);
      assert.equal(echoed.payload.toString('utf8'), 'ping through');
      opened.socket.destroy();
      assert.deepEqual(fixture.requests(), []);
    } finally {
      await upstream.close();
    }
  });
});
