// Tests of scripts/jsonapi-lint.mjs (kn-dev spec p2/40 → Test map, "the lint"): a plain-JSON
// operation, a PUT, a lowercase implementation parameter and a 201 without Location each fail; a
// conforming operation passes. Run by `npm run check` (`node --test`).

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { readFileSync } from 'node:fs'
import { parse } from 'yaml'
import { AGENT_OUT, OUT, TREE_OUT, agentProblems, classifyParameter, lintDocument, lintRealtime, lintRepo, outputs, staleOutputs, toolsetProblems, treeProblems, treeState } from './jsonapi-lint.mjs'

const FILE = 'openapi/core/lint-test.yaml'
const DOC = '../../schemas/jsonapi/document.schema.json#/$defs'
const json = (schema) => ({ content: { 'application/vnd.api+json': { schema } } })
const error = { description: 'Error', ...json({ $ref: `${DOC}/errorDocument` }) }

/** A conforming create; `change` edits a deep copy. */
function document(change = () => {}, file = FILE) {
  const doc = {
    openapi: '3.1.0',
    info: { title: 'test', version: '1.0.0' },
    servers: [{ url: '/{tenantSlug}' }],
    paths: {
      '/api/widgets': {
        get: {
          operationId: 'listWidgets',
          'x-kn-caller': 'member',
          'x-kn-tree': { scope: 'reach' },
          'x-kn-agent': { expose: 'tool', tier: 'read', gate: 'none' },
          parameters: [
            { name: 'page[number]', in: 'query', schema: { type: 'string' } },
            { name: 'page[size]', in: 'query', schema: { type: 'string' } },
            { name: 'fields[{type}]', in: 'query', schema: { type: 'string' } },
            { name: 'filter[{field}][{op}]', in: 'query', schema: { type: 'string' } },
            { name: 'sort', in: 'query', schema: { type: 'string' } },
            { name: 'include', in: 'query', schema: { type: 'string' } },
            { name: 'fromVersion', in: 'query', required: true, schema: { type: 'string' } },
          ],
          responses: {
            200: { description: 'The list.', ...json({ $ref: `${DOC}/collectionDocument` }) },
            400: error,
            406: error,
          },
        },
        post: {
          operationId: 'createWidget',
          'x-kn-caller': 'admin',
          'x-kn-tree': { scope: 'root-only', until: 'p9/09' },
          'x-kn-agent': { expose: 'tool', tier: 'write', gate: 'none' },
          requestBody: json({ type: 'object' }),
          responses: {
            201: {
              description: 'Created.',
              headers: { Location: { schema: { type: 'string' } } },
              ...json({ allOf: [{ $ref: `${DOC}/resourceDocument` }, { properties: { data: { type: 'object' } } }] }),
            },
            409: error,
            415: error,
          },
        },
      },
      '/api/widgets/{id}': {
        delete: {
          operationId: 'deleteWidget',
          'x-kn-caller': 'platform',
          'x-kn-tree': { scope: 'root-only' },
          'x-kn-agent': { expose: 'never', reason: 'platform' },
          responses: { 204: { description: 'Deleted.' }, 404: error },
        },
      },
    },
  }
  change(doc)
  return lintDocument({ file, doc })
}

const rules = (result) => result.failures.map((f) => /\[([a-z-]+)\]/.exec(f)?.[1])

test('a conforming operation passes and is listed', () => {
  const { failures, operations } = document()
  assert.deepEqual(failures, [])
  assert.deepEqual(
    operations.map((o) => [o.method, o.path, o.caller, o.success, o.body]),
    [
      ['GET', '/api/widgets', 'member', 200, false],
      ['POST', '/api/widgets', 'admin', 201, true],
      ['DELETE', '/api/widgets/{id}', 'platform', 204, false],
    ],
  )
  assert.deepEqual(operations[0].families, ['fields', 'filter', 'include', 'page', 'sort'])
  assert.deepEqual(operations[0].parameters, [{ name: 'fromVersion', required: true }])
  assert.equal(operations[0].server, '/{tenantSlug}')
})

