import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'

const definition = JSON.parse(readFileSync(new URL('../modules/kn-edge/package/platform/setting-definitions.json', import.meta.url), 'utf8'))
  .records.find(record => record.key === 'edge.response-headers')

test('shell permits formula WASM while preserving script-origin, import-map and Trusted Types restrictions', () => {
  const csp = definition.default.shell['Content-Security-Policy']
  const directives = new Map(csp.split(';').map(directive => {
    const [name, ...sources] = directive.trim().split(/\s+/)
    return [name, sources]
  }))
  assert.deepEqual(directives.get('script-src'), ["'self'", "'wasm-unsafe-eval'", '{scriptHashes}'])
  assert.deepEqual(directives.get('require-trusted-types-for'), ["'script'"])
  assert.deepEqual(directives.get('trusted-types'), ['default'])
  assert.deepEqual(directives.get('object-src'), ["'none'"])
  assert.deepEqual(directives.get('frame-ancestors'), ["'none'"])
  assert.equal(definition.default.api['Content-Security-Policy'], "default-src 'none'; frame-ancestors 'none'")
})

test('cacheable is the api profile without its caching headers, so the upstream sets its own (kn-dev spec p4/02 C6)', () => {
  const { api, cacheable } = definition.default
  const { 'Cache-Control': _cache, Pragma: _pragma, ...rest } = api
  assert.deepEqual(cacheable, rest)
  assert.equal(cacheable['Cache-Control'], undefined)
  assert.equal(cacheable.Pragma, undefined)
})

test('module is the sandboxed, uncached profile of every module route (kn-dev spec p4/06 C11)', () => {
  const { api, module } = definition.default
  assert.deepEqual(module, {
    'Content-Security-Policy': "sandbox; default-src 'none'; frame-ancestors 'none'",
    'X-Content-Type-Options': 'nosniff',
    'X-Frame-Options': 'DENY',
    'Strict-Transport-Security': api['Strict-Transport-Security'],
    'Referrer-Policy': 'no-referrer',
    'Permissions-Policy': api['Permissions-Policy'],
    'Cross-Origin-Resource-Policy': 'same-origin',
    'Cache-Control': 'no-store',
    Pragma: 'no-cache',
  })
  // A sandbox with no allow-* token: no script, no same-origin, no forms, no top navigation.
  const [sandbox] = module['Content-Security-Policy'].split(';')
  assert.equal(sandbox.trim(), 'sandbox')
  // The profile names exist as route `responseHeaders` values.
  assert.match('module', /^[a-z][a-z0-9-]{0,63}$/)
})

const directivesOf = (csp) => new Map(csp.split(';').map((directive) => {
  const [name, ...sources] = directive.trim().split(/\s+/)
  return [name, sources]
}))

test('isolated-ui is the sandboxed, network-closed profile of the isolated host (kn-dev spec p4/14 C6)', () => {
  const { api, 'isolated-ui': isolated } = definition.default
  assert.deepEqual(isolated, {
    'Content-Security-Policy': "sandbox allow-scripts; default-src 'none'; script-src 'self' {scriptHashes}; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; frame-src 'none'; worker-src 'none'; manifest-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'",
    'X-Content-Type-Options': 'nosniff',
    'Referrer-Policy': 'no-referrer',
    'Permissions-Policy': `${api['Permissions-Policy']}, payment=(), usb=(), serial=(), hid=(), bluetooth=(), display-capture=(), clipboard-read=(), clipboard-write=()`,
    'Cross-Origin-Resource-Policy': 'cross-origin',
    'Strict-Transport-Security': api['Strict-Transport-Security'],
  })
  const directives = directivesOf(isolated['Content-Security-Policy'])
  // Scripts only, never same-origin, forms, popups, modals or top navigation.
  assert.deepEqual(directives.get('sandbox'), ['allow-scripts'])
  assert.deepEqual(directives.get('connect-src'), ["'none'"])
  assert.equal(directives.has('frame-ancestors'), false, 'no frame-ancestors (D9)')
  assert.equal(isolated['X-Frame-Options'], undefined, 'no X-Frame-Options: the shell frames it')
  for (const name of Object.keys(isolated)) assert.doesNotMatch(name, /^access-control-/i, 'core sets Access-Control-Allow-Origin itself')
})

test("the shell frames the isolated origin and nothing else (kn-dev spec p4/14 C8)", () => {
  const directives = directivesOf(definition.default.shell['Content-Security-Policy'])
  assert.deepEqual(directives.get('frame-src'), ['{isolatedUiOrigin}'])
  // The shell never runs or fetches anything from the isolated origin.
  for (const name of ['script-src', 'connect-src', 'img-src', 'style-src', 'font-src', 'default-src']) {
    assert.ok(!directives.get(name).includes('{isolatedUiOrigin}'), name)
  }
  const pattern = new RegExp(definition.schema.additionalProperties.additionalProperties.pattern)
  assert.ok(pattern.test('frame-src {isolatedUiOrigin}'))
  assert.ok(!pattern.test('frame-src {unknownPlaceholder}'))
  assert.match(definition.description, /\{isolatedUiOrigin\}.*'none'/)
})

test('edge.isolated-ui.origin is a protected platform setting: empty, or an origin with no path (kn-dev spec p4/14 C2)', () => {
  const records = JSON.parse(readFileSync(new URL('../modules/kn-edge/package/platform/setting-definitions.json', import.meta.url), 'utf8')).records
  const setting = records.find((record) => record.key === 'edge.isolated-ui.origin')
  assert.equal(setting.default, '')
  assert.deepEqual(setting.allowedScopes, ['platform'])
  assert.equal(setting.exposure, 'platform')
  assert.equal(setting.protected, true)
  const pattern = new RegExp(setting.schema.pattern)
  for (const ok of ['', 'https://kelta-modules.example', 'https://ui.kelta-modules.example:8443', 'http://localhost', 'http://localhost:8080', 'http://module-ui.localhost:8080', 'http://127.0.0.1:9000', 'http://127.255.0.1', 'http://[::1]:8080']) {
    assert.ok(pattern.test(ok), ok)
  }
  for (const bad of ['https://kelta-modules.example/', 'https://kelta-modules.example/ui', 'http://kelta-modules.example', 'http://10.0.0.1', 'http://128.0.0.1', 'https://user@kelta-modules.example', 'https://Kelta-Modules.example', 'https://kelta-modules.example?x', 'https://kelta-modules.example#x', 'ftp://kelta-modules.example', 'https://*.example', 'http://localhost.evil.example']) {
    assert.ok(!pattern.test(bad), bad)
  }
})
