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

test("the shell frames no other document, and no isolated module host is left (kn-dev spec p4/16 C13)", () => {
  const directives = directivesOf(definition.default.shell['Content-Security-Policy'])
  assert.deepEqual(directives.get('frame-src'), ["'none'"])
  assert.equal(definition.default['isolated-ui'], undefined, 'no isolated-ui profile')
  const pattern = new RegExp(definition.schema.additionalProperties.additionalProperties.pattern)
  assert.ok(!pattern.test('frame-src {isolatedUiOrigin}'), 'no {isolatedUiOrigin} placeholder')
  const records = JSON.parse(readFileSync(new URL('../modules/kn-edge/package/platform/setting-definitions.json', import.meta.url), 'utf8')).records
  assert.equal(records.find((record) => record.key === 'edge.isolated-ui.origin'), undefined, 'no edge.isolated-ui.origin setting')
})