test('a plain-JSON operation fails', () => {
  const result = document((doc) => {
    doc.paths['/api/widgets'].get.responses[200] = { description: 'Plain.', content: { 'application/json': { schema: { type: 'object' } } } }
  })
  assert.deepEqual(rules(result), ['media-type'])
  assert.match(result.failures[0], /^openapi\/core\/lint-test\.yaml GET \/api\/widgets: \[media-type\]/)
})

test('a plain-JSON request body fails', () => {
  const result = document((doc) => {
    doc.paths['/api/widgets'].post.requestBody = { content: { 'application/json': { schema: { type: 'object' } } } }
  })
  assert.deepEqual(rules(result), ['media-type'])
})

test('a response that is not a document fails, and an error response must be the error document', () => {
  const result = document((doc) => {
    doc.paths['/api/widgets'].get.responses[200] = { description: 'x', ...json({ type: 'object' }) }
    doc.paths['/api/widgets'].get.responses[400] = { description: 'x', ...json({ $ref: `${DOC}/resourceDocument` }) }
  })
  assert.deepEqual(rules(result), ['document', 'document'])
})

test('a PUT fails', () => {
  const result = document((doc) => {
    doc.paths['/api/widgets/{id}'].put = {
      operationId: 'putWidget',
      'x-kn-caller': 'member',
      'x-kn-tree': { scope: 'root-only' },
      'x-kn-agent': { expose: 'tool', tier: 'write', gate: 'none' },
      requestBody: json({ type: 'object' }),
      responses: { 200: { description: 'x', ...json({ $ref: `${DOC}/resourceDocument` }) } },
    }
  })
  assert.deepEqual(rules(result), ['method'])
  assert.match(result.failures[0], / PUT \/api\/widgets\/\{id\}: \[method\]/)
})

test('a lowercase implementation parameter fails', () => {
  const result = document((doc) => {
    doc.paths['/api/widgets'].get.parameters.push({ name: 'from', in: 'query', schema: { type: 'string' } })
  })
  assert.deepEqual(rules(result), ['query-parameter'])
  assert.match(result.failures[0], /'from' is all lowercase/)
})

test('plain fields and an unknown page member fail', () => {
  const result = document((doc) => {
    doc.paths['/api/widgets'].get.parameters.push({ name: 'fields', in: 'query' }, { name: 'page[offset]', in: 'query' })
  })
  assert.deepEqual(rules(result), ['query-parameter', 'query-parameter'])
})

test('a 201 without Location fails unless x-kn-no-location says why', () => {
  const missing = document((doc) => {
    delete doc.paths['/api/widgets'].post.responses[201].headers
  })
  assert.deepEqual(rules(missing), ['location'])
  const excused = document((doc) => {
    delete doc.paths['/api/widgets'].post.responses[201].headers
    doc.paths['/api/widgets'].post['x-kn-no-location'] = 'Shown once; no read URL.'
  })
  assert.deepEqual(excused.failures, [])
  assert.equal(excused.operations[1].noLocation, 'Shown once; no read URL.')
})

test('a 204 with content and a missing x-kn-caller fail', () => {
  const result = document((doc) => {
    const del = doc.paths['/api/widgets/{id}'].delete
    del.responses[204] = { description: 'x', ...json({ $ref: `${DOC}/resourceDocument` }) }
    delete del['x-kn-caller']
  })
  // An operation without x-kn-caller is public or self (kn-dev spec p9/04 R3 (a)), so the tag fails too.
  assert.deepEqual(rules(result).sort(), ['caller', 'no-content', 'tree'])
})

test('a 304 is valid only without a body', () => {
  const empty = document((doc) => {
    doc.paths['/api/widgets'].get.responses[304] = { description: 'Not modified.' }
  })
  assert.deepEqual(empty.failures, [])
  const withBody = document((doc) => {
    doc.paths['/api/widgets'].get.responses[304] = {
      description: 'Not modified.',
      ...json({ $ref: `${DOC}/collectionDocument` }),
    }
  })
  assert.deepEqual(rules(withBody), ['no-content'])
})

