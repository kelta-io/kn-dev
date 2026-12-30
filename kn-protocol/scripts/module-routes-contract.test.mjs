// kn-dev spec p4/06: the contracts around module routes that no example file covers on its own.
// The routes file's vectors run in validate.mjs (step 12) and the `route` claim's in
// module-call-vectors.test.mjs.
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'

import { compile, isPassiveMediaType, isRefusedRequestHeader } from './module-routes.mjs'

const read = (path) => JSON.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const ajv = new Ajv2020({ strict: false, allErrors: true })
addFormats(ajv)
// Every schema but the published config types, which are compound documents (validate.mjs).
for (const entry of readdirSync(new URL('../schemas', import.meta.url), { recursive: true })) {
  if (entry.endsWith('.schema.json') && !entry.startsWith('config/types/')) ajv.addSchema(read(`schemas/${entry}`))
}
const id = (path) => `https://schemas.kelta.io/kn-protocol/schemas/${path}`
const route = ajv.getSchema(id('internal/edge-route.v1.schema.json#/$defs/route'))
const declared = ajv.getSchema(id('internal/edge-route.v1.schema.json#/$defs/declaredRoute'))
const tenantDocument = ajv.getSchema(id('internal/tenant-edge-route-policies.v1.schema.json'))
const capability = ajv.getSchema(id('modules/tenant-module-plan.v1.schema.json#/$defs/routeCapability'))
const widening = ajv.getSchema(id('modules/tenant-module-plan.v1.schema.json#/$defs/widening'))

const billing = read('schemas/module/module-routes.v1.schema.json').examples[0]
const webhook = compile('acc-billing', billing).find((r) => r.id === 'module.acc-billing.stripe-webhook')

test('the stripe webhook compiles to the derived route of Annex A (C3)', () => {
  assert.deepEqual(webhook, {
    id: 'module.acc-billing.stripe-webhook',
    owner: 'module:acc-billing',
    base: 'root',
    tenant: true,
    path: '/modules/acc-billing/webhooks/stripe',
    methods: ['POST'],
    target: { service: 'kn-core' },
    auth: 'public',
    kind: 'http',
    timeouts: { readMs: 35000 },
    maxBodyBytes: 524288,
    cors: 'edge',
    responseHeaders: 'module',
  })
  const stream = compile('acc-billing', billing).find((r) => r.id === 'module.acc-billing.events')
  assert.deepEqual(stream.timeouts, { readMs: 35000, idleMs: 86400000 })
})

test('module:<moduleId> is the only owner with a colon (C3)', () => {
  const owned = (owner) => route({ ...webhook, owner })
  assert.equal(owned('module:acc-billing'), true)
  assert.equal(owned(`module:a${'b'.repeat(62)}`), true)
  assert.equal(owned('kn-edge'), true)
  for (const owner of ['module:', 'module:Acc', `module:a${'b'.repeat(63)}`, 'kn:edge', 'module:a:b', 'modules:acc']) assert.equal(owned(owner), false, owner)
})

test('core.modules.routes is a declared route with the module-routes handler (C9)', () => {
  const row = { id: 'core.modules.routes', base: 'root', tenant: true, path: '/modules/**', target: { handler: 'module-routes' }, auth: 'public', cors: 'edge' }
  assert.equal(declared(row), true, JSON.stringify(declared.errors))
  assert.equal(declared({ ...row, target: { handler: 'modules' } }), false)
})

