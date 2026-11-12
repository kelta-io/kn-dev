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