test('a route outside /api is linted only with x-kn-jsonapi', () => {
  const plain = document((doc) => {
    doc.paths['/{slug}/token'] = { post: { 'x-kn-tree': { scope: 'public' }, responses: { 200: { description: 'x', content: { 'application/json': {} } } } } }
  })
  assert.deepEqual(plain.failures, [])
  const tagged = document((doc) => {
    doc.paths['/{slug}/token'] = { post: { 'x-kn-jsonapi': true, operationId: 't', 'x-kn-caller': 'member', 'x-kn-tree': { scope: 'root-only' }, 'x-kn-agent': { expose: 'never', reason: 'caller-credential' }, responses: { 200: { description: 'x', content: { 'application/json': {} } } } } }
  })
  assert.deepEqual(rules(tagged), ['media-type'])
})

test('parameter names are classified by the JSON:API rules', () => {
  assert.deepEqual(classifyParameter('include'), { family: 'include' })
  assert.deepEqual(classifyParameter('fields[accounts]'), { family: 'fields' })
  assert.deepEqual(classifyParameter('filter[key][in]'), { family: 'filter' })
  assert.deepEqual(classifyParameter('page[size]'), { family: 'page' })
  assert.deepEqual(classifyParameter('page[after]'), { family: 'page' })
  assert.deepEqual(classifyParameter('maxDepth'), { implementation: true })
  assert.ok(classifyParameter('force').error)
  assert.ok(classifyParameter('sort[x]').error)
})

test('every operation of the repo passes', () => {
  const { failures, operations } = lintRepo()
  assert.deepEqual(failures, [])
  assert.ok(operations.length > 0)
})

// The rule `agent` (kn-dev spec p8/04 → Test map R1–R6, R11).
const AREAS = [{ name: 'widgets-admin', files: ['openapi/identity/widgets.yaml'], paths: ['/api/admin/widgets'], collections: ['widgets'] }]
// A tag with a tier and no `gate` member gets `gate: none` (spec p8/05 C4), so the p8/04 cases
// read as before; a case about the gate passes its own.
const withGate = (tag) => (tag && tag.tier !== undefined && !('gate' in tag) ? { ...tag, gate: 'none' } : tag)
const SETS = ['records', 'me']
const PERMISSIONS = new Set(['VIEW_SETUP', 'KN_FILES__USE'])
const problems = (method, tag, { file = FILE, path = '/api/widgets' } = {}) =>
  agentProblems({ file, method, path, op: tag === undefined ? {} : { 'x-kn-agent': withGate(tag) }, areas: AREAS, sets: SETS, permissions: PERMISSIONS })

test('agent › an operation without x-kn-agent fails', () => {
  const result = document((doc) => {
    delete doc.paths['/api/widgets'].get['x-kn-agent']
  })
  assert.deepEqual(rules(result), ['agent'])
  assert.match(result.failures[0], /^openapi\/core\/lint-test\.yaml GET \/api\/widgets: \[agent\] x-kn-agent is required/)
})

test('agent › a module route without x-kn-agent fails, and one with it is listed', () => {
  const doc = {
    openapi: '3.1.0',
    info: { title: 'module', version: '1.0.0' },
    servers: [{ url: '/{tenantSlug}/modules/kn-widgets' }],
    paths: {
      '/widgets': { get: { operationId: 'listWidgets', 'x-kn-caller': 'member', 'x-kn-tree': { scope: 'root-only' }, responses: { 200: { description: 'x' } } } },
      '/widgets/{id}': { delete: { operationId: 'deleteWidget', 'x-kn-tree': { scope: 'self' }, 'x-kn-agent': { expose: 'tool', tier: 'write', gate: 'none' }, responses: { 204: { description: 'x' } } } },
    },
  }
  const result = lintDocument({ file: 'openapi/modules/kn-widgets.yaml', doc })
  assert.deepEqual(rules(result), ['agent'])
  assert.match(result.failures[0], /^openapi\/modules\/kn-widgets\.yaml GET \/widgets: \[agent\]/)
  assert.deepEqual(result.operations, [], 'a module route is not a JSON:API operation')
  assert.deepEqual(
    result.agentOperations.map((o) => [o.method, o.path, o.agent?.expose]),
    [
      ['GET', '/widgets', undefined],
      ['DELETE', '/widgets/{id}', 'tool'],
    ],
  )
})

