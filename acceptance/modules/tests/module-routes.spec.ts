/**
 * P4.06 module routes through the edge (kn-dev specs/p4/06-module-routes.md §6).
 *
 * Kelta Next only. The fetch checks of `module-routes.json` need slice p4/06 alone. The cases marked
 * † in the spec install a fixture module whose package declares routes: they skip until slice p4/03
 * is built. A route call reaches the fixture at `{base URL}/routes{rest}` (spec C14), so each case
 * serves `routes/…` in its install's space and checks what the fixture received: the request as the
 * caller sent it, signed (support/module-call.ts verifies each call, M1–M12), with the `route` claim.
 *
 * The preflight case needs `CORS_ORIGIN`, an origin the stack's CORS settings allow for tenant A
 * (as `acceptance/edge/`); it skips without it.
 *
 * Tokens are never printed: a check on a header that must not hold a caller's token compares
 * booleans, and every token a case sends is a run secret.
 */
import { storedId } from '../../support/wire';
import { expect, test } from '../support/test';
import { admin, anonymous, expectError, isRecord, member, need, tenantB, until, type Client } from '../support/api';
import {
  baseUrlOf,
  digestOf,
  dropVersionQuietly,
  planOf,
  publishWithBaseUrl,
  section,
  setInstallEnabled,
  storeVersion,
  uninstallModule,
  applyOf,
  blockersOf,
  ACKNOWLEDGE,
  type FixtureInstall,
} from '../support/installs';
import { moduleIssuer, principalTokenOf, readJwks, verifyCall } from '../support/module-call';
import type { FixtureSpace, ModuleFixture, RecordedRequest } from '../support/module-fixture.mjs';
import { PACKAGE_PATH, fetchVersion, metaOf, moduleId, publishModule, type Json } from '../support/modules';
import {
  ROUTES_FILE,
  errorCodeOf,
  errorMetaOf,
  installRoutesModule,
  openRouteSocket,
  readStream,
  routeCall,
  routeCallsOf,
  routeUrl,
  routesFile,
  type ModuleRoute,
  type RouteAnswer,
} from '../support/routes';
import { forSlice, sliceBuilt } from '../support/slices';

const NEEDS_INSTALL = 'needs an installed module: runs when p4/03 lands';
const JSON_BODY = { contentType: 'application/json', body: '{"ok":true}' } as const;

/** M1–M12 on one route call the fixture received; returns its claims. */
async function claimsOf(
  request: Parameters<typeof readJwks>[0],
  fixture: ModuleFixture,
  install: FixtureInstall,
  received: RecordedRequest,
): Promise<Record<string, unknown>> {
  const jwks = await readJwks(request);
  expect(jwks.status).toBe(200);
  const verdict = verifyCall(received, {
    issuer: moduleIssuer(),
    audience: baseUrlOf(install.space),
    origin: fixture.origin,
    keys: jwks.keys,
    now: Math.floor(received.at / 1000),
  });
  expect(verdict.ok, `${received.method} ${received.path}: ${JSON.stringify(verdict)}`).toBe(true);
  return verdict.ok ? verdict.claims : {};
}

/** The `route` claim of a route call (spec C14). */
function routeClaim(claims: Record<string, unknown>): Record<string, unknown> {
  expect(isRecord(claims.route), 'the route claim').toBe(true);
  return isRecord(claims.route) ? claims.route : {};
}

function expectCode(answer: RouteAnswer, status: number, code: string): void {
  expect(answer.status, answer.body.toString('utf8').slice(0, 500)).toBe(status);
  expect(errorCodeOf(answer)).toBe(code);
}

function expectReason(answer: RouteAnswer, status: number, code: string, reason: string): void {
  expectCode(answer, status, code);
  expect(errorMetaOf(answer).reason).toBe(reason);
}

/** True when `header` holds exactly `client`'s bearer token (compared, never printed). */
function holdsToken(header: string | undefined, client: Client): boolean {
  return client.token !== null && client.token !== '' && header !== undefined && header.includes(client.token);
}

function route(key: string, path: string, extra: Partial<ModuleRoute> = {}): ModuleRoute {
  return { key, path, methods: ['GET'], auth: 'required', permission: 'API_ACCESS', ...extra };
}

/** A fixture module served from a fresh `label` space with `routes`; the space serves `serve` first. */
async function installed(
  request: Parameters<typeof readJwks>[0],
  fixture: ModuleFixture,
  label: string,
  routes: readonly ModuleRoute[],
  serve: (space: FixtureSpace) => void = () => undefined,
): Promise<FixtureInstall> {
  const space = fixture.space(label);
  serve(space);
  return installRoutesModule(request, admin, fixture, { space, routes });
}

