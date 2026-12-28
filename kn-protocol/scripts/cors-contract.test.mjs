import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import test from 'node:test'
import { parse } from 'yaml'

const root = new URL('../', import.meta.url)
const read = path => readFileSync(new URL(path, root), 'utf8')

/**
 * The contracts whose routes the edge answers CORS for (kn-dev spec p1/10 → CORS). Not here:
 * `internal/` and `external/` (never called through the edge), and `identity/`, whose routes are
 * `cors: upstream`, so kn-identity answers their preflights.
 */
const EDGE_CORS = ['common', 'collections', 'core', 'modules', 'notify']

/** Headers no browser app sends: a Standard Webhooks sender signs with a server-side secret. */
const NOT_BROWSER = new Set(['webhook-id', 'webhook-timestamp', 'webhook-signature'])

function headerParameters(node, found = new Set()) {
  if (Array.isArray(node)) for (const item of node) headerParameters(item, found)
  else if (node !== null && typeof node === 'object') {
    if (node.in === 'header' && typeof node.name === 'string') found.add(node.name.toLowerCase())
    for (const value of Object.values(node)) headerParameters(value, found)
  }
  return found
}

const allowed = new Set(
  JSON.parse(read('modules/kn-edge/package/platform/setting-definitions.json'))
    .records.find(record => record.key === 'edge.cors.allowed-headers')
    .default.map(name => name.toLowerCase()),
)

test('the seeded CORS allowed headers cover every header the edge-CORS contracts take', () => {
  const asked = new Set()
  for (const dir of EDGE_CORS) {
    for (const file of readdirSync(new URL(`openapi/${dir}/`, root)).filter(name => name.endsWith('.yaml'))) {
      headerParameters(parse(read(`openapi/${dir}/${file}`)), asked)
    }
  }
  for (const known of ['if-match', 'if-none-match', 'idempotency-key', 'mcp-protocol-version']) {
    assert.ok(asked.has(known), `the scan no longer finds ${known}`)
  }
  assert.deepEqual([...asked].filter(name => !allowed.has(name) && !NOT_BROWSER.has(name)), [])
})

test('the seeded CORS allowed headers cover what a `required` module route passes on (kn-dev spec p4/06 C14)', () => {
  const row = read('module/openapi.yaml').split('\n').find(line => line.includes('| Request headers passed on |'))
  const names = [...row.split('|')[2].matchAll(/`([A-Za-z-]+)`/g)].map(match => match[1].toLowerCase())
  assert.ok(names.includes('idempotency-key') && names.includes('last-event-id'), `unexpected row: ${row}`)
  assert.deepEqual(names.filter(name => !allowed.has(name)), [])
})