test('agent › tier with never fails; never without reason fails; an extra member fails', () => {
  assert.equal(problems('GET', { expose: 'never', reason: 'platform', tier: 'read' }).length > 0, true)
  assert.equal(problems('GET', { expose: 'never' }).length > 0, true)
  assert.equal(problems('GET', { expose: 'tool', tier: 'read', reason: 'secret' }).length > 0, true)
  assert.equal(problems('GET', { expose: 'tool' }).length > 0, true, 'a tool needs a tier')
  assert.match(problems('GET', { expose: 'tool', tier: 'read', why: 'x' }).join(), /additional properties: why/)
  assert.deepEqual(problems('GET', { expose: 'never', reason: 'platform', detail: 'Platform tier.' }), [])
})

test('agent › GET with write fails; compute-only POST read needs detail', () => {
  assert.match(problems('GET', { expose: 'tool', tier: 'write' }).join(), /tier of a GET must be read/)
  assert.match(problems('GET', { expose: 'tool', tier: 'plan' }).join(), /tier of a GET must be read/)
  assert.match(problems('POST', { expose: 'tool', tier: 'read' }).join(), /needs a detail/)
  assert.deepEqual(problems('POST', { expose: 'tool', tier: 'read', detail: 'Compiles the formula; stores nothing.' }), [])
  assert.match(problems('PATCH', { expose: 'tool', tier: 'read', detail: 'x' }).join(), /PATCH must be write or plan/)
  assert.deepEqual(problems('DELETE', { expose: 'tool', tier: 'plan' }), [])
})

test('agent › an unknown reason fails', () => {
  assert.match(problems('GET', { expose: 'never', reason: 'too-hard' }).join(), /reason must be equal to one of the allowed values/)
  assert.match(problems('GET', { expose: 'sometimes', tier: 'read' }).join(), /expose must be equal to one of the allowed values/)
})

test('agent › refused and human-approval are reasons (Craig, 2026-12-01)', () => {
  for (const reason of ['refused', 'human-approval']) {
    assert.deepEqual(problems('POST', { expose: 'never', reason, detail: 'Kn-dev spec p5/01 C12.' }), [], reason)
  }
})

test('agent › records outside records.yaml fails; config outside config*.yaml fails', () => {
  assert.match(problems('GET', { expose: 'records', tier: 'read' }).join(), /records is only for openapi\/core\/records\.yaml/)
  assert.deepEqual(problems('GET', { expose: 'records', tier: 'read' }, { file: 'openapi/core/records.yaml' }), [])
  assert.match(problems('GET', { expose: 'config', tier: 'read' }).join(), /config is only for/)
  for (const file of ['openapi/core/config.yaml', 'openapi/core/config-plans.yaml', 'openapi/core/collections.yaml']) {
    assert.deepEqual(problems('POST', { expose: 'config', tier: 'plan' }, { file }), [], file)
  }
})

test('agent › a security-area write that is not plan fails', () => {
  const byFile = { file: 'openapi/identity/widgets.yaml', path: '/{slug}/widget-resets' }
  assert.match(problems('POST', { expose: 'tool', tier: 'write' }, byFile).join(), /security area widgets-admin/)
  assert.deepEqual(problems('POST', { expose: 'tool', tier: 'plan' }, byFile), [])
  assert.deepEqual(problems('GET', { expose: 'tool', tier: 'read' }, byFile), [])
  assert.deepEqual(problems('POST', { expose: 'never', reason: 'secret' }, byFile), [])
  const byPath = { path: '/api/admin/widgets/{id}' }
  assert.match(problems('PATCH', { expose: 'tool', tier: 'write' }, byPath).join(), /security area/)
  assert.deepEqual(problems('PATCH', { expose: 'tool', tier: 'write' }, { path: '/api/admin/widgets-other' }), [], 'a prefix matches whole segments')
})

