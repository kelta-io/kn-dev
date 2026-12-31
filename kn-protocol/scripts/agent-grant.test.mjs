// Tests of scripts/agent-grant.mjs (kn-dev spec p8/06 → Test map R2). Run by `npm run check`.

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { HAND_GRANTS, MANIFEST, grant, manifestWith, output, stale } from './agent-grant.mjs'

const permissions = [
  { name: 'VIEW_SETUP', grantable: true, readable: false },
  { name: 'MANAGE_USERS', grantable: false, readable: true },
  { name: 'VIEW_ALL_DATA', grantable: true, readable: false },
  { name: 'BULK_RECORD_JOBS', grantable: false, readable: false },
  { name: 'VIEW_CREDENTIALS', grantable: true, readable: false },
  { name: 'KN_OBSERVABILITY__READ', grantable: true, readable: false },
]

const col = (name, readPermission, read = true) => ({ name, readPermission, agent: { read, write: 'plan' } })

const operations = [
  { server: '/{tenantSlug}', path: '/api/credentials', operationId: 'listCredentials', tier: 'read', toolset: 'admin', gate: { system: 'VIEW_CREDENTIALS' } },
  { server: '/{tenantSlug}', path: '/api/credentials/{id}', operationId: 'deleteCredential', tier: 'plan', toolset: 'admin', gate: { system: 'MANAGE_CREDENTIALS' } },
  { server: '/{tenantSlug}', path: '/api/widgets', operationId: 'createWidget', tier: 'write', toolset: 'admin', gate: { system: 'VIEW_ALL_DATA' } },
  { server: '/{tenantSlug}', path: '/api/flows', operationId: 'listThings', tier: 'read', toolset: 'flows', gate: { system: 'VIEW_ALL_DATA' } },
  { server: '/{tenantSlug}/modules/kn-observability', path: '/requests', operationId: 'listRequests', method: 'GET', tier: 'read', toolset: 'admin', gate: { system: 'KN_OBSERVABILITY__READ' } },
  { server: '/{tenantSlug}', path: '/api/operation-plans', operationId: 'listOperationPlans', tier: 'read', toolset: 'admin', gate: 'none' },
]

test('agent-grant › writes objects, system, readOnlySystem and moduleRoutes from the surface', () => {
  const collections = [col('widgets', null), col('connected-apps', ['MANAGE_USERS']), col('hidden', null, false), col('apis', ['VIEW_SETUP'])]
  const routes = { 'kn-observability': [{ key: 'requests', path: '/requests', methods: ['GET'], delegatedCallers: true }] }
  const g = grant({ operations, collections, permissions, routes, current: [{ collection: 'widgets', actions: ['read', 'create'] }] })
  assert.deepEqual(g.objects, [
    { collection: 'apis', actions: ['read'] },
    { collection: 'connected-apps', actions: ['read'] },
    { collection: 'widgets', actions: ['read', 'create'] },
  ], 'sorted by name; agent.read false left out; an existing non-read action kept')
  assert.deepEqual(g.system, [...HAND_GRANTS, 'VIEW_CREDENTIALS', 'KN_OBSERVABILITY__READ'], 'a read gate adds its grantable permission (a delegatedCallers module route too, p8/06 R7); a write or another toolset adds nothing')
  assert.deepEqual(g.moduleRoutes, [{ module: 'kn-observability', routes: ['requests'] }])
  assert.deepEqual(g.readOnlySystem, ['MANAGE_USERS'])
  const manifest = { id: 'kn-mcp', permissions: { delegated: { system: ['OLD'], objects: [], userCollections: { actions: ['read'] }, directActions: true, moduleRoutes: [{ module: 'x' }] } } }
  const next = manifestWith(manifest, g)
  assert.deepEqual(Object.keys(next.permissions.delegated), ['system', 'readOnlySystem', 'moduleRoutes', 'objects', 'userCollections', 'directActions'])
  assert.deepEqual(next.permissions.delegated.moduleRoutes, g.moduleRoutes, 'the generated consent replaces the old one')
  assert.deepEqual(next.permissions.delegated.userCollections, { actions: ['read'] })
  assert.equal(manifest.permissions.delegated.system[0], 'OLD', 'the input is not changed')
})

