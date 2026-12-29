/**
 * The module fixture (spec p4/01): a small HTTPS server, in the Playwright worker's own process,
 * that serves the files of the test module versions the cases make, at URLs the stack fetches
 * through `kn-egress`. Not a test file. Slices p4/01 (manifests, packages, UI bundles), p4/02
 * (signed calls) and p4/11 (wasm components) share it; a case never reaches the internet.
 *
 * A case takes a fresh `space()`, a path prefix no other case or run uses, and serves files or
 * handlers below it. The fixture answers every other path `404`, and records every request it
 * receives (method, path, headers, body), so a case can check what the stack sent and how often.
 * Faults are part of a response: a status, a content type, a redirect, a delay before the answer,
 * a body trickled in slow chunks, a body of any size that is never held in memory, a missing
 * `Content-Length`. A path can also take WebSocket handshakes (`serveSocket`, spec p4/06): the
 * fixture answers `101` with the subprotocol it is told to pick and echoes every message back.
 *
 * A fixed path prefix can instead be forwarded to a plain-HTTP upstream (`proxy`, spec p4/10 C35):
 * the conformance stub sits behind the fixture's TLS, so a stack trusts no new name or CA. The
 * proxy sends the method, the raw path below the prefix and the raw query exactly as received
 * (never parsed, so a signed call's `htu` still matches), the headers and the body unchanged and
 * streamed with no cap, streams the answer back unchanged, and tunnels WebSocket upgrades. It
 * records nothing: no proxied request, header or body reaches the call log.
 *
 * TLS: the committed test-only leaf for the host `module-fixture` (`certs/`, made by
 * `../support/gen-certs.sh`), under a CA whose name constraint permits that one name. A stack
 * trusts it only through its Phase 4 test overlay (`KN_TLS_EXTRA_CA_FILE`, spec p4/01) and
 * reaches the fixture only once the platform setting `net.egress.allowed-hosts` lists
 * `module-fixture:<port>` (spec p3/05 C18, C22): its address is private, as every test stack's is.
 *
 * Environment:
 *   MODULE_FIXTURE_ORIGIN  optional. The origin the stack fetches from (default
 *                          `https://module-fixture:8443`). The host must be `module-fixture`, the
 *                          certificate's one name. Locally the stack resolves it to this machine
 *                          (`extra_hosts: module-fixture:host-gateway`); in the gate, to the runner
 *                          container (its network alias on the stack's network).
 *   MODULE_FIXTURE_PORT    optional. The port this process listens on (default: the origin's).
 *   MODULE_FIXTURE_BIND    optional. The address it listens on (default `0.0.0.0`: a container on
 *                          the stack's network must reach it).
 *
 * Framework-free (Node built-ins only), so `module-fixture.test.mjs` runs it with `node --test`.
 */
import { createHash, randomBytes } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { request as httpRequest } from 'node:http';
import { createServer } from 'node:https';
import { connect } from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

/** The one host name the fixture's certificate holds. */
export const FIXTURE_HOST = 'module-fixture';

/** The largest request body the fixture records; a larger one answers `413`. */
export const MAX_RECORDED_BODY_BYTES = 1024 * 1024;

/** RFC 6455 §1.3: the GUID a handshake's `Sec-WebSocket-Accept` hashes with the key. */
const WEBSOCKET_GUID = '258EAFA5-E914-47DA-95CA-C5AB0DC85B11';

const CERTS = path.join(path.dirname(fileURLToPath(import.meta.url)), 'certs');
const FILLER_CHUNK = 64 * 1024;
const LOCAL_CERTS = path.resolve(CERTS, '../../../../kn-core/crates/kn-core/tests/fixtures');

const CONTENT_TYPES = new Map([
  ['.json', 'application/json'],
  ['.js', 'text/javascript'],
  ['.mjs', 'text/javascript'],
  ['.css', 'text/css'],
  ['.wasm', 'application/wasm'],
  ['.tgz', 'application/gzip'],
  ['.gz', 'application/gzip'],
  ['.txt', 'text/plain; charset=utf-8'],
]);