test.describe('P4.06 module routes through the edge', forSlice('p4/06'), () => {
  test('an invalid module-routes.json, a routes.json and a route-policies.cedar are refused at fetch', async ({
    request,
    moduleFixture,
  }) => {
    // spec C1, C2
    const invalid: readonly [string, Json][] = [
      ['a public route that names a permission', { key: 'hook', path: '/hook', methods: ['POST'], auth: 'public', permission: 'API_ACCESS' }],
      ['a required route without a permission', { key: 'read', path: '/read', methods: ['GET'], auth: 'required' }],
      ['a public stream', { key: 'feed', path: '/feed', methods: ['GET'], auth: 'public', kind: 'sse' }],
      ['a socket that takes POST', { key: 'live', path: '/live', methods: ['GET', 'POST'], auth: 'required', permission: 'API_ACCESS', kind: 'ws' }],
      ['OPTIONS', { key: 'opts', path: '/opts', methods: ['OPTIONS'], auth: 'required', permission: 'API_ACCESS' }],
      ['a field the platform owns', { key: 'cors', path: '/cors', methods: ['GET'], auth: 'required', permission: 'API_ACCESS', cors: 'upstream' }],
      ['a dot segment', { key: 'up', path: '/a/../b', methods: ['GET'], auth: 'required', permission: 'API_ACCESS' }],
      ['a timeout past the cap', { key: 'slow', path: '/slow', methods: ['GET'], auth: 'required', permission: 'API_ACCESS', timeoutMs: 120001 }],
    ];
    // every version below has a base URL, so each refusal is the entry's own (spec C2)
    const base = moduleFixture.space('p406-invalid-base');
    const refused = { file: PACKAGE_PATH, entry: ROUTES_FILE, problem: 'ROUTES' };
    for (const [what, entry] of invalid) {
      const published = publishWithBaseUrl(moduleFixture, base, { label: 'p406-invalid', packageFiles: [routesFile([entry])] });
      const error = expectError(await fetchVersion(request, admin, published.url), 422, 'INVALID_PACKAGE');
      expect(metaOf(error), what).toMatchObject(refused);
      expect(String(metaOf(error).pointer), what).toMatch(/^\/routes\/0(\/|$)/);
    }
    const twice = publishWithBaseUrl(moduleFixture, base, {
      label: 'p406-ambiguous',
      packageFiles: [routesFile([route('one', '/items/*'), route('two', '/items/*')])],
    });
    expect(metaOf(expectError(await fetchVersion(request, admin, twice.url), 422, 'INVALID_PACKAGE'))).toMatchObject(refused);
    // a valid file in a version with no base URL: no module to call
    const unbased = publishModule(moduleFixture, { label: 'p406-no-base', packageFiles: [routesFile([route('read', '/read')])] });
    expect(metaOf(expectError(await fetchVersion(request, admin, unbased.url), 422, 'INVALID_PACKAGE'))).toMatchObject(refused);

    const platformRoutes = JSON.stringify({ formatVersion: 1, owner: 'acc-x', routes: [] });
    for (const file of [
      { path: 'routes.json', content: platformRoutes },
      { path: 'route-policies.cedar', content: 'forbid (principal, action, resource);\n' },
    ]) {
      const published = publishModule(moduleFixture, { label: 'p406-platform', packageFiles: [file] });
      const error = expectError(await fetchVersion(request, admin, published.url), 422, 'INVALID_PACKAGE');
      expect(metaOf(error)).toMatchObject({ file: PACKAGE_PATH, entry: file.path, problem: 'PLATFORM_CONTENT_NOT_ALLOWED' });
    }
  });

  test.describe('with an installed module', () => {
    test.skip(!sliceBuilt('p4/03'), NEEDS_INSTALL);

    test('a route call reaches the module with its body, query and allowed headers, signed with route and caller claims and the principal token', async ({
      request,
      moduleFixture,
    }) => {
      // spec R5, C14, C15
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-call', [route('item', '/items/*', { methods: ['POST'] })], (space) =>
          space.serve('routes/items/abc', { status: 200, ...JSON_BODY }),
        );
        // a body that is not UTF-8 arrives byte for byte (spec §4: the reference re-encoded it)
        const body = Buffer.from([0x00, 0xff, 0xfe, 0x7b, 0x22, 0xc3, 0x28]);
        const answer = await routeCall(request, admin, install.moduleId, '/items/abc?b=2&a=1&a=%20', {
          method: 'POST',
          body,
          headers: {
            'Content-Type': 'application/octet-stream',
            'Idempotency-Key': 'p406-key-1',
            'Accept-Language': 'nl-NL',
            Cookie: 'session=not-for-the-module',
            'X-Custom': 'dropped',
            Referer: 'https://shell.example/page',
            'Kn-Access-Token': 'forged',
          },
        });
        expect(answer.status).toBe(200);
        expect(answer.body.toString('utf8')).toBe('{"ok":true}');

        const calls = routeCallsOf(install.space);
        expect(calls.length).toBe(1);
        const [received] = calls;
        expect(received.method).toBe('POST');
        expect(received.path).toBe(`${install.space.prefix}routes/items/abc`);
        expect(received.query).toBe('?b=2&a=1&a=%20');
        expect(received.body.equals(body)).toBe(true);
        expect(received.headers['content-type']).toBe('application/octet-stream');
        expect(received.headers['accept-language']).toBe('nl-NL');
        expect(received.headers['idempotency-key']).toBe('p406-key-1');
        expect(received.headers['accept-encoding']).toBe('identity');
        // a required route forwards an allowlist: no browser header, no custom header (spec C14)
        for (const header of ['cookie', 'kn-assertion', 'x-forwarded-for', 'forwarded', 'x-custom', 'referer']) {
          expect(received.headers, header).not.toHaveProperty(header);
        }
        expect(holdsToken(received.headers.authorization, admin), 'the caller token reaches the module').toBe(false);

        const claims = await claimsOf(request, moduleFixture, install, received);
        expect(claims).toMatchObject({ htm: 'POST', sub: storedId('tmo', install.installId), idk: 'p406-key-1' });
        const claimed = routeClaim(claims);
        expect(claimed.key).toBe('item');
        expect(String(claimed.url)).toMatch(new RegExp(`/modules/${install.moduleId}/items/abc\\?b=2&a=1&a=%20$`));
        expect(claimed, 'no client address on a required route').not.toHaveProperty('client');
        expect(isRecord(claims.caller) && typeof claims.caller.sub === 'string', 'caller on a required route').toBe(true);
        // the principal token rides on http route calls (spec C14), never the caller's or a forged one
        const token = principalTokenOf(received);
        expect(token).not.toBeNull();
        expect(token === 'forged', 'a caller-supplied Kn-Access-Token passed').toBe(false);
        expect(token === admin.token, 'the caller token passed as the principal token').toBe(false);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test("a caller without the route's permission is refused and the module is not called", async ({ request, moduleFixture }) => {
      // spec R3, R4, C10
      const standard = need(member, 'the permission case needs MEMBER_TOKEN');
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-permission', [route('admin', '/admin', { permission: 'MANAGE_MODULES' })], (space) =>
          space.serve('routes/admin', JSON_BODY),
        );
        expectCode(await routeCall(request, standard, install.moduleId, '/admin'), 403, 'FORBIDDEN');
        expect(routeCallsOf(install.space).length).toBe(0);
        expect((await routeCall(request, admin, install.moduleId, '/admin')).status).toBe(200);
        expect(routeCallsOf(install.space).length).toBe(1);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('an anonymous caller on a required route is 401 and the module is not called', async ({ request, moduleFixture }) => {
      // spec C10
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-anonymous', [route('read', '/read')], (space) =>
          space.serve('routes/read', JSON_BODY),
        );
        expectCode(await routeCall(request, anonymous, install.moduleId, '/read'), 401, 'UNAUTHORIZED');
        expect(routeCallsOf(install.space).length).toBe(0);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('a public route hands the raw body and headers to the module without a credential', async ({ request, moduleFixture }) => {
      // spec R8, R9, C14
      let install: FixtureInstall | null = null;
      try {
        install = await installed(
          request,
          moduleFixture,
          'p406-webhook',
          [{ key: 'provider', path: '/webhooks/provider', methods: ['POST'], auth: 'public' }],
          (space) => space.serve('routes/webhooks/provider', { status: 202, contentType: null }),
        );
        const raw = Buffer.concat([Buffer.from('{"id":"evt_1","note":"'), Buffer.from([0xc3, 0x28]), Buffer.from('"}')]);
        const signatures = {
          'Stripe-Signature': 't=1700000000,v1=5257a869e7ecebeda32affa62cdca3fa51cad7e77a0e56ff536d0ce8e108d8bd',
          'Webhook-Id': 'msg_p406',
          'Webhook-Timestamp': '1700000000',
          'Webhook-Signature': 'v1,K5oZfzN95Z9UVu1EsfQmfVNQhnkZ2pj9o9NDN/H/pI4=',
          'X-Hub-Signature-256': 'sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17',
        };
        // a credential sent to a public route is never read and never forwarded (spec C10)
        const answer = await routeCall(request, anonymous, install.moduleId, '/webhooks/provider', {
          method: 'POST',
          body: raw,
          token: admin.token,
          headers: { 'Content-Type': 'application/json', Cookie: 'session=1', ...signatures },
        });
        expect(answer.status).toBe(202);

        const [received] = routeCallsOf(install.space);
        expect(received.body.equals(raw)).toBe(true);
        expect(received.headers['content-type']).toBe('application/json');
        for (const [name, value] of Object.entries(signatures)) expect(received.headers[name.toLowerCase()], name).toBe(value);
        expect(received.headers).not.toHaveProperty('cookie');
        expect(holdsToken(received.headers.authorization, admin), 'the sent token reaches the module').toBe(false);

        const claims = await claimsOf(request, moduleFixture, install, received);
        expect(claims).not.toHaveProperty('caller');
        expect(routeClaim(claims).key).toBe('provider');
        expect(typeof routeClaim(claims).client, 'the client address on a public route').toBe('string');
        expect(principalTokenOf(received), 'the principal token on a public http route').not.toBeNull();
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test("the module's status and allowed headers pass under the module header profile", async ({ request, moduleFixture }) => {
      // spec C11, C16
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-headers', [route('thing', '/thing', { methods: ['POST'] })], (space) =>
          space.serve('routes/thing', {
            status: 201,
            ...JSON_BODY,
            headers: {
              'Content-Language': 'nl',
              'Set-Cookie': 'module=1; Path=/',
              Location: 'https://elsewhere.example/',
              'X-Internal': 'module-detail',
              'Access-Control-Allow-Origin': '*',
              'Cache-Control': 'public, max-age=600',
            },
          }),
        );
        const answer = await routeCall(request, admin, install.moduleId, '/thing', {
          method: 'POST',
          body: '{}',
          headers: { 'Content-Type': 'application/json' },
        });
        expect(answer.status).toBe(201);
        expect(answer.body.toString('utf8')).toBe('{"ok":true}');
        expect(answer.headers['content-type']).toContain('application/json');
        expect(answer.headers['content-language']).toBe('nl');
        for (const dropped of ['set-cookie', 'location', 'x-internal', 'access-control-allow-origin']) {
          expect(answer.headers, dropped).not.toHaveProperty(dropped);
        }
        expect(answer.headers['content-security-policy']).toContain('sandbox');
        expect(answer.headers['content-security-policy']).toContain("frame-ancestors 'none'");
        expect(answer.headers['x-content-type-options']).toBe('nosniff');
        expect(answer.headers['x-frame-options']).toBe('DENY');
        expect(answer.headers['cache-control']).toBe('no-store');
        expect(answer.headers['referrer-policy']).toBe('no-referrer');
        expect(answer.headers['cross-origin-resource-policy']).toBe('same-origin');
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('a module 401 passes on a public route and is 502 on a required one', async ({ request, moduleFixture }) => {
      // spec C16
      let install: FixtureInstall | null = null;
      const refusal = { status: 401, contentType: 'application/json', body: '{"error":"bad signature"}' };
      try {
        install = await installed(
          request,
          moduleFixture,
          'p406-401',
          [{ key: 'open', path: '/open', methods: ['POST'], auth: 'public' }, route('closed', '/closed')],
          (space) => {
            space.serve('routes/open', refusal);
            space.serve('routes/closed', refusal);
          },
        );
        const open = await routeCall(request, anonymous, install.moduleId, '/open', { method: 'POST', body: '{}' });
        expect(open.status).toBe(401);
        expect(open.body.toString('utf8')).toBe('{"error":"bad signature"}');
        expectCode(await routeCall(request, admin, install.moduleId, '/closed'), 502, 'MODULE_CALL_REFUSED');
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('a module 5xx, a redirect or a refused media type is 502', async ({ request, moduleFixture }) => {
      // spec R6, C16
      let install: FixtureInstall | null = null;
      try {
        install = await installed(
          request,
          moduleFixture,
          'p406-invalid-answer',
          [route('fail', '/fail'), route('moved', '/moved'), route('page', '/page'), route('svg', '/svg')],
          (space) => {
            space.serve('routes/fail', { status: 500, contentType: 'text/plain', body: 'stack trace of the module' });
            space.serve('routes/moved', { redirectTo: 'https://elsewhere.example/' });
            space.serve('routes/page', { contentType: 'text/html; charset=utf-8', body: '<script>alert(1)</script>' });
            space.serve('routes/svg', { contentType: 'image/svg+xml', body: '<svg xmlns="http://www.w3.org/2000/svg"/>' });
          },
        );
        const failed = await routeCall(request, admin, install.moduleId, '/fail');
        expectCode(failed, 502, 'MODULE_ERROR');
        expect(failed.body.toString('utf8')).not.toContain('stack trace');
        const moved = await routeCall(request, admin, install.moduleId, '/moved');
        expectReason(moved, 502, 'MODULE_RESPONSE_INVALID', 'STATUS');
        expect(moved.headers).not.toHaveProperty('location');
        const page = await routeCall(request, admin, install.moduleId, '/page');
        expectReason(page, 502, 'MODULE_RESPONSE_INVALID', 'CONTENT_TYPE');
        expect(page.body.toString('utf8')).not.toContain('<script>');
        expectReason(await routeCall(request, admin, install.moduleId, '/svg'), 502, 'MODULE_RESPONSE_INVALID', 'CONTENT_TYPE');
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('a download is served as an attachment', async ({ request, moduleFixture }) => {
      // spec C16
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-download', [route('pdf', '/report.pdf'), route('csv', '/export.csv')], (space) => {
          space.serve('routes/report.pdf', {
            contentType: 'application/pdf',
            body: '%PDF-1.4\n%%EOF\n',
            headers: { 'Content-Disposition': 'inline; filename="report.pdf"' },
          });
          space.serve('routes/export.csv', { contentType: 'text/csv', body: 'a,b\n1,2\n' });
        });
        const pdf = await routeCall(request, admin, install.moduleId, '/report.pdf');
        expect(pdf.status).toBe(200);
        expect(pdf.headers['content-type']).toBe('application/pdf');
        expect(pdf.headers['content-disposition']).toMatch(/^attachment/);
        expect(pdf.headers['content-disposition']).toContain('filename="report.pdf"');
        const csv = await routeCall(request, admin, install.moduleId, '/export.csv');
        expect(csv.status).toBe(200);
        expect(csv.body.toString('utf8')).toBe('a,b\n1,2\n');
        expect(csv.headers['content-disposition']).toMatch(/^attachment/);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('a route that does not answer in time is 504', async ({ request, moduleFixture }) => {
      // spec R7, C17
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-timeout', [route('slow', '/slow', { timeoutMs: 1000 })], (space) =>
          space.serve('routes/slow', { delayMs: 6000, ...JSON_BODY }),
        );
        const started = Date.now();
        expectCode(await routeCall(request, admin, install.moduleId, '/slow'), 504, 'MODULE_TIMEOUT');
        expect(Date.now() - started).toBeLessThan(5000);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('an sse route streams events as the module writes them', async ({ request, moduleFixture }) => {
      // spec C18
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-sse', [route('events', '/events', { kind: 'sse' })], (space) =>
          space.serve('routes/events', {
            contentType: 'text/event-stream',
            body: 'data: one\n\ndata: two\n\ndata: three\n\n',
            trickle: { chunkBytes: 11, intervalMs: 1000 },
            omitContentLength: true,
          }),
        );
        const streamed = await readStream(routeUrl(admin, install.moduleId, '/events'), admin.token ?? '');
        expect(streamed.status).toBe(200);
        expect(String(streamed.headers['content-type'])).toContain('text/event-stream');
        expect(streamed.chunks.map((chunk) => chunk.text).join('')).toBe('data: one\n\ndata: two\n\ndata: three\n\n');
        const first = streamed.chunks.find((chunk) => chunk.text.includes('one'));
        const last = streamed.chunks[streamed.chunks.length - 1];
        expect(first).toBeDefined();
        // unbuffered: the first event arrives while the module is still writing the rest
        expect(last.at - (first?.at ?? last.at)).toBeGreaterThanOrEqual(1500);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test("a ws route relays messages both ways with the module's subprotocol", async ({ request, moduleFixture }) => {
      // spec C19
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-ws', [route('live', '/live', { kind: 'ws' })], (space) =>
          space.serveSocket('routes/live', { protocol: 'echo.v1' }),
        );
        const socket = await openRouteSocket(routeUrl(admin, install.moduleId, '/live'), admin.token ?? '', ['echo.v1']);
        try {
          expect(socket.status).toBe(101);
          expect(socket.headers['sec-websocket-protocol']).toBe('echo.v1');
          socket.sendText('hello module');
          const echoed = await socket.next();
          expect(echoed.opcode).toBe(0x1);
          expect(echoed.payload.toString('utf8')).toBe('hello module');
          socket.close(1000);
          const closed = await socket.next();
          expect(closed.opcode).toBe(0x8);
          expect(closed.payload.readUInt16BE(0)).toBe(1000);
        } finally {
          socket.destroy();
        }

        const [handshake] = routeCallsOf(install.space);
        expect(handshake.method).toBe('GET');
        expect(handshake.path).toBe(`${install.space.prefix}routes/live`);
        expect(handshake.headers['sec-websocket-protocol']).toBe('echo.v1');
        expect(handshake.headers).not.toHaveProperty('sec-websocket-extensions');
        expect(principalTokenOf(handshake), 'a socket gets no principal token').toBeNull();
        const claims = await claimsOf(request, moduleFixture, install, handshake);
        expect(claims.htm).toBe('GET');
        expect(routeClaim(claims).key).toBe('live');
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('a module handshake that picks a subprotocol the caller did not offer is 502', async ({ request, moduleFixture }) => {
      // spec C19: core checks the module's 101 as a WebSocket client does (RFC 6455 §4.1)
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-ws-odd', [route('odd', '/odd', { kind: 'ws' })], (space) =>
          space.serveSocket('routes/odd', { protocol: 'other.v1' }),
        );
        const socket = await openRouteSocket(routeUrl(admin, install.moduleId, '/odd'), admin.token ?? '', ['echo.v1']);
        try {
          expect(socket.status).toBe(502);
          expect(socket.headers['sec-websocket-protocol']).toBeUndefined();
        } finally {
          socket.destroy();
        }
        expect(routeCallsOf(install.space).length).toBe(1);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test("a disabled install's routes are 404 until it is enabled again", async ({ request, moduleFixture }) => {
      // spec R2, C7, C9
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-disable', [route('ping', '/ping')], (space) =>
          space.serve('routes/ping', JSON_BODY),
        );
        expect((await routeCall(request, admin, install.moduleId, '/ping')).status).toBe(200);
        await setInstallEnabled(request, admin, install, false);
        expectCode(await routeCall(request, admin, install.moduleId, '/ping'), 404, 'NOT_FOUND');
        expect(routeCallsOf(install.space).length).toBe(1);
        await setInstallEnabled(request, admin, install, true);
        expect((await routeCall(request, admin, install.moduleId, '/ping')).status).toBe(200);
        expect(routeCallsOf(install.space).length).toBe(2);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test("an uninstalled module's routes are 404", async ({ request, moduleFixture }) => {
      // spec C5
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-uninstall', [route('ping', '/ping')], (space) =>
          space.serve('routes/ping', JSON_BODY),
        );
        expect((await routeCall(request, admin, install.moduleId, '/ping')).status).toBe(200);
        const { moduleId: id, space } = install;
        await uninstallModule(request, admin, install);
        install = null;
        expectCode(await routeCall(request, admin, id, '/ping'), 404, 'NOT_FOUND');
        expect(routeCallsOf(space).length).toBe(1);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test("another tenant reaches none of a tenant's module routes", async ({ request, moduleFixture }) => {
      // spec C8
      const other = need(tenantB, 'the cross-tenant case needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
      let install: FixtureInstall | null = null;
      try {
        install = await installed(
          request,
          moduleFixture,
          'p406-tenants',
          [route('ping', '/ping'), { key: 'hook', path: '/hook', methods: ['POST'], auth: 'public' }],
          (space) => {
            space.serve('routes/ping', JSON_BODY);
            space.serve('routes/hook', ACKNOWLEDGE);
          },
        );
        // tenant B's token on tenant A's route: the URL's tenant decides, and the token is not its
        expectCode(await routeCall(request, admin, install.moduleId, '/ping', { token: other.token }), 401, 'UNAUTHORIZED');
        // tenant B's own prefix: the module is not installed there
        expectCode(await routeCall(request, other, install.moduleId, '/ping'), 404, 'NOT_FOUND');
        // anonymously on tenant B: no public route of B matches, so it is 401 (spec C9)
        expectCode(await routeCall(request, { ...other, token: null }, install.moduleId, '/hook', { method: 'POST', body: '{}' }), 401, 'UNAUTHORIZED');
        expect(routeCallsOf(install.space).length).toBe(0);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('an unknown module, route or method is 404, and an anonymous caller is 401 unless a public route matches', async ({
      request,
      moduleFixture,
    }) => {
      // spec R2, C9: an anonymous caller learns only the public routes
      let install: FixtureInstall | null = null;
      try {
        install = await installed(
          request,
          moduleFixture,
          'p406-unknown',
          [route('ping', '/ping'), { key: 'hook', path: '/hook', methods: ['POST'], auth: 'public' }],
          (space) => {
            space.serve('routes/ping', JSON_BODY);
            space.serve('routes/hook', { status: 202, contentType: null });
          },
        );
        const unknown = moduleId('acc-none');
        expectCode(await routeCall(request, admin, unknown, '/ping'), 404, 'NOT_FOUND');
        expectCode(await routeCall(request, admin, install.moduleId, '/missing'), 404, 'NOT_FOUND');
        const wrong = await routeCall(request, admin, install.moduleId, '/ping', { method: 'POST', body: '{}' });
        expectCode(wrong, 404, 'NOT_FOUND');
        expect(wrong.headers, 'no Allow under the module prefix').not.toHaveProperty('allow');
        // anonymous: the same 401 for an installed required route, an unknown module and a wrong method
        for (const [id, rest, method] of [
          [install.moduleId, '/ping', 'GET'],
          [unknown, '/ping', 'GET'],
          [install.moduleId, '/missing', 'GET'],
          [install.moduleId, '/hook', 'GET'],
        ] as const) {
          expectCode(await routeCall(request, anonymous, id, rest, { method }), 401, 'UNAUTHORIZED');
        }
        expect(routeCallsOf(install.space).length).toBe(0);
        // An anonymous caller drives no refresh (spec C6, C9): a replica whose edge has not reloaded
        // the tenant's document yet answers 401, and no call reaches the module. Wait for the reload.
        const hook = await until(
          () => routeCall(request, anonymous, install?.moduleId ?? '', '/hook', { method: 'POST', body: '{}' }),
          (answer) => answer.status === 202,
          15_000,
        );
        expect(hook.status).toBe(202);
        expect(routeCallsOf(install.space).length).toBe(1);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('a CORS preflight under the module prefix is answered by the edge', async ({ request, moduleFixture }) => {
      // spec C1, C9 (a): answered before any match, so it reveals no install
      const origin = process.env.CORS_ORIGIN ?? '';
      test.skip(origin === '', 'needs CORS_ORIGIN, an origin the stack allows for tenant A');
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-preflight', [route('thing', '/thing', { methods: ['PATCH'] })], (space) =>
          space.serve('routes/thing', JSON_BODY),
        );
        const preflight = {
          method: 'OPTIONS' as const,
          token: null,
          headers: {
            Origin: origin,
            'Access-Control-Request-Method': 'PATCH',
            'Access-Control-Request-Headers': 'authorization, content-type, idempotency-key',
          },
        };
        for (const id of [install.moduleId, moduleId('acc-none')]) {
          const answer = await routeCall(request, anonymous, id, '/thing', preflight);
          expect(answer.status).toBe(204);
          expect(answer.headers['access-control-allow-origin']).toBe(origin);
          expect(answer.headers['access-control-allow-methods'] ?? '').toContain('PATCH');
        }
        expect(routeCallsOf(install.space).length).toBe(0);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test("a module's principal token is refused on a module route", async ({ request, moduleFixture }) => {
      // spec C10, C13: a module reaches another module only through slice 07's ports
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-principal', [route('ping', '/ping')], (space) =>
          space.serve('routes/ping', JSON_BODY),
        );
        expect((await routeCall(request, admin, install.moduleId, '/ping')).status).toBe(200);
        const [received] = routeCallsOf(install.space);
        const principal = principalTokenOf(received);
        expect(principal, 'the route call carried the principal token').not.toBeNull();
        expectCode(await routeCall(request, admin, install.moduleId, '/ping', { token: principal }), 403, 'FORBIDDEN');
        expect(routeCallsOf(install.space).length).toBe(1);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test("a body over the route's cap is 413 and the module is not called", async ({ request, moduleFixture }) => {
      // spec C10, C13
      let install: FixtureInstall | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-cap', [route('upload', '/upload', { methods: ['POST'], maxBodyBytes: 1024 })], (space) =>
          space.serve('routes/upload', JSON_BODY),
        );
        const over = await routeCall(request, admin, install.moduleId, '/upload', {
          method: 'POST',
          body: Buffer.alloc(2048, 0x61),
          headers: { 'Content-Type': 'application/octet-stream' },
        });
        expectCode(over, 413, 'PAYLOAD_TOO_LARGE');
        expect(routeCallsOf(install.space).length).toBe(0);
        const at = await routeCall(request, admin, install.moduleId, '/upload', {
          method: 'POST',
          body: Buffer.alloc(1024, 0x61),
          headers: { 'Content-Type': 'application/octet-stream' },
        });
        expect(at.status).toBe(200);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test('an encoded request body is 415 and an encoded slash is 400', async ({ request, moduleFixture }) => {
      // spec C13
      let install: FixtureInstall | null = null;
      try {
        install = await installed(
          request,
          moduleFixture,
          'p406-encoding',
          [route('upload', '/upload', { methods: ['POST'] }), route('item', '/items/*')],
          (space) => space.serve('routes/upload', JSON_BODY),
        );
        const encoded = await routeCall(request, admin, install.moduleId, '/upload', {
          method: 'POST',
          body: Buffer.from([0x1f, 0x8b, 0x08, 0x00]),
          headers: { 'Content-Type': 'application/json', 'Content-Encoding': 'gzip' },
        });
        expectCode(encoded, 415, 'CONTENT_ENCODING_UNSUPPORTED');
        expectCode(await routeCall(request, admin, install.moduleId, '/items/a%2Fb'), 400, 'INVALID_PATH');
        expect(routeCallsOf(install.space).length).toBe(0);
      } finally {
        await uninstallModule(request, admin, install);
      }
    });

    test("the plan lists each route for consent with a public route's disclosure", async ({ request, moduleFixture }) => {
      // spec C5, Annex B
      let versionId: string | null = null;
      try {
        const space = moduleFixture.space('p406-consent');
        space.serve('lifecycle', ACKNOWLEDGE);
        const published = publishWithBaseUrl(moduleFixture, space, {
          packageFiles: [
            routesFile([route('read', '/read'), { key: 'hook', path: '/webhooks/provider', methods: ['POST'], auth: 'public' }]),
          ],
        });
        versionId = await storeVersion(request, admin, published);
        const plan = await planOf(request, admin, { operation: 'install', versionId });
        expect(plan.status).toBe(200);
        expect(blockersOf(plan)).toEqual([]);
        const capabilities = (section(plan, 'consent').capabilities as Json[]).filter((entry) => entry.kind === 'route');
        const byKey = new Map(capabilities.map((entry) => [entry.key, entry]));
        expect(byKey.get('read')).toMatchObject({
          path: `/modules/${published.id}/read`,
          methods: ['GET'],
          routeKind: 'http',
          auth: 'required',
          permission: 'API_ACCESS',
        });
        expect(typeof byKey.get('read')?.disclosure).toBe('string');
        expect(byKey.get('hook')).toMatchObject({
          path: `/modules/${published.id}/webhooks/provider`,
          methods: ['POST'],
          auth: 'public',
          permission: null,
        });
        expect(String(byKey.get('hook')?.disclosure)).toContain('without signing in');
      } finally {
        await dropVersionQuietly(request, admin, versionId);
      }
    });

    test('an unknown route permission is a blocker', async ({ request, moduleFixture }) => {
      // spec C5
      let versionId: string | null = null;
      try {
        const space = moduleFixture.space('p406-blocker');
        const published = publishWithBaseUrl(moduleFixture, space, {
          packageFiles: [routesFile([route('read', '/read', { permission: 'ACC_P406__NOT_A_PERMISSION' })])],
        });
        versionId = await storeVersion(request, admin, published);
        const plan = await planOf(request, admin, { operation: 'install', versionId });
        expect(plan.status).toBe(200);
        expect(blockersOf(plan)).toContainEqual(
          expect.objectContaining({ code: 'PERMISSION_UNKNOWN', pointer: '/routes/0/permission', meta: expect.objectContaining({ file: ROUTES_FILE }) }),
        );
      } finally {
        await dropVersionQuietly(request, admin, versionId);
      }
    });

    test('an upgrade that opens a public route widens consent', async ({ request, moduleFixture }) => {
      // spec C6, Annex B
      let install: FixtureInstall | null = null;
      let upgradeVersion: string | null = null;
      try {
        install = await installed(request, moduleFixture, 'p406-widen', [route('hook', '/hook', { methods: ['POST'] })], (space) =>
          space.serve('routes/hook', { status: 202, contentType: null }),
        );
        const v2 = publishWithBaseUrl(moduleFixture, install.space, {
          id: install.moduleId,
          version: '1.1.0',
          packageFiles: [routesFile([{ key: 'hook', path: '/hook', methods: ['POST'], auth: 'public' }])],
        });
        upgradeVersion = await storeVersion(request, admin, v2);
        const upgrading = { operation: 'upgrade' as const, installId: install.installId, versionId: upgradeVersion };
        const plan = await planOf(request, admin, upgrading);
        expect(plan.status).toBe(200);
        const widened = section(plan, 'consent').widened as Json[];
        expect(widened).toContainEqual(expect.objectContaining({ kind: 'capability', file: ROUTES_FILE, pointer: '/routes/0' }));

        // until the upgrade applies, the old route holds: no anonymous call reaches the module
        expectCode(await routeCall(request, anonymous, install.moduleId, '/hook', { method: 'POST', body: '{}' }), 401, 'UNAUTHORIZED');
        const applied = await applyOf(request, admin, upgrading, digestOf(plan));
        expect(applied.status).toBe(201);
        // an anonymous caller drives no refresh: wait for the edge's reload (spec C6, C9)
        const opened = await until(
          () => routeCall(request, anonymous, install?.moduleId ?? '', '/hook', { method: 'POST', body: '{}' }),
          (answer) => answer.status === 202,
          15_000,
        );
        expect(opened.status).toBe(202);
      } finally {
        await uninstallModule(request, admin, install);
        await dropVersionQuietly(request, admin, upgradeVersion);
      }
    });
  });
});
