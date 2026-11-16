import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'

const read = (path) => JSON.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
const view = read('schemas/ui/view.v1.schema.json')
const render = read('schemas/ui/view-render.v1.schema.json')
const validation = read('schemas/ui/view-validation.v1.schema.json')
const target = read('schemas/ui/ui-route-target.v1.schema.json')
ajv.addSchema(view)
ajv.addSchema(render)
ajv.addSchema(validation)
const checkView = ajv.getSchema(view.$id)
const checkRender = ajv.getSchema(render.$id)
const checkTarget = ajv.compile(target)
const corpus = read('schemas/ui/view-corpus.v1.json')

test('the corpus agrees with the structural schema', () => {
  for (const item of corpus.cases) {
    assert.equal(checkView(item.definition), item.schemaValid, item.name)
    assert.equal(item.valid, item.errors.length === 0, item.name)
  }
})

test('every corpus code is a published diagnostic', () => {
  const codes = new Set(validation.$defs.code.enum)
  for (const item of corpus.cases) for (const error of item.errors) assert.ok(codes.has(error.code), error.code)
})

const stamp = {
  viewId: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c2901', viewVersion: 3,
  tenantId: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c2902', subjectId: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c2903',
  tenantIncarnation: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c2904', globalIncarnation: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c2905',
  authzRevision: '0', catalogGeneration: '1', limitGeneration: '1', globalGeneration: '9223372036854775807', schemaEpoch: 1,
}
const limits = {
  maxBytes: 262144, maxNodes: 500, maxDepth: 32, maxSources: 12, maxActions: 64, maxSourceConcurrency: 4,
  maxSourcePageSize: 200, maxBindingSegments: 16, sourceTimeoutMs: 5000, maxActionsPerEvent: 8,
}
const document = {
  jsonapi: { version: '1.1' },
  data: {
    type: 'view-renders', id: 'core.work-queue',
    attributes: { contractVersion: 1, viewVersion: 3, area: 'app', contentHash: 'a'.repeat(64), definition: view.examples[0] },
    meta: { viewStamp: stamp, effectiveLimits: limits },
  },
}

test('a render carries the definition, one stamp and complete limits', () => {
  assert.equal(checkRender(document), true, JSON.stringify(checkRender.errors))
})

test('a render never carries a grant, a record or an unknown member', () => {
  const extra = (patch) => structuredClone({ ...document, data: { ...document.data, ...patch } })
  assert.equal(checkRender(extra({ attributes: { ...document.data.attributes, requiredPermission: 'VIEW_SETUP' } })), false)
  assert.equal(checkRender(extra({ meta: { viewStamp: { ...stamp, permissions: [] }, effectiveLimits: limits } })), false)
  const { maxBytes: _, ...partial } = limits
  assert.equal(checkRender(extra({ meta: { viewStamp: stamp, effectiveLimits: partial } })), false)
  for (const value of [1, '', '0', '01', '9223372036854775808x']) {
    assert.equal(checkRender(extra({ meta: { viewStamp: { ...stamp, catalogGeneration: value }, effectiveLimits: limits } })), false, String(value))
  }
})

test('a view target takes literal params only, and names a view', () => {
  assert.equal(checkTarget({ kind: 'view', ref: 'core.config-editor', params: { configType: 'ui-routes', slots: true } }), true)
  assert.equal(checkTarget({ kind: 'view', ref: 'core.config-editor', params: { configType: { $route: 'type' } } }), false)
  assert.equal(checkTarget({ kind: 'view', ref: 'core.config-editor', params: { count: 3 } }), false)
  assert.equal(checkTarget({ kind: 'view', ref: 'no-dot' }), false)
  assert.equal(checkTarget({ kind: 'component', ref: 'shell.view', params: { name: { $route: 'view' } } }), true)
})

test('the four error shapes are in the catalog and the route is declared', () => {
  const errors = YAML.parse(readFileSync(new URL('../errors.yaml', import.meta.url), 'utf8'))
  const codes = new Map(errors.codes.map((entry) => [entry.code, entry.status]))
  assert.equal(codes.get('VIEW_NOT_FOUND'), 404)
  assert.equal(codes.get('VIEW_INVALID'), 422)
  assert.equal(codes.get('VIEW_CONTRACT_UNSUPPORTED'), 422)
  assert.equal(codes.get('VIEW_TOO_LARGE'), 413)
  const api = YAML.parse(readFileSync(new URL('../openapi/core/views.yaml', import.meta.url), 'utf8'))
  assert.ok(api.paths['/api/ui-views/{name}/render'].get)
  assert.ok(api.paths['/api/ui-view-validations'].post)
})
