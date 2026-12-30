// Tests of scripts/agent-surface.mjs (kn-dev spec p8/04 → Test map R9). Run by `npm run check`.

import assert from 'node:assert/strict'
import { test } from 'node:test'
import { REPORT, SURFACE, TOOLS, outputs, report, stale, surface } from './agent-surface.mjs'
import { builder, collisions, snakeCase } from './agent-tools.mjs'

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
  const files = outputs(input, { operations: [], components: {} })
  assert.deepEqual([...files.keys()], [SURFACE, REPORT, TOOLS])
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

// Spec p8/05 → Test map C1, C2.
const TOOL_FILES = {
  'openapi/core/widgets.yaml': {
    paths: {
      '/api/widgets/{id}': {
        parameters: [{ $ref: '#/components/parameters/id' }],
        get: {
          operationId: 'getWidget',
          summary: 'One widget.',
          description: 'x'.repeat(1200),
          parameters: [{ $ref: '../common/jsonapi.yaml#/components/parameters/fieldsByType' }, { name: 'If-Match', in: 'header', schema: { type: 'string' } }],
          responses: { 200: { content: { 'application/vnd.api+json': { schema: { type: 'object' } } } } },
        },
        patch: {
          operationId: 'updateWidget',
          requestBody: { required: true, content: { 'application/vnd.api+json': { schema: { $ref: 'https://schemas.kelta.io/kn-protocol/schemas/widgets/widget.v1.schema.json#/$defs/update' } } } },
          responses: { 204: { description: 'Done.' } },
        },
      },
    },
    components: { parameters: { id: { name: 'id', in: 'path', required: true, schema: { type: 'string' } } } },
  },
  'openapi/common/jsonapi.yaml': { components: { parameters: { fieldsByType: { name: 'fields[{type}]', in: 'query', schema: { type: 'string' } } } } },
  'schemas/widgets/widget.v1.schema.json': {
    $defs: {
      update: { type: 'object', properties: { data: { $ref: '#/$defs/data' } } },
      data: { type: 'object', properties: { type: { const: 'widgets' }, attributes: { $ref: 'widget-attributes.v1.schema.json' } } },
    },
  },
  'schemas/widgets/widget-attributes.v1.schema.json': { type: 'object', properties: { name: { type: 'string' } } },
}

const toolOps = [
  { server: '/{tenantSlug}', method: 'GET', path: '/api/widgets/{id}', operationId: 'getWidget', file: 'openapi/core/widgets.yaml', agent: { expose: 'tool', tier: 'read', gate: 'none', toolset: 'me' } },
  { server: '/{tenantSlug}', method: 'PATCH', path: '/api/widgets/{id}', operationId: 'updateWidget', file: 'openapi/core/widgets.yaml', agent: { expose: 'tool', tier: 'write', gate: 'none' } },
  { server: '{issuer}', method: 'POST', path: '/{slug}/tokens', operationId: 'mint', file: 'openapi/identity/tokens.yaml', agent: { expose: 'never', reason: 'caller-credential' } },
]

test('agent-surface › writes agent-tools with every tool, records and config operation and its components', () => {
  const doc = builder((file) => TOOL_FILES[file]).document(toolOps)
  assert.deepEqual(doc.operations.map((o) => o.name), ['get_widget', 'update_widget'], 'never is left out')
  const [get, update] = doc.operations
  assert.deepEqual(get.tag, toolOps[0].agent, 'the tag as written')
  assert.equal(get.description.length, 1200, 'no text is cut: the lint asks for an about instead (kn-dev spec p8/41 R13)')
  assert.deepEqual(get.parameters.map((p) => [p.name, p.in, p.required, p.family]), [
    ['id', 'path', true, undefined],
    ['fields[{type}]', 'query', false, 'fields'],
    ['If-Match', 'header', false, undefined],
  ])
  assert.deepEqual([get.success, get.successMediaType], [200, 'application/vnd.api+json'])
  assert.deepEqual([update.success, update.successMediaType], [204, null])
  assert.deepEqual(update.body, { mediaType: 'application/vnd.api+json', required: true, schema: { $ref: 'schemas/widgets/widget.v1.schema.json#/$defs/update' } })
  assert.deepEqual(Object.keys(doc.components), [
    'schemas/widgets/widget-attributes.v1.schema.json#',
    'schemas/widgets/widget.v1.schema.json#/$defs/data',
    'schemas/widgets/widget.v1.schema.json#/$defs/update',
  ], 'every reached schema once, keyed by its file and pointer; an absolute $id resolves in kn-protocol')
  assert.deepEqual(doc.components['schemas/widgets/widget.v1.schema.json#/$defs/data'].properties.attributes, { $ref: 'schemas/widgets/widget-attributes.v1.schema.json#' })
})

test('agent-surface › --check on a stale agent-tools.json fails', () => {
  const files = outputs()
  assert.deepEqual(stale(files, (p) => (p === TOOLS ? '{}' : files.get(p))), ['generated/agent-tools.json'])
  const { operations, components } = JSON.parse(files.get(TOOLS))
  assert.ok(operations.some((o) => o.name === 'revert_record' && o.tag.destructive === true))
  assert.ok(operations.every((o) => ['tool', 'records', 'config'].includes(o.tag.expose)))
  const refs = JSON.stringify(operations).match(/"\$ref":"[^"]+"/g) ?? []
  for (const r of refs) assert.ok(JSON.parse(`{${r}}`).$ref in components, r)
})

test('agent-surface › two operations with one snake_case name fail', () => {
  assert.equal(snakeCase('listRecordVersions'), 'list_record_versions')
  assert.equal(snakeCase('getMyPermissions'), 'get_my_permissions')
  assert.equal(snakeCase('createOidcProviderDiscovery'), 'create_oidc_provider_discovery')
  const twins = [
    { operationId: 'getWidgetA', file: 'x', agent: { expose: 'tool', tier: 'read', gate: 'none' } },
    { operationId: 'getWidget_a', file: 'x', agent: { expose: 'tool', tier: 'read', gate: 'none' } },
  ]
  assert.deepEqual(collisions(twins), ['get_widget_a: getWidgetA, getWidget_a'])
  assert.throws(() => outputs({ operations: twins.map((o) => ({ ...o, server: '/', method: 'GET', path: '/api/w' })), collections: [] }, { operations: [], components: {} }), /snake_case/)
})
