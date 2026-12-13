// Tests of scripts/tree-parity.mjs (kn-dev spec p9/04 → Test map R3a, R7). Run by `npm run check`.

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { REPORT, outputs, registry, registryProblems, report, routeOf, stale } from './tree-parity.mjs'

const entry = (owner, method, pattern, scope, extra = {}) => ({
  owner,
  base: owner === 'kn-identity' ? 'issuer' : 'root',
  tenant: true,
  pattern,
  method,
  operationId: `${method.toLowerCase()}${pattern.replace(/[^a-z]/gi, '')}`,
  file: `openapi/${owner === 'core' ? 'core' : 'identity'}/test.yaml`,
  tree: { scope, ...extra },
})

const routes = [
  { id: 'core.api', owner: 'core', base: 'root', tenant: true, path: '/api/**', auth: 'guest' },
  { id: 'core.api.admin', owner: 'core', base: 'root', tenant: true, path: '/api/admin/**', auth: 'required' },
  { id: 'core.hooks', owner: 'core', base: 'root', tenant: true, path: '/hooks/*', methods: ['POST'], auth: 'public' },
  { id: 'identity.tenant', owner: 'kn-identity', base: 'issuer', tenant: true, path: '/**', auth: 'public' },
  { id: 'identity.sessions', owner: 'kn-identity', base: 'issuer', tenant: true, path: '/device-sessions/*', methods: ['GET', 'DELETE'], auth: 'required' },
]
const state = {
  enforcingOwners: ['core'],
  selfVerifying: [{ owner: 'kn-identity', method: 'GET', pattern: '/userinfo', reason: 'Verifies its own bearer.' }],
  pendingSlices: ['p9/05', 'p9/06'],
}

test('tree-parity › the most specific registry route of the owner is taken', () => {
  assert.equal(routeOf(routes, entry('core', 'GET', '/api/admin/widgets', 'root-only')).id, 'core.api.admin')
  assert.equal(routeOf(routes, entry('core', 'GET', '/api/{collection}', 'reach')).id, 'core.api')
  assert.equal(routeOf(routes, entry('kn-identity', 'GET', '/device-sessions/{id}', 'self')).id, 'identity.sessions')
  // A method the route does not list falls through to the catch-all.
  assert.equal(routeOf(routes, entry('kn-identity', 'POST', '/device-sessions/{id}', 'self')).id, 'identity.tenant')
  // Another owner's routes never serve an entry.
  assert.equal(routeOf(routes, { ...entry('kn-notify', 'GET', '/api/notify/x', 'root-only') }), undefined)
})

test('tree-parity › a non-public entry on a public registry route fails', () => {
  const problems = registryProblems({ operations: [entry('kn-identity', 'GET', '/admin/widgets', 'root-only')], routes, state: { ...state, selfVerifying: [] } })
  assert.equal(problems.length, 1)
  assert.match(problems[0], /lands on identity\.tenant, auth public/)
  assert.match(registryProblems({ operations: [entry('kn-notify', 'GET', '/api/notify/x', 'self')], routes, state: { ...state, selfVerifying: [] } })[0], /no registry route of kn-notify/)
  // A public entry is never checked.
  assert.deepEqual(registryProblems({ operations: [entry('core', 'POST', '/hooks/{flow}', 'public')], routes, state: { ...state, selfVerifying: [] } }), [])
})

test('tree-parity › a selfVerifying entry passes', () => {
  const operations = [entry('kn-identity', 'GET', '/userinfo', 'self'), entry('kn-identity', 'GET', '/device-sessions/{id}', 'self')]
  assert.deepEqual(registryProblems({ operations, routes, state }), [])
  // The list holds exceptions only: a listed entry on a verified route, or one that names no operation, fails.
  const listed = { ...state, selfVerifying: [...state.selfVerifying, { owner: 'kn-identity', method: 'GET', pattern: '/device-sessions/{id}', reason: 'x' }] }
  assert.match(registryProblems({ operations, routes, state: listed })[0], /listed in selfVerifying but identity\.sessions is auth required/)
  assert.match(registryProblems({ operations: operations.slice(1), routes, state })[0], /selfVerifying kn-identity GET \/userinfo names no operation/)
})

test('tree-parity › --check on the real registry passes', () => {
  const r = registry()
  assert.ok(r.some((x) => x.id === 'identity.tenant' && x.owner === 'kn-identity'), 'package routes carry their file owner')
  assert.ok(r.some((x) => x.owner === 'module:kn-files'), 'module routes are derived')
  const { readFileSync } = process.getBuiltinModule('node:fs')
  const read = (p) => JSON.parse(readFileSync(new URL(`../${p}`, import.meta.url), 'utf8'))
  const problems = registryProblems({ operations: read('generated/tree-operations.json').operations, routes: r, state: read('schemas/tree/tree-state.json') })
  assert.deepEqual(problems, [])
})

test('tree-parity › writes counts, files, pending by slice and collections', () => {
  const operations = [
    entry('core', 'GET', '/api/{collection}', 'reach'),
    entry('core', 'GET', '/api/_search', 'root-only', { until: 'p9/05' }),
    entry('kn-identity', 'GET', '/device-sessions/{id}', 'self'),
  ]
  const collections = [
    { name: 'widgets', treeScope: 'root', treeReads: null },
    { name: 'audit', treeScope: 'root', treeReads: null },
  ]
  const md = report({ operations, collections, state })
  assert.match(md, /^# Tree surface/)
  assert.match(md, /\| core \| 1 \| 0 \| 0 \| 1 \| 0 \| 2 \|/)
  assert.match(md, /\| \*\*All\*\* \| \*\*1\*\* \| \*\*1\*\* \| \*\*0\*\* \| \*\*1\*\* \| \*\*0\*\* \| \*\*3\*\* \|/)
  assert.match(md, /### p9\/05 \(1\)\n\n\| Owner \| Method \| Path \| Operation \|\n\|---\|---\|---\|---\|\n\| core \| GET \| `\/\{slug\}\/api\/_search` \|/)
  assert.match(md, /### p9\/06 \(0\)\n\nNone\./)
  assert.match(md, /#### `openapi\/identity\/test\.yaml`/)
  assert.match(md, /\| GET \| `\{issuer\}\/\{slug\}\/device-sessions\/\{id\}` \| .* \| self \|  \|/)
  assert.match(md, /\| audit \| root \|  \|\n\| widgets \| root \|  \|/)
  assert.match(md, /1 `reach` operations \(on collections whose `treeScope` is not `root`: 0 of 2 system collections/)
})

test('tree-parity › --check fails on a stale report', () => {
  const files = outputs()
  assert.deepEqual([...files.keys()], [REPORT])
  assert.deepEqual(stale(files, () => ''), ['../reports/tree-parity.md'])
  assert.deepEqual(stale(files), [], 'the committed report is current: run node scripts/tree-parity.mjs')
})