test('only the exact derived native media route carries media admission and the public profile', () => {
  const content = {
    ...webhook,
    id: 'module.kn-files.public-media-content', owner: 'module:kn-files',
    path: '/modules/kn-files/public-media/*/content', methods: ['GET'],
    maxBodyBytes: 1024, guestMedia: true, responseHeaders: 'module-public-media',
    timeouts: { readMs: 20000, idleMs: 86400000 },
  }
  assert.equal(route(content), true, JSON.stringify(route.errors))
  for (const changes of [
    { owner: 'module:other' }, { auth: 'required' }, { methods: ['POST'] },
    { path: '/modules/kn-files/public-media/*/approvals' }, { responseHeaders: 'module' },
    { guestMedia: false }, { forwardCredentials: true }, { tree: 'public' },
  ]) assert.equal(route({ ...content, ...changes }), false, JSON.stringify(changes))
  const { owner: _owner, ...row } = content
  assert.equal(declared(row), false)
  assert.equal(route({ ...webhook, responseHeaders: 'module-public-media' }), false)
})

test('a tenant document without moduleRoutes still validates, and one with it carries edge routes (C8)', () => {
  const [example] = read('schemas/internal/tenant-edge-route-policies.v1.schema.json').examples
  const { moduleRoutes, ...before } = example
  assert.equal(tenantDocument(before), true)
  assert.equal(tenantDocument({ ...before, moduleRoutes: [] }), true)
  assert.deepEqual(moduleRoutes, [webhook])
  assert.equal(tenantDocument({ ...before, moduleRoutes: [{ ...webhook, target: { service: 'acc-billing' } }] }), false)
})

test('the plan lists a route capability with its disclosure, and a route widening names its file (C5, C6, Annex B)', () => {
  const annexB = {
    kind: 'route',
    key: 'stripe-webhook',
    path: '/modules/acc-billing/webhooks/stripe',
    methods: ['POST'],
    routeKind: 'http',
    auth: 'public',
    permission: null,
    disclosure: "Anyone can call this route without signing in. The module answers it with its own grants, and receives each caller's address and request headers.",
  }
  assert.equal(capability(annexB), true, JSON.stringify(capability.errors))
  const { disclosure: _none, ...plain } = { ...annexB, auth: 'required', permission: 'ACC_BILLING__VIEW' }
  assert.equal(capability(plain), true)
  assert.equal(capability({ ...annexB, cors: 'upstream' }), false)
  // kn-dev spec p5/14 C4: a route's listed request headers are consented to.
  assert.equal(capability({ ...plain, requestHeaders: ['MCP-Protocol-Version'] }), true, JSON.stringify(capability.errors))
  assert.equal(capability({ ...plain, requestHeaders: [] }), false)
  assert.equal(capability({ ...plain, requestHeaders: ['X_Bad'] }), false)
  const widened = { kind: 'capability', file: 'module-routes.json', pointer: '/routes/5', before: { auth: 'required', permission: 'API_ACCESS' }, after: { auth: 'public', permission: null } }
  assert.equal(widening(widened), true, JSON.stringify(widening.errors))
  assert.equal(widening({ ...widened, file: 'routes.json' }), false)
})

test('core seeds the module route settings with their ranges and defaults (C22)', () => {
  const records = new Map(read('packages/core/platform/setting-definitions.json').records.map((r) => [r.key, r]))
  const integers = {
    'modules.routes.max-body-bytes': [1024, 4194304, 4194304],
    'modules.routes.max-response-bytes': [1024, 67108864, 16777216],
    'modules.routes.stream-idle-timeout-ms': [1000, 3600000, 300000],
    'modules.routes.stream-max-seconds': [60, 86400, 3600],
    'modules.routes.ws-max-message-bytes': [1024, 16777216, 1048576],
    'modules.routes.max-in-flight': [1, 65536, 512],
    'modules.routes.max-in-flight-per-tenant': [1, 65536, 64],
    'modules.routes.max-in-flight-public-per-tenant': [1, 65536, 16],
    'modules.routes.max-streams': [1, 65536, 1024],
    'modules.routes.max-streams-per-tenant': [1, 65536, 64],
    'modules.routes.max-buffered-bytes': [4194304, 17179869184, 268435456],
  }
  for (const [key, [minimum, maximum, value]] of Object.entries(integers)) {
    const record = records.get(key)
    assert.ok(record, key)
    assert.deepEqual([record.schema.type, record.schema.minimum, record.schema.maximum, record.default], ['integer', minimum, maximum, value], key)
    assert.deepEqual(record.allowedScopes, ['platform'], key)
  }
  // The edge's read timeout (timeoutMs + 5000, at most 125000) stays above core's deadline, and
  // the body cap is the routes file's largest maxBodyBytes.
  assert.equal(integers['modules.routes.max-body-bytes'][1], read('schemas/module/module-routes.v1.schema.json').$defs.route.properties.maxBodyBytes.maximum)
})

