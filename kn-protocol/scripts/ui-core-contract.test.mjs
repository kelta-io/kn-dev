// The shared UI core's contract (kn-dev spec p2/46 R25, R31, R52, R53): the render tree, patch,
// input, effect and fixture schemas compile; every render fixture validates and uses the fixture
// locale; every key has its pending, error and unsupported fixture, and its ready one (some come
// with the Rust core, §7 PR 2); every model in a fixture validates against its key's
// `render-models/` schema; the list query vectors have every section.
import assert from 'node:assert/strict'
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

const root = join(import.meta.dirname, '..')
const read = (path) => JSON.parse(readFileSync(join(root, path), 'utf8'))
const BASE = 'https://schemas.kelta.io/kn-protocol/schemas/ui/'
const CORE = ['render-tree', 'render-patch', 'core-input', 'core-effect', 'render-fixture', 'ui-theme-tokens']
const RENDER = 'ui/conformance/render'
const REFERENCED = ['relative-value', 'value-format', 'view', 'rich-text']
const REPORTING = ['report-page']

// Keys whose ready fixture needs the key's model or the block's own reads: they come with the
// Rust core (spec p2/46 §7 PR 2), as `runners: ["core"]` fixtures. PR 2 empties this list.
const READY_WITH_THE_CORE = new Set([])

function files(dir, prefix = '') {
  return readdirSync(join(root, dir))
    .sort()
    .flatMap((name) =>
      statSync(join(root, dir, name)).isDirectory()
        ? files(join(dir, name), `${prefix}${name}/`)
        : name.endsWith('.json') ? [`${prefix}${name}`] : [],
    )
}

const MODELS = readdirSync(join(root, 'schemas/ui/render-models')).sort()

function ajv() {
  const instance = new Ajv({ strict: false, allErrors: true })
  addFormats(instance)
  for (const name of CORE) instance.addSchema(read(`schemas/ui/${name}.v1.schema.json`))
  // A model's own references (kn-dev spec p8/18: a builder row's relative value).
  for (const name of REFERENCED) instance.addSchema(read(`schemas/ui/${name}.v1.schema.json`))
  // A given report's page (kn-dev spec p11/03 R7), the `reportPage` target's `given`.
  for (const name of REPORTING) instance.addSchema(read(`schemas/reporting/${name}.v1.schema.json`))
  for (const name of MODELS) instance.addSchema(read(`schemas/ui/render-models/${name}`))
  return instance
}

const fixtures = files(RENDER).map((name) => ({ name, file: read(`${RENDER}/${name}`) }))

/** Every component node a fixture shows: the trees and the nodes its patches insert or replace. */
function nodesOf(file) {
  const found = []
  const walk = (node) => {
    if (node === undefined || node === null) return
    if (node.kind === 'component') found.push(node)
    for (const children of Object.values(node.slots ?? {})) for (const child of children) walk(child)
  }
  for (const step of file.steps) {
    if (step.expect.tree !== undefined) walk(step.expect.tree.root)
    for (const patch of step.expect.patches) {
      for (const op of patch.ops) if (op.node !== undefined) walk(op.node)
    }
  }
  return found
}

test('the core schemas and every render model compile', () => {
  const instance = ajv()
  for (const name of CORE) assert.ok(instance.getSchema(`${BASE}${name}.v1.schema.json`), name)
  for (const name of MODELS) {
    assert.match(name, /^kn\.[a-z][a-z0-9-]*\.v1\.schema\.json$/)
    const schema = read(`schemas/ui/render-models/${name}`)
    assert.equal(schema.$id, `${BASE}render-models/${name}`, name)
    assert.ok(instance.getSchema(schema.$id), name)
  }
})

test('every render fixture validates', () => {
  const validate = ajv().getSchema(`${BASE}render-fixture.v1.schema.json`)
  assert.ok(fixtures.length > 0)
  for (const { name, file } of fixtures) {
    assert.equal(validate(file), true, `${name}: ${JSON.stringify(validate.errors?.slice(0, 3))}`)
    assert.equal(file.steps[0].input.kind, 'open', `${name}: step 0 is an open`)
  }
})

test('fixtures use the fixture locale', () => {
  for (const { name, file } of fixtures) assert.equal(file.context.locale, 'x-fixture', name)
})

test('every compiled key has ready, pending, error and unsupported fixtures', () => {
  const keys = new Set(fixtures.flatMap(({ file }) => file.catalog.map((entry) => entry.key)))
  const seen = new Map([...keys].map((key) => [key, new Set()]))
  for (const { file } of fixtures) {
    for (const node of nodesOf(file)) seen.get(node.key)?.add(node.status)
  }
  const lacking = []
  for (const [key, statuses] of seen) {
    for (const status of ['pending', 'error', 'unsupported']) assert.ok(statuses.has(status), `${key}: no ${status} fixture`)
    assert.ok(fixtures.some(({ name }) => name === `keys/${key}.json`), `${key}: no keys/${key}.json`)
    if (!statuses.has('ready')) lacking.push(key)
  }
  assert.deepEqual(lacking.sort(), [...READY_WITH_THE_CORE].sort(), 'the keys with no ready fixture yet are exactly the list')
})

test('every key with a model has a render-models schema, and its models validate', () => {
  const instance = ajv()
  for (const { name, file } of fixtures) {
    for (const node of nodesOf(file)) {
      if (node.model === undefined) continue
      const validate = instance.getSchema(`${BASE}render-models/${node.key}.v1.schema.json`)
      assert.ok(validate, `${name}: ${node.key} has a model but no render-models schema`)
      assert.equal(validate(node.model), true, `${name} ${node.id}: ${JSON.stringify(validate.errors)}`)
    }
  }
})

test('the list query vectors have every section, each with a refused case or an output', () => {
  const vectors = read('ui/conformance/query/list.json')
  for (const section of ['query', 'conditions', 'fixed', 'aggregate', 'url', 'sort', 'effective']) {
    assert.ok(Array.isArray(vectors[section]) && vectors[section].length > 0, section)
    for (const entry of vectors[section]) {
      assert.equal(typeof entry.name, 'string', section)
      assert.ok(entry.expect !== undefined, `${section} ${entry.name}`)
    }
  }
})