// Spec p8/05 → Test map C4, C7.
test('agent › a generated operation without gate fails; an unknown permission in a gate fails; destructive on a read fails', () => {
  assert.match(problems('GET', { expose: 'tool', tier: 'read', gate: undefined }).join(), /required property 'gate'/)
  assert.deepEqual(problems('GET', { expose: 'tool', tier: 'read', gate: { system: 'VIEW_SETUP' } }), [])
  assert.match(problems('GET', { expose: 'tool', tier: 'read', gate: { system: 'NO_SUCH' } }).join(), /unknown permission NO_SUCH/)
  assert.deepEqual(problems('GET', { expose: 'tool', tier: 'read', gate: { system: 'KN_FILES__USE' } }), [], 'a module permission')
  assert.match(problems('GET', { expose: 'tool', tier: 'read', gate: { collection: 'orders' } }).join(), /action/, 'a collection gate names its action')
  assert.match(problems('GET', { expose: 'tool', tier: 'read', gate: { collection: '{collection}', action: 'read' } }).join(), /path parameter \{collection\}/)
  assert.deepEqual(problems('GET', { expose: 'records', tier: 'read', gate: { collection: '{collection}', action: 'read' } }, { file: 'openapi/core/records.yaml', path: '/api/{collection}/_history' }), [])
  assert.match(problems('GET', { expose: 'tool', tier: 'read', destructive: true }).join(), /destructive is only for tier write/)
  assert.match(problems('DELETE', { expose: 'tool', tier: 'plan', destructive: false }).join(), /destructive is only for tier write/)
  assert.deepEqual(problems('POST', { expose: 'tool', tier: 'write', destructive: true }), [])
})

test('agent › a long or inward text needs an about; an about names no document of ours', () => {
  const op = (tag, texts = {}) => ({ ...texts, 'x-kn-agent': { expose: 'tool', tier: 'read', gate: 'none', toolset: 'me', ...tag } })
  const check = (o) => agentProblems({ file: 'openapi/core/widgets.yaml', method: 'GET', path: '/api/widgets', op: o, areas: AREAS, sets: SETS, permissions: PERMISSIONS }).join('; ')
  assert.equal(check(op({}, { summary: 'The widgets.', description: 'Newest first.' })), '')
  assert.equal(check(op({}, { summary: 'x'.repeat(100), description: 'x'.repeat(398) })), '', '500 with the line between them')
  assert.match(check(op({}, { summary: 'x'.repeat(100), description: 'x'.repeat(399) })), /needs an about: the summary and description are 501 characters/)
  assert.equal(check(op({ about: 'The widgets.' }, { summary: 'x'.repeat(600) })), '')
  for (const inward of ['One widget (C24).', 'One widget (kn-dev spec p8/41).', 'As spec p2/31 has it.', 'Rule R13 decides.', 'As catalog::agent_reads does.']) {
    assert.match(check(op({}, { summary: inward })), /needs an about: the summary or description names our own documents/, inward)
    assert.match(check(op({ about: inward })), /about names our own documents/, inward)
  }
  assert.match(check(op({ about: '' })), /about/)
  assert.match(check(op({ about: 'x'.repeat(501) })), /about/)
  assert.match(check({ 'x-kn-agent': { expose: 'tool', tier: 'read', gate: 'none', about: 'No tool shows it.' } }), /about is only for an operation with a toolset/)
  assert.match(check({ 'x-kn-agent': { expose: 'never', reason: 'platform', about: 'No tool.' } }), /x-kn-agent/)
  assert.equal(check({ summary: 'x'.repeat(600), 'x-kn-agent': { expose: 'tool', tier: 'read', gate: 'none' } }), '', 'without a toolset there is no tool')
})