/** The lower-case hex SHA-256 of `bytes` (a string is hashed as UTF-8). */
export function sha256Hex(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

/** The test-only CA certificate (PEM) a stack trusts for the fixture. */
export function fixtureCaPem() {
  return readFileSync(path.join(CERTS, 'ca.test-only.pem'), 'utf-8');
}

function optional(env, name) {
  const value = env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

/** The fixture's settings from `env` (see the header); throws on a value it cannot use. */
export function fixtureConfig(env = process.env) {
  const origin = (optional(env, 'MODULE_FIXTURE_ORIGIN') ?? `https://${FIXTURE_HOST}:8443`).replace(/\/+$/, '');
  const url = new URL(origin);
  const local = url.hostname === 'localhost';
  if (url.protocol !== 'https:' || (!local && url.hostname !== FIXTURE_HOST) || url.pathname !== '/' || url.search !== '') {
    throw new Error(`MODULE_FIXTURE_ORIGIN is "${origin}": use https://${FIXTURE_HOST}[:<port>] or https://localhost[:<port>]`);
  }
  const originPort = url.port === '' ? 443 : Number(url.port);
  const port = Number(optional(env, 'MODULE_FIXTURE_PORT') ?? String(originPort));
  if (!Number.isInteger(port) || port < 0 || port > 65535) {
    throw new Error(`MODULE_FIXTURE_PORT is "${env.MODULE_FIXTURE_PORT}": use a port number`);
  }
  return { origin: url.origin, port, bind: local ? '127.0.0.1' : optional(env, 'MODULE_FIXTURE_BIND') ?? '0.0.0.0' };
}

function contentTypeOf(urlPath) {
  return CONTENT_TYPES.get(path.extname(urlPath).toLowerCase()) ?? 'application/octet-stream';
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function normalizePath(urlPath) {
  return urlPath.startsWith('/') ? urlPath : `/${urlPath}`;
}

function lowerCaseHeaders(raw) {
  const headers = {};
  for (const [name, value] of Object.entries(raw)) {
    headers[name.toLowerCase()] = Array.isArray(value) ? value.join(', ') : String(value ?? '');
  }
  return headers;
}

/** Reads the request body up to the cap; `null` when it is larger. */
function readBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    let over = false;
    req.on('data', (chunk) => {
      size += chunk.length;
      if (size > MAX_RECORDED_BODY_BYTES) over = true;
      else chunks.push(chunk);
    });
    req.on('end', () => resolve(over ? null : Buffer.concat(chunks)));
    req.on('error', reject);
  });
}

async function writeBody(res, response, head, closed) {
  if (head) return;
  if (response.filler !== undefined) {
    const chunk = Buffer.alloc(Math.min(FILLER_CHUNK, Math.max(response.filler.bytes, 0)), response.filler.byte ?? 0x20);
    let left = response.filler.bytes;
    while (left > 0 && !closed()) {
      const part = left >= chunk.length ? chunk : chunk.subarray(0, left);
      left -= part.length;
      if (!res.write(part)) await new Promise((resolve) => res.once('drain', resolve));
      if (response.trickle !== undefined) await sleep(response.trickle.intervalMs);
    }
    return;
  }
  const body = response.body === undefined ? Buffer.alloc(0) : Buffer.from(response.body);
  if (response.trickle === undefined) {
    res.write(body);
    return;
  }
  const step = Math.max(1, response.trickle.chunkBytes);
  for (let at = 0; at < body.length && !closed(); at += step) {
    res.write(body.subarray(at, at + step));
    await sleep(response.trickle.intervalMs);
  }
}

