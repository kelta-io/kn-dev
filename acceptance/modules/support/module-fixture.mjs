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
 * `Content-Length`.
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
import { createServer } from 'node:https';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

/** The one host name the fixture's certificate holds. */
export const FIXTURE_HOST = 'module-fixture';

/** The largest request body the fixture records; a larger one answers `413`. */
export const MAX_RECORDED_BODY_BYTES = 1024 * 1024;

const CERTS = path.join(path.dirname(fileURLToPath(import.meta.url)), 'certs');
const FILLER_CHUNK = 64 * 1024;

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
  if (url.protocol !== 'https:' || url.hostname !== FIXTURE_HOST || url.pathname !== '/' || url.search !== '') {
    throw new Error(`MODULE_FIXTURE_ORIGIN is "${origin}": use https://${FIXTURE_HOST}[:<port>], the certificate's one name`);
  }
  const originPort = url.port === '' ? 443 : Number(url.port);
  const port = Number(optional(env, 'MODULE_FIXTURE_PORT') ?? String(originPort));
  if (!Number.isInteger(port) || port < 0 || port > 65535) {
    throw new Error(`MODULE_FIXTURE_PORT is "${env.MODULE_FIXTURE_PORT}": use a port number`);
  }
  return { origin: url.origin, port, bind: optional(env, 'MODULE_FIXTURE_BIND') ?? '0.0.0.0' };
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

function bodyLength(response) {
  if (response.filler !== undefined) return response.filler.bytes;
  return response.body === undefined ? 0 : Buffer.byteLength(typeof response.body === 'string' ? response.body : Buffer.from(response.body));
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
    this.caPem = fixtureCaPem();
    this.routes = new Map();
    this.log = [];
    this.sockets = new Set();
    server.on('connection', (socket) => {
      this.sockets.add(socket);
      socket.on('close', () => this.sockets.delete(socket));
    });
    server.on('request', (req, res) => {
      this.answer(req, res).catch(() => {
        if (!res.headersSent) res.writeHead(500);
        res.end();
      });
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

  /** Stops serving every path that starts with `prefix`. */
  forget(prefix) {
    for (const key of [...this.routes.keys()]) if (key.startsWith(prefix)) this.routes.delete(key);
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
    const response = typeof route === 'function' ? await route(recorded) : route;
    let closed = false;
    res.on('close', () => {
      closed = true;
    });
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

  /** Stops listening and drops every open connection. */
  async close() {
    const closing = new Promise((resolve) => this.server.close(() => resolve()));
    for (const socket of this.sockets) socket.destroy();
    await closing;
  }
}

/**
 * Starts the fixture with `fixtureConfig(process.env)`, each field overridable (`port: 0` takes a
 * free port; the origin keeps its own port). Resolves once it listens.
 */
export async function startModuleFixture(options = {}) {
  const config = { ...fixtureConfig(), ...options };
  const server = createServer({
    cert: readFileSync(path.join(CERTS, `${FIXTURE_HOST}.test-only.pem`)),
    key: readFileSync(path.join(CERTS, `${FIXTURE_HOST}-key.test-only.pem`)),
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