test('agent › every toolset is on one address', () => {
  assert.deepEqual(toolsetProblems([{ name: 'me', server: 'user' }, { name: 'admin', server: 'admin' }]), [])
  assert.match(toolsetProblems([{ name: 'me' }]).join(), /toolset me needs a server, user or admin/)
  assert.match(toolsetProblems([{ name: 'me', server: 'both' }]).join(), /got both/)
})

test('agent › an unlisted toolset fails; a toolset on never fails', () => {
  assert.deepEqual(problems('GET', { expose: 'tool', tier: 'read', toolset: 'me' }), [])
  assert.match(problems('GET', { expose: 'tool', tier: 'read', toolset: 'elsewhere' }).join(), /toolset elsewhere is not in/)
  assert.ok(problems('GET', { expose: 'never', reason: 'platform', toolset: 'me' }).length > 0)
  assert.ok(problems('GET', { expose: 'never', reason: 'platform', gate: 'none' }).length > 0, 'a gate on never fails too')
})

test('the operations list carries agent; a stale generated file fails --check', () => {
  const { operations } = document()
  assert.deepEqual(operations.map((o) => o.agent?.expose), ['tool', 'tool', 'never'])
  const result = lintRepo()
  for (const o of result.operations) assert.ok(o.agent, `${o.method} ${o.path} carries agent`)
  for (const o of result.agentOperations) assert.ok(o.agent, `${o.method} ${o.path} carries agent`)
  assert.ok(result.agentOperations.some((o) => o.file.startsWith('openapi/modules/')), 'module routes are listed')
  const files = outputs(result)
  assert.deepEqual([...files.keys()], [OUT, AGENT_OUT, TREE_OUT])
  assert.deepEqual(staleOutputs(result, (p) => files.get(p)), [])
  assert.deepEqual(staleOutputs(result, (p) => (p === AGENT_OUT ? '{}' : files.get(p))), ['generated/agent-operations.json'])
  assert.deepEqual(staleOutputs(result), [], 'the committed files are current: run npm run generate')
})

// The rule `tree` (kn-dev spec p9/04 → Test map R1–R3, R5, R6).
const STATE = { enforcingOwners: ['core'], selfVerifying: [], pendingSlices: ['p9/05', 'p9/06'] }
const tree = (tag, rest = {}, owner = 'core', state = STATE) =>
  treeProblems({ owner, op: { 'x-kn-caller': 'member', ...rest, ...(tag === undefined ? {} : { 'x-kn-tree': tag }) }, state })

test('jsonapi-lint › tree › an operation without x-kn-tree fails', () => {
  const jsonapi = document((doc) => {
    delete doc.paths['/api/widgets'].get['x-kn-tree']
  })
  assert.deepEqual(rules(jsonapi), ['tree'])
  assert.match(jsonapi.failures[0], /^openapi\/core\/lint-test\.yaml GET \/api\/widgets: \[tree\] x-kn-tree is required/)
  const oidc = lintDocument({
    file: 'openapi/identity/oidc-test.yaml',
    doc: { openapi: '3.1.0', info: { title: 'oidc', version: '1' }, servers: [{ url: '{issuer}' }], paths: { '/{slug}/token': { post: { operationId: 'token', responses: { 200: { description: 'x' } } } } } },
  })
  assert.deepEqual(rules(oidc), ['tree'])
  const module = lintDocument({
    file: 'openapi/modules/kn-widgets.yaml',
    doc: { openapi: '3.1.0', info: { title: 'm', version: '1' }, servers: [{ url: '/{tenantSlug}/modules/kn-widgets' }], paths: { '/widgets': { get: { operationId: 'listWidgets', 'x-kn-caller': 'member', 'x-kn-agent': { expose: 'never', reason: 'platform' }, responses: { 200: { description: 'x' } } } } } },
  })
  assert.deepEqual(rules(module), ['tree'])
  const realtime = lintRealtime({ doc: { channels: { realtime: { address: '/{slug}/ws/realtime' } } }, state: STATE })
  assert.equal(realtime.failures.length, 1)
  assert.match(realtime.failures[0], /channel realtime: \[tree\] x-kn-tree is required/)
})