/** One unmasked, unfragmented server frame (RFC 6455 §5.2). */
function frame(opcode, payload) {
  const length = payload.length;
  let header;
  if (length < 126) {
    header = Buffer.from([0x80 | opcode, length]);
  } else if (length < 65536) {
    header = Buffer.alloc(4);
    header[0] = 0x80 | opcode;
    header[1] = 126;
    header.writeUInt16BE(length, 2);
  } else {
    header = Buffer.alloc(10);
    header[0] = 0x80 | opcode;
    header[1] = 127;
    header.writeBigUInt64BE(BigInt(length), 2);
  }
  return Buffer.concat([header, payload]);
}

/**
 * Echoes a client's messages on an upgraded socket: a text or binary message (its fragments
 * joined) comes back as one frame of the same type, a ping gets its pong, and a close is answered
 * with the same code and reason before the socket ends.
 */
function echo(socket, head) {
  let buffered = Buffer.from(head);
  let fragments = [];
  let messageOpcode = 0x1;
  const take = () => {
    for (;;) {
      if (buffered.length < 2) return;
      const fin = (buffered[0] & 0x80) !== 0;
      const opcode = buffered[0] & 0x0f;
      const masked = (buffered[1] & 0x80) !== 0;
      let length = buffered[1] & 0x7f;
      let offset = 2;
      if (length === 126) {
        if (buffered.length < 4) return;
        length = buffered.readUInt16BE(2);
        offset = 4;
      } else if (length === 127) {
        if (buffered.length < 10) return;
        length = Number(buffered.readBigUInt64BE(2));
        offset = 10;
      }
      const maskBytes = masked ? 4 : 0;
      if (buffered.length < offset + maskBytes + length) return;
      const payload = Buffer.from(buffered.subarray(offset + maskBytes, offset + maskBytes + length));
      if (masked) {
        const mask = buffered.subarray(offset, offset + 4);
        for (let i = 0; i < payload.length; i += 1) payload[i] ^= mask[i % 4];
      }
      buffered = buffered.subarray(offset + maskBytes + length);
      if (opcode === 0x8) {
        socket.end(frame(0x8, payload));
        return;
      }
      if (opcode === 0x9) {
        socket.write(frame(0xa, payload));
        continue;
      }
      if (opcode === 0xa) continue;
      if (opcode !== 0x0) {
        fragments = [];
        messageOpcode = opcode;
      }
      fragments.push(payload);
      if (fin) {
        socket.write(frame(messageOpcode, Buffer.concat(fragments)));
        fragments = [];
      }
    }
  };
  socket.on('data', (chunk) => {
    buffered = Buffer.concat([buffered, chunk]);
    take();
  });
  socket.on('error', () => socket.destroy());
  take();
}

/** Answers a refused handshake with a plain response and closes the socket. */
function refuseUpgrade(socket, status, text) {
  const body = Buffer.from(text, 'utf8');
  socket.end(
    `HTTP/1.1 ${status} Refused\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: ${body.length}\r\nConnection: close\r\n\r\n${text}`,
  );
}

function bodyLength(response) {
  if (response.filler !== undefined) return response.filler.bytes;
  return response.body === undefined ? 0 : Buffer.byteLength(typeof response.body === 'string' ? response.body : Buffer.from(response.body));
}

/** `upstream` as `{ host, port }`: a plain-HTTP origin with no path, query or credentials. */
function proxyUpstream(upstream) {
  const url = new URL(upstream);
  if (url.protocol !== 'http:' || (url.pathname !== '/' && url.pathname !== '') || url.search !== '' || url.username !== '' || url.password !== '') {
    throw new Error(`proxy upstream "${upstream}": use http://<host>:<port>`);
  }
  const host = url.hostname.startsWith('[') ? url.hostname.slice(1, -1) : url.hostname;
  return { host, port: url.port === '' ? 80 : Number(url.port) };
}