test('agent-grant › a module route without delegatedCallers, or not a GET, is unreachable (p8/06 R7)', () => {
  const plain = { 'kn-observability': [{ key: 'requests', path: '/requests', methods: ['GET'] }] }
  const g = grant({ operations, collections: [], permissions, routes: plain })
  assert.deepEqual(g.moduleRoutes, [])
  assert.ok(!g.system.includes('KN_OBSERVABILITY__READ'), 'no consent, no grant')
  assert.deepEqual(g.unreachable.filter((u) => u.name === 'listRequests'), [
    { kind: 'operation', name: 'listRequests', needs: ['a delegatedCallers GET route'] },
  ])
  const flagged = { 'kn-observability': [{ key: 'requests', path: '/requests', methods: ['GET', 'POST'], delegatedCallers: true }] }
  const post = operations.map((op) => (op.operationId === 'listRequests' ? { ...op, method: 'POST' } : op))
  assert.deepEqual(grant({ operations: post, collections: [], permissions, routes: flagged }).moduleRoutes, [])
  const real = output().grant
  assert.deepEqual(real.moduleRoutes.map((m) => m.module), ['kn-files', 'kn-observability'])
})

test('agent-grant › an any-of list with a delegable member adds nothing new', () => {
  const collections = [col('apis', ['MANAGE_USERS', 'VIEW_SETUP']), col('audit', ['MANAGE_USERS']), col('users', ['VIEW_ALL_DATA', 'MANAGE_USERS'])]
  const g = grant({ operations: [], collections, permissions })
  assert.deepEqual(g.system, HAND_GRANTS, 'apis: VIEW_SETUP is already held; users: MANAGE_USERS is already read-only')
  assert.deepEqual(g.readOnlySystem, ['MANAGE_USERS'], 'added once, by audit')
  assert.deepEqual(g.objects.map((o) => o.collection), ['apis', 'audit', 'users'])
  assert.deepEqual(g.unreachable, [])
  const g2 = grant({ operations: [], collections: [col('users', ['MANAGE_USERS', 'VIEW_ALL_DATA'])], permissions })
  assert.deepEqual(g2.system, [...HAND_GRANTS, 'VIEW_ALL_DATA'], 'a grantable member wins over a readable one')
  assert.deepEqual(g2.readOnlySystem, [])
})

test('agent-grant › API_ACCESS always holds and is never listed (spec p4/02 C15a)', () => {
  const g = grant({ operations: [], collections: [col('report-runs', ['API_ACCESS'])], permissions: [{ name: 'API_ACCESS', grantable: true, readable: false }, ...permissions] })
  assert.deepEqual(g.system, HAND_GRANTS)
  assert.deepEqual(g.objects.map((o) => o.collection), ['report-runs'])
})

test('agent-grant › an unreachable collection is reported, not granted (bulk-jobs)', () => {
  const g = grant({ operations, collections: [col('bulk-jobs', ['BULK_RECORD_JOBS'])], permissions })
  assert.deepEqual(g.objects, [])
  assert.deepEqual(g.unreachable, [
    { kind: 'collection', name: 'bulk-jobs', needs: ['BULK_RECORD_JOBS'] },
    { kind: 'operation', name: 'deleteCredential', needs: ['MANAGE_CREDENTIALS'] },
    { kind: 'operation', name: 'listRequests', needs: ['a delegatedCallers GET route'] },
  ])
  assert.ok(!g.system.includes('BULK_RECORD_JOBS') && !g.readOnlySystem.includes('BULK_RECORD_JOBS'))
  const real = output().grant
  assert.deepEqual(real.unreachable.filter((u) => u.kind === 'collection').map((u) => u.name), ['bulk-job-results', 'bulk-jobs'])
})

test('agent-grant › --check on a stale manifest fails, and the committed manifest is current', () => {
  const { text } = output()
  assert.equal(stale(text, () => text), false)
  assert.equal(stale(text, () => text.replace('"VIEW_CREDENTIALS"', '"VIEW_SETUP"')), true)
  assert.equal(stale(text), false, 'run node scripts/agent-grant.mjs')
  const delegated = JSON.parse(readFileSync(MANIFEST, 'utf8')).permissions.delegated
  assert.ok(delegated.readOnlySystem.length <= 16)
  assert.ok(delegated.readOnlySystem.every((n) => !delegated.system.includes(n)))
})
