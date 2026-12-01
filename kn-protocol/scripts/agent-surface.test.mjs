// Tests of scripts/agent-surface.mjs (kn-dev spec p8/04 → Test map R9). Run by `npm run check`.

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { REPORT, SURFACE, outputs, report, stale, surface } from './agent-surface.mjs'

const input = {
  operations: [
    { server: '/{tenantSlug}', method: 'DELETE', path: '/api/widgets/{id}', operationId: 'deleteWidget', file: 'openapi/core/widgets.yaml', agent: { expose: 'tool', tier: 'plan' } },
    { server: '/{tenantSlug}', method: 'GET', path: '/api/widgets/{id}', operationId: 'getWidget', file: 'openapi/core/widgets.yaml', agent: { expose: 'tool', tier: 'read' } },
    { server: '/{tenantSlug}', method: 'GET', path: '/api/{collection}', operationId: 'listRecords', file: 'openapi/core/records.yaml', agent: { expose: 'records', tier: 'read' } },
    { server: '{issuer}', method: 'POST', path: '/{slug}/tokens', operationId: 'mint', file: 'openapi/identity/tokens.yaml', agent: { expose: 'never', reason: 'caller-credential' } },
  ],
  collections: [
    { name: 'widgets', kind: 'config', readOnly: false, source: 'collections/widgets.json', agent: { read: true, write: 'direct' } },
    { name: 'audit', kind: 'log', readOnly: true, source: 'kernel', agent: { read: true, write: 'never', reason: 'platform', detail: 'The writer | records it.' } },
  ],
}

test('agent-surface › writes operations and collections sorted', () => {
  const s = surface(input)
  assert.deepEqual(
    s.operations.map((o) => [o.area, o.method, o.path]),
    [
      ['core/records', 'GET', '/api/{collection}'],
      ['core/widgets', 'GET', '/api/widgets/{id}'],
      ['core/widgets', 'DELETE', '/api/widgets/{id}'],
      ['identity/tokens', 'POST', '/{slug}/tokens'],
    ],
  )
  assert.equal(s.operations[3].reason, 'caller-credential')
  assert.equal(s.operations[3].tier, undefined)
  assert.deepEqual(s.collections.map((c) => [c.name, c.write]), [['audit', 'never'], ['widgets', 'direct']])
  const md = report(s)
  assert.match(md, /^# Agent parity/)
  assert.match(md, /### core\/widgets\n\n\| Method/)
  assert.match(md, /\| tool plan \| 1 \|/)
  assert.match(md, /\| POST \| `\/\{slug\}\/tokens` \| mint \| never \(caller-credential\) \|/)
  assert.match(md, /\| audit \(read-only\) \| log \| yes \| never \| platform \| The writer \\\| records it\. \|/)
})

test('agent-surface › --check fails on a stale file, and the committed files are current', () => {
  const files = outputs(input)
  assert.deepEqual([...files.keys()], [SURFACE, REPORT])
  assert.deepEqual(stale(files, (p) => files.get(p)), [])
  assert.deepEqual(stale(files, (p) => (p === REPORT ? 'old' : files.get(p))), ['../reports/agent-parity.md'])
  assert.deepEqual(stale(), [], 'run node scripts/agent-surface.mjs')
})

test('agent-surface › every operation and system collection is on the surface', () => {
  const { operations, collections } = JSON.parse([...outputs()][0][1])
  assert.ok(operations.length > 200)
  assert.ok(collections.some((c) => c.name === 'users'), 'kernel collections are listed')
  assert.ok(collections.some((c) => c.name === 'credentials' && c.write === 'never' && c.reason === 'secret'))
  assert.ok(operations.some((o) => o.area === 'modules/kn-mcp' && o.reason === 'transport'))
})