/** `/<segment>…` with no trailing slash; throws on a prefix that is not a plain path. */
function proxyPrefix(prefix) {
  const key = normalizePath(prefix).replace(/\/+$/, '');
  if (key === '' || /[?#]/.test(key)) throw new Error(`proxy prefix "${prefix}": use a path such as /conformance-stub`);
  return key;
}

/** The raw header lines of `rawHeaders` (name and value as received). */
function rawHeaderLines(rawHeaders) {
  let lines = '';
  for (let i = 0; i < rawHeaders.length; i += 2) lines += `${rawHeaders[i]}: ${rawHeaders[i + 1]}\r\n`;
  return lines;
}

/** A path prefix of the fixture that one case owns. */
class FixtureSpace {
  constructor(fixture, prefix) {
    this.fixture = fixture;
    this.prefix = prefix;
  }

  /** The URL the stack fetches `relativePath` of this space from. */
  url(relativePath = '') {
    return this.fixture.url(`${this.prefix}${relativePath.replace(/^\/+/, '')}`);
  }

  /** Serves `relativePath` of this space; returns its URL. */
  serve(relativePath, response) {
    return this.fixture.serve(`${this.prefix}${relativePath.replace(/^\/+/, '')}`, response);
  }

  /** Takes WebSocket handshakes on `relativePath` of this space; returns its URL. */
  serveSocket(relativePath, answer = {}) {
    return this.fixture.serveSocket(`${this.prefix}${relativePath.replace(/^\/+/, '')}`, answer);
  }

  /** The requests this space received, oldest first. */
  requests() {
    return this.fixture.requests(this.prefix);
  }

  /** Stops serving every path of this space (its requests stay recorded). */
  forget() {
    this.fixture.forget(this.prefix);
  }
}

class ModuleFixture {
  constructor(server, config, port) {
    this.server = server;
    /** The origin the stack fetches from. */
    this.origin = config.origin;
    /** The port this process listens on. */
    this.port = port;
    /** An origin this process reaches the fixture at (connect with servername `module-fixture`). */
    this.localOrigin = `https://127.0.0.1:${port}`;
    /** The CA certificate (PEM) the fixture's leaf chains to. */
    this.caPem = new URL(config.origin).hostname === 'localhost'
      ? readFileSync(path.join(LOCAL_CERTS, 'ca.test-only.pem'), 'utf-8')
      : fixtureCaPem();
    this.routes = new Map();
    this.upgrades = new Map();
    /** Proxied prefixes (no trailing slash) to their upstream `{ host, port }`. */
    this.proxies = new Map();
    this.log = [];
    this.sockets = new Set();
    server.on('connection', (socket) => {
      this.sockets.add(socket);
      socket.on('close', () => this.sockets.delete(socket));
    });
    server.on('request', (req, res) => {
      const proxied = this.proxied(req.url ?? '/');
      if (proxied !== null) {
        forward(req, res, proxied);
        return;
      }
      this.answer(req, res).catch(() => {
        if (!res.headersSent) res.writeHead(500);
        res.end();
      });
    });
    server.on('upgrade', (req, socket, head) => {
      const proxied = this.proxied(req.url ?? '/');
      if (proxied !== null) {
        tunnel(req, socket, head, proxied);
        return;
      }
      this.upgrade(req, socket, head).catch(() => socket.destroy());
    });
  }

  /** The URL the stack fetches `urlPath` from. */
  url(urlPath) {
    return `${this.origin}${normalizePath(urlPath)}`;
  }

  /** A fresh path prefix (`/<label>-<random>/`) that no other case or run uses. */
  space(label = 'case') {
    const safe = label.toLowerCase().replace(/[^a-z0-9-]+/g, '-').replace(/^-+|-+$/g, '') || 'case';
    return new FixtureSpace(this, `/${safe}-${randomBytes(6).toString('hex')}/`);
  }

  /**
   * Serves `urlPath` (exact, without a query) with `response`, a FixtureResponse or a handler that
   * makes one per request; replaces what the path served before. Returns the path's URL.
   */
  serve(urlPath, response) {
    const key = normalizePath(urlPath);
    this.routes.set(key, response);
    return this.url(key);
  }

  /**
   * Takes WebSocket handshakes on `urlPath` (exact, without a query): `answer` is a FixtureSocket
   * or a handler that makes one per handshake. Returns the path's URL.
   */
  serveSocket(urlPath, answer = {}) {
    const key = normalizePath(urlPath);
    this.upgrades.set(key, answer);
    return this.url(key);
  }

  /**
   * Forwards every request whose raw path is `prefix` or below it to `upstream` (plain HTTP,
   * `http://<host>:<port>`), as the module header says; replaces an earlier upstream of the
   * prefix. Returns the prefix's URL (no trailing slash).
   */
  proxy(prefix, upstream) {
    const key = proxyPrefix(prefix);
    this.proxies.set(key, proxyUpstream(upstream));
    return this.url(key);
  }

  /** The upstream and the raw target below its prefix for `rawUrl`, or `null` when none proxies it. */
  proxied(rawUrl) {
    const queryAt = rawUrl.indexOf('?');
    const rawPath = queryAt === -1 ? rawUrl : rawUrl.slice(0, queryAt);
    for (const [prefix, upstream] of this.proxies) {
      if (rawPath !== prefix && !rawPath.startsWith(`${prefix}/`)) continue;
      const rest = rawUrl.slice(prefix.length);
      return { ...upstream, target: rest.startsWith('/') ? rest : `/${rest}` };
    }
    return null;
  }

  /** Stops serving every path that starts with `prefix`. */
  forget(prefix) {
    for (const key of [...this.routes.keys()]) if (key.startsWith(prefix)) this.routes.delete(key);
    for (const key of [...this.upgrades.keys()]) if (key.startsWith(prefix)) this.upgrades.delete(key);
  }

  /** Every request received whose path starts with `prefix` (default: all), oldest first. */
  requests(prefix = '/') {
    return this.log.filter((request) => request.path.startsWith(prefix));
  }

  /** Forgets the recorded requests. */
  clearRequests() {
    this.log.length = 0;
  }

  async answer(req, res) {
    const target = new URL(req.url ?? '/', 'https://module-fixture');
    const body = await readBody(req);
    const recorded = {
      method: req.method ?? 'GET',
      path: target.pathname,
      query: target.search,
      headers: lowerCaseHeaders(req.headers),
      body: body ?? Buffer.alloc(0),
      at: Date.now(),
    };
    this.log.push(recorded);
    if (body === null) {
      res.writeHead(413, { 'Content-Type': 'text/plain; charset=utf-8' });
      res.end('request body too large');
      return;
    }
    const route = this.routes.get(target.pathname);
    if (route === undefined) {
      res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
      res.end('not found');
      return;
    }
    let closed = false;
    res.once('close', () => {
      closed = true;
      if (!res.writableFinished) recorded.responseAbortedAt = Date.now();
    });
    const response = typeof route === 'function' ? await route(recorded) : route;
    if (response.delayMs !== undefined) await sleep(response.delayMs);
    if (closed) return;
    const headers = { ...(response.headers ?? {}) };
    if (response.redirectTo !== undefined) headers.Location = response.redirectTo;
    if (response.contentType !== null && !Object.keys(headers).some((name) => name.toLowerCase() === 'content-type')) {
      headers['Content-Type'] = response.contentType ?? contentTypeOf(target.pathname);
    }
    if (!response.omitContentLength) headers['Content-Length'] = String(bodyLength(response));
    res.writeHead(response.status ?? (response.redirectTo === undefined ? 200 : 302), headers);
    await writeBody(res, response, recorded.method === 'HEAD', () => closed);
    res.end();
  }

  async upgrade(req, socket, head) {
    const target = new URL(req.url ?? '/', 'https://module-fixture');
    const recorded = {
      method: req.method ?? 'GET',
      path: target.pathname,
      query: target.search,
      headers: lowerCaseHeaders(req.headers),
      body: Buffer.alloc(0),
      at: Date.now(),
    };
    this.log.push(recorded);
    const served = this.upgrades.get(target.pathname);
    if (served === undefined) {
      refuseUpgrade(socket, 404, 'not found');
      return;
    }
    const answer = typeof served === 'function' ? await served(recorded) : served;
    if (answer.status !== undefined && answer.status !== 101) {
      refuseUpgrade(socket, answer.status, 'refused');
      return;
    }
    const key = recorded.headers['sec-websocket-key'];
    if (key === undefined || (recorded.headers.upgrade ?? '').toLowerCase() !== 'websocket') {
      refuseUpgrade(socket, 400, 'WebSocket upgrade required');
      return;
    }
    const offered = (recorded.headers['sec-websocket-protocol'] ?? '')
      .split(',')
      .map((entry) => entry.trim())
      .filter((entry) => entry !== '');
    const chosen = answer.protocol === undefined ? offered[0] : answer.protocol;
    const accept = createHash('sha1').update(`${key}${WEBSOCKET_GUID}`).digest('base64');
    const lines = [
      'HTTP/1.1 101 Switching Protocols',
      'Upgrade: websocket',
      'Connection: Upgrade',
      `Sec-WebSocket-Accept: ${accept}`,
    ];
    if (chosen !== undefined && chosen !== null) lines.push(`Sec-WebSocket-Protocol: ${chosen}`);
    socket.write(`${lines.join('\r\n')}\r\n\r\n`);
    echo(socket, head);
  }

  /** Stops listening and drops every open connection. */
  async close() {
    const closing = new Promise((resolve) => this.server.close(() => resolve()));
    for (const socket of this.sockets) socket.destroy();
    await closing;
  }
}

/** Forwards one request to its upstream and streams the answer back, both unchanged. */
function forward(req, res, { host, port, target }) {
  const upstream = httpRequest({ host, port, method: req.method, path: target, headers: req.rawHeaders, setHost: false, agent: false });
  upstream.on('response', (answer) => {
    res.writeHead(answer.statusCode ?? 502, answer.statusMessage, answer.rawHeaders);
    res.flushHeaders();
    answer.pipe(res);
    answer.on('error', () => res.destroy());
  });
  upstream.on('error', () => {
    if (!res.headersSent) {
      res.writeHead(502, { 'Content-Type': 'text/plain; charset=utf-8' });
      res.end('upstream unavailable');
    } else {
      res.destroy();
    }
  });
  res.on('close', () => {
    if (!res.writableFinished) upstream.destroy();
  });
  req.pipe(upstream);
}

/** Tunnels an upgrade request to its upstream: the request head as received, then bytes both ways. */
function tunnel(req, socket, head, { host, port, target }) {
  const upstream = connect({ host, port });
  const drop = () => {
    upstream.destroy();
    socket.destroy();
  };
  upstream.on('error', () => {
    if (socket.writable && upstream.bytesRead === 0) refuseUpgrade(socket, 502, 'upstream unavailable');
    else socket.destroy();
  });
  socket.on('error', drop);
  upstream.on('connect', () => {
    upstream.write(`${req.method} ${target} HTTP/${req.httpVersion}\r\n${rawHeaderLines(req.rawHeaders)}\r\n`);
    if (head.length > 0) upstream.write(head);
    upstream.pipe(socket);
    socket.pipe(upstream);
  });
}

/**
 * Starts the fixture with `fixtureConfig(process.env)`, each field overridable (`port: 0` takes a
 * free port; the origin keeps its own port). Resolves once it listens.
 */
export async function startModuleFixture(options = {}) {
  const config = { ...fixtureConfig(), ...options };
  const host = new URL(config.origin).hostname;
  const directory = host === 'localhost' ? LOCAL_CERTS : CERTS;
  const server = createServer({
    cert: readFileSync(path.join(directory, `${host}.test-only.pem`)),
    key: readFileSync(path.join(directory, `${host}-key.test-only.pem`)),
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(config.port, config.bind, () => {
      server.off('error', reject);
      resolve();
    });
  });
  const address = server.address();
  const port = typeof address === 'object' && address !== null ? address.port : config.port;
  return new ModuleFixture(server, config, port);
}