test('jsonapi-lint › tree › an unknown scope fails; an extra member fails', () => {
  assert.equal(tree({ scope: 'everyone' }).length, 1)
  assert.match(tree({ scope: 'everyone' })[0], /scope must be equal to one of the allowed values/)
  assert.match(tree({ scope: 'reach', note: 'x' })[0], /additional properties: note/)
  assert.match(tree({ until: 'p9/05' })[0], /required property 'scope'/)
  assert.deepEqual(tree({ scope: 'reach', detail: 'Records.' }), [])
})

test('jsonapi-lint › tree › public with a member caller fails', () => {
  assert.match(tree({ scope: 'public' })[0], /public needs no caller credential/)
  assert.match(tree({ scope: 'self' }, { 'x-kn-caller': 'anonymous' })[0], /must be public/)
  assert.deepEqual(tree({ scope: 'public' }, { 'x-kn-caller': 'public' }), [])
  assert.deepEqual(tree({ scope: 'self' }, { 'x-kn-caller': undefined }), [])
  assert.match(tree({ scope: 'root-only' }, { 'x-kn-caller': undefined })[0], /without x-kn-caller is public or self/)
})

test('jsonapi-lint › tree › a platform operation must be root-only', () => {
  assert.match(tree({ scope: 'self' }, { 'x-kn-caller': 'platform' })[0], /platform operation must be root-only/)
  assert.deepEqual(tree({ scope: 'root-only' }, { 'x-kn-caller': 'platform' }), [])
})

test('jsonapi-lint › tree › a module-principal operation must be root-only', () => {
  const rest = { 'x-kn-agent': { expose: 'never', reason: 'module-principal' } }
  assert.match(tree({ scope: 'reach' }, rest)[0], /module-principal operation must be root-only/)
  assert.deepEqual(tree({ scope: 'root-only' }, rest), [])
})

test('jsonapi-lint › tree › until on reach fails; until naming a slice not pending fails', () => {
  assert.match(tree({ scope: 'reach', until: 'p9/05' })[0], /until is only on root-only/)
  assert.match(tree({ scope: 'root-only', until: 'p9/08' })[0], /until p9\/08 is not a pending slice/)
  assert.match(tree({ scope: 'root-only', until: 'later' })[0], /until must match pattern/)
  assert.deepEqual(tree({ scope: 'root-only', until: 'p9/06' }), [])
})

test('jsonapi-lint › tree › reach on an owner that does not enforce fails', () => {
  assert.match(tree({ scope: 'reach' }, {}, 'kn-identity')[0], /reach on kn-identity, which does not enforce the reach/)
  assert.match(tree({ scope: 'subtree-admin' }, {}, 'module:kn-files')[0], /subtree-admin on module:kn-files/)
  assert.deepEqual(tree({ scope: 'self' }, {}, 'kn-identity'), [])
  assert.deepEqual(tree({ scope: 'subtree-admin' }), [])
})

test('jsonapi-lint › tree › tree-state lists parse; removing a pending slice fails its until', () => {
  const state = treeState()
  assert.deepEqual(state.enforcingOwners, ['core', 'kn-identity', 'module:kn-files', 'module:kn-mcp'])
  assert.deepEqual(state.pendingSlices, ['p9/09'])
  for (const s of state.selfVerifying) assert.ok(s.owner && s.method && s.pattern && s.reason, JSON.stringify(s))
  const fewer = { ...state, pendingSlices: state.pendingSlices.filter((s) => s !== 'p9/09') }
  assert.deepEqual(tree({ scope: 'root-only', until: 'p9/09' }, {}, 'core', state), [])
  assert.match(tree({ scope: 'root-only', until: 'p9/09' }, {}, 'core', fewer)[0], /until p9\/09 is not a pending slice/)
  // Kn-dev spec p9/05 R4, p9/06 R66, p9/07: slices 05 to 07 are built, so an operation still
  // tagged until one of them fails.
  for (const built of ['p9/05', 'p9/06', 'p9/07']) {
    const message = new RegExp(`until ${built.replace('/', '\\/')} is not a pending slice`)
    assert.match(tree({ scope: 'root-only', until: built }, {}, 'core', state)[0], message)
  }
})