test('the answer media types are passive, and active content can never be allowed (C16, C22)', () => {
  const record = read('packages/core/platform/setting-definitions.json').records.find((r) => r.key === 'modules.routes.response-media-types')
  assert.deepEqual(record.default, ['application/json', 'application/*+json', 'text/event-stream', 'text/plain', 'text/csv', 'application/pdf', 'application/octet-stream', 'image/png', 'image/jpeg', 'image/gif', 'image/webp'])
  assert.equal(record.schema['x-kn-check'], 'passive-media-types')
  const shape = new RegExp(record.schema.items.pattern)
  for (const essence of record.default) assert.equal(shape.test(essence) && isPassiveMediaType(essence), true, essence)
  for (const essence of ['text/html', 'application/xhtml+xml', 'image/svg+xml', 'application/xml', 'text/xml', 'application/atom+xml', 'application/*+xml', 'text/javascript', 'application/javascript', 'application/x-javascript', 'application/ecmascript', 'text/css']) {
    assert.equal(isPassiveMediaType(essence), false, essence)
  }
  for (const essence of ['Text/Plain', 'text/plain; charset=utf-8', '*/*', 'text/*', 'text']) assert.equal(shape.test(essence), false, essence)
})

test('the error catalog holds the route codes with their statuses (§7)', () => {
  const catalog = YAML.parse(readFileSync(new URL('../errors.yaml', import.meta.url), 'utf8'))
  const status = new Map(catalog.codes.map((c) => [c.code, c.status]))
  const wanted = {
    CONTENT_ENCODING_UNSUPPORTED: 415,
    REQUEST_TIMEOUT: 408,
    MODULE_BUSY: 503,
    MODULE_TIMEOUT: 504,
    MODULE_UNREACHABLE: 502,
    MODULE_ERROR: 502,
    MODULE_RESPONSE_INVALID: 502,
    MODULE_CALL_REFUSED: 502,
  }
  for (const [code, expected] of Object.entries(wanted)) assert.equal(status.get(code), expected, code)
  const text = (code) => catalog.codes.find((c) => c.code === code).description
  assert.match(text('INVALID_PACKAGE'), /`ROUTES`/)
  assert.match(text('INVALID_PACKAGE'), /`routes\.json` or `route-policies\.cedar`/)
  assert.match(catalog.findings.find((f) => f.code === 'MODULE_CAPABILITY_UNSUPPORTED').description, /`module-routes\.json`/)
})

test('a route lists no credential, framing or platform header (kn-dev spec p5/14 C4)', () => {
  for (const name of ['Authorization', 'kn-assertion', 'X-Forwarded-Host', 'Accept', 'Last-Event-ID', 'Sec-Fetch-Site', 'X-CSRF-Token', 'X-Api-Key', 'X-Auth-User', 'Mcp-Session-Id', 'Set-Cookie', 'Origin', 'Referer', 'Priority', 'Range', 'If-Unmodified-Since', 'Accept-Encoding', 'TE', 'Expect', 'Content-Length']) {
    assert.equal(isRefusedRequestHeader(name), true, name)
  }
  for (const name of ['MCP-Protocol-Version', 'X-Trace-Hint', 'X-Keyboard', 'Author']) assert.equal(isRefusedRequestHeader(name), false, name)
})