test('jsonapi-lint › the tree operations carry owner, base, tenant and pattern', () => {
  const { treeOperations } = document()
  assert.deepEqual(
    treeOperations.map((o) => [o.owner, o.base, o.tenant, o.pattern, o.method, o.tree.scope]),
    [
      ['core', 'root', true, '/api/widgets', 'GET', 'reach'],
      ['core', 'root', true, '/api/widgets', 'POST', 'root-only'],
      ['core', 'root', true, '/api/widgets/{id}', 'DELETE', 'root-only'],
    ],
  )
  const { treeOperations: all } = lintRepo()
  const find = (owner, method, pattern) => all.find((o) => o.owner === owner && o.method === method && o.pattern === pattern)
  assert.ok(find('core', 'GET', '/api/{collection}/{id}'), "core's records")
  assert.ok(find('kn-edge', 'GET', '/.well-known/oauth-protected-resource/{tenantSlug}/modules/{rest}'), "the edge's metadata")
  assert.equal(find('kn-edge', 'GET', '/.well-known/oauth-protected-resource/{tenantSlug}/modules/{rest}').tenant, false)
  assert.ok(find('module:kn-mcp', 'POST', '/modules/kn-mcp'), "kn-mcp's / has no trailing slash")
  const identity = find('kn-identity', 'POST', '/claim-links')
  assert.deepEqual([identity.base, identity.tenant], ['issuer', true])
  const socket = find('core', 'GET', '/ws/realtime')
  assert.deepEqual([socket.operationId, socket.file, socket.tenant], ['realtimeSocket', 'asyncapi/realtime.v1.yaml', true])
  const files = outputs(lintRepo())
  assert.deepEqual(staleOutputs(lintRepo(), (p) => (p === TREE_OUT ? '{}' : files.get(p))), ['generated/tree-operations.json'])
})

test('documented record collections validate their concrete agent gate without adding router operations', () => {
  const file = 'openapi/collections/widgets.yaml';
  const projected = (collection) => document((doc) => {
    delete doc.paths['/api/widgets'].post;
    delete doc.paths['/api/widgets/{id}'];
    doc.paths['/api/widgets'].get['x-kn-agent'] = { expose: 'records', tier: 'read', gate: { collection, action: 'read' } };
  }, file);
  const checked = projected('widgets');
  assert.deepEqual(checked.failures, []);
  assert.deepEqual(checked.operations, []);
  assert.deepEqual(checked.agentOperations, []);
  assert.deepEqual(checked.treeOperations, []);
  assert.match(projected('other').failures.join(), /gate must name the documented collection/);
});


test('LLM collection documents match the seeded resource and agent policies', () => {
  for (const name of ['llm-models', 'llm-prompts', 'llm-calls', 'llm-recordings', 'llm-protocols']) {
    const metadata = JSON.parse(readFileSync(`../kn-core/metadata/system/collections/${name}.json`, 'utf8'));
    const doc = parse(readFileSync(`openapi/collections/${name}.yaml`, 'utf8'));
    const list = doc.paths[`/api/${name}`];
    const item = doc.paths[`/api/${name}/{id}`];
    assert.equal(doc.components.schemas.Resource.properties.type.const, name);
    assert.equal(item.parameters[0].schema['x-kn-id-prefix'], metadata.idPrefix);
    for (const operation of [list.get, item.get]) assert.equal(operation['x-kn-agent'].gate.collection, name);
    if (metadata.readOnly) {
      assert.equal(list.post, undefined);
      assert.equal(item.patch, undefined);
      assert.equal(item.delete, undefined);
    } else {
      assert.ok(list.post && item.patch && item.delete);
      for (const operation of [list.post, item.patch, item.delete]) {
        assert.equal(metadata.agent.write, operation['x-kn-agent'].tier ?? operation['x-kn-agent'].expose);
      }
    }
  }
});
