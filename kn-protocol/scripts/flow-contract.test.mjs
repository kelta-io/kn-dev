// Flow definitions and the automation catalogs (kn-dev spec p3/02): the language schema agrees
// with its corpus, every corpus code is a published `FLOW_*` code, and the catalog entry schemas
// accept what packages and tenants write and refuse the rest.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'

const read = (path) => JSON.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
const subset = read('schemas/settings/definition-schema.v1.schema.json')
const language = read('schemas/flows/flow-definition.v1.schema.json')
const trigger = read('schemas/flows/flow-trigger.v1.schema.json')
const tools = read('schemas/catalogs/flow-tools.v1.schema.json')
const triggerTypes = read('schemas/catalogs/trigger-types.v1.schema.json')
const runTrigger = read('schemas/flows/flow-run-trigger.v1.schema.json')
const runError = read('schemas/flows/flow-run-error.v1.schema.json')
const layout = read('schemas/flows/flow-layout.v1.schema.json')
for (const schema of [subset, language, trigger, tools, triggerTypes, runTrigger, runError, layout]) ajv.addSchema(schema)
const checkDefinition = ajv.getSchema(language.$id)
const checkTrigger = ajv.getSchema(trigger.$id)
const checkTool = ajv.getSchema(tools.$id)
const checkTriggerType = ajv.getSchema(triggerTypes.$id)
const checkRunTrigger = ajv.getSchema(runTrigger.$id)
const checkRunError = ajv.getSchema(runError.$id)
const checkLayout = ajv.getSchema(layout.$id)
const corpus = read('schemas/flows/flow-corpus.v1.json')
const errors = YAML.parse(readFileSync(new URL('../errors.yaml', import.meta.url), 'utf8'))

test('the corpus agrees with the language schema', () => {
  for (const item of corpus.cases) {
    assert.equal(checkDefinition(item.definition), item.schemaValid, `${item.name}: ${JSON.stringify(checkDefinition.errors)}`)
    if (!item.schemaValid) assert.ok(item.errors.length > 0, `${item.name}: a schema failure is an error`)
  }
})

test('every corpus code is a published 422 flow code with a pointer', () => {
  const codes = new Map(errors.codes.map((code) => [code.code, code]))
  for (const item of corpus.cases) {
    for (const error of item.errors) {
      const entry = codes.get(error.code)
      assert.ok(entry, `${item.name}: ${error.code}`)
      assert.equal(entry.status, 422, error.code)
      assert.equal(entry.source, 'pointer', error.code)
      assert.ok(error.pointer === '' || error.pointer.startsWith('/'), `${item.name}: ${error.pointer}`)
    }
  }
})

test('the corpus names every flow code a definition alone can cause', () => {
  const used = new Set(corpus.cases.flatMap((item) => item.errors.map((error) => error.code)))
  const definitionOnly = errors.codes
    .filter((code) => code.code.startsWith('FLOW_') && code.since === 'p3/02' && code.code !== 'FLOW_NOT_RUNNABLE')
    .map((code) => code.code)
  for (const code of definitionOnly) assert.ok(used.has(code), `no corpus case answers ${code}`)
})

test('the corpus context tools are catalog entries', () => {
  for (const tool of corpus.context.tools) assert.ok(checkTool(tool), `${tool.key}: ${JSON.stringify(checkTool.errors)}`)
})

test('the slice p3/02 constraint and meta keys are published', () => {
  const constraints = new Set(errors.constraints.map((constraint) => constraint.code))
  for (const code of ['runAsInactive', 'toolKeyReserved', 'toolSchemaFromFlow', 'flowInputSchemaMissing']) {
    assert.ok(constraints.has(code), code)
  }
  const meta = new Set(errors.meta.map((entry) => entry.key))
  for (const key of ['limit', 'setting', 'constraint']) assert.ok(meta.has(key), key)
})

test('a trigger names a type and may carry a config', () => {
  assert.ok(checkTrigger({ type: 'manual', config: {} }))
  assert.ok(checkTrigger({ type: 'manual' }))
  assert.ok(!checkTrigger({ type: 'Manual' }), 'keys are lower case')
  assert.ok(!checkTrigger({ type: 'manual', config: [] }), 'config is an object')
  assert.ok(!checkTrigger({ type: 'manual', flowType: 'AUTOLAUNCHED' }), 'flowType is gone')
})

test('the manual trigger type is a catalog entry', () => {
  const manual = {
    key: 'manual',
    displayName: 'Manual',
    description: 'Started by the launch API or a scheduled job.',
    configSchema: { type: 'object', additionalProperties: false, properties: {} },
    requiresRunAs: false,
    inputSchemaAllowed: true,
    runState: { type: 'object', properties: { input: {}, trigger: { type: 'object' } } },
    since: 'p3/02',
  }
  assert.ok(checkTriggerType(manual), JSON.stringify(checkTriggerType.errors))
  assert.ok(!checkTriggerType({ ...manual, requiresRunAs: undefined }), 'requiresRunAs is required')
  assert.ok(!checkTriggerType({ ...manual, inputSchemaAllowed: undefined }), 'inputSchemaAllowed is required (spec p3/13 C10)')
  assert.ok(!checkTriggerType({ ...manual, configSchema: { allOf: [] } }), 'configSchema is the p1/04 subset')
})

test('a subflow tool names a flow and takes its schemas from it', () => {
  const subflow = { key: 'tenant.notify-owner', displayName: 'Notify owner', kind: 'flow', flow: 'notify-owner' }
  assert.ok(checkTool(subflow), JSON.stringify(checkTool.errors))
  assert.ok(!checkTool({ ...subflow, flow: undefined }), 'a flow tool names its flow')
  assert.ok(!checkTool({ ...subflow, inputSchema: { type: 'object' } }), 'its schemas are the flow’s')
  const core = { key: 'record.create', displayName: 'Create a record', kind: 'core', inputSchema: { type: 'object' }, outputSchema: { type: 'object' } }
  assert.ok(checkTool(core), JSON.stringify(checkTool.errors))
  assert.ok(!checkTool({ ...core, outputSchema: undefined }), 'a core tool declares both schemas')
  assert.ok(!checkTool({ ...core, flow: 'x' }), 'only a flow tool names a flow')
  assert.ok(!checkTool({ ...core, retry: [{ maxRetries: 1 }] }), 'a default retrier names its errors')
})

// Flow runs (kn-dev spec p3/03).

test('a map item reads its context; itemSelector is gone', () => {
  const map = (each) => ({ startAt: 'Each', states: { Each: { type: 'map', iterator: { startAt: 'A', states: { A: { type: 'pass', end: true } } }, end: true, ...each } } })
  assert.ok(checkDefinition(map({ itemsPath: '$.input.items', itemContext: { 'tag.$': '$.input.tag' }, toleratedFailures: 1 })), JSON.stringify(checkDefinition.errors))
  assert.ok(!checkDefinition(map({ itemSelector: { 'item.$': '$' } })), 'itemSelector is replaced by itemContext')
  assert.ok(!checkDefinition(map({ toleratedFailures: -1 })), 'toleratedFailures is not negative')
})

test('a run names how it started and how it failed', () => {
  for (const type of ['launch', 'schedule', 'retry', 'subflow']) assert.ok(checkRunTrigger({ type }), type)
  assert.ok(checkRunTrigger({ type: 'item', index: 0 }))
  assert.ok(!checkRunTrigger({ type: 'manual' }), 'manual is a trigger type of a flow, not how a run started')
  assert.ok(checkRunError({ name: 'Flow.Failed', cause: 'Acc.Boom: it failed on purpose' }))
  assert.ok(checkRunError({ name: 'States.Timeout' }))
  assert.ok(!checkRunError({ name: 'States Timeout' }), 'a name is one token')
  assert.ok(!checkRunError({ name: 'X', cause: 'x'.repeat(1001) }), 'a cause is at most 1000 characters')
})

test('the slice p3/03 codes are published with their statuses', () => {
  const codes = new Map(errors.codes.map((code) => [code.code, code.status]))
  const expected = { FLOW_INACTIVE: 409, FLOW_RUN_FINAL: 409, FLOW_RUN_NOT_RETRYABLE: 409, FLOW_HAS_ACTIVE_RUNS: 409, RUN_AS_NOT_PERMITTED: 403 }
  for (const [code, status] of Object.entries(expected)) assert.equal(codes.get(code), status, code)
  assert.ok(errors.meta.some((entry) => entry.key === 'activeRuns'), 'meta.activeRuns')
})

// Record tools (kn-dev spec p3/06).

const RECORD_TOOLS = ['record.create', 'record.update', 'record.delete', 'record.query', 'record.aggregate']
const recordTool = (key) => read(`schemas/flows/tools/${key}.v1.schema.json`)
const checkSubset = ajv.getSchema(subset.$id)

test('each record tool has an input and an output schema in the p1/04 subset', () => {
  for (const key of RECORD_TOOLS) {
    const schema = recordTool(key)
    assert.equal(schema.$id, `https://schemas.kelta.io/kn-protocol/schemas/flows/tools/${key}.v1.schema.json`)
    for (const part of ['input', 'output']) {
      assert.ok(checkSubset(schema.$defs[part]), `${key} ${part}: ${JSON.stringify(checkSubset.errors)}`)
    }
    const entry = { key, displayName: key, kind: 'core', category: 'records', inputSchema: schema.$defs.input, outputSchema: schema.$defs.output }
    assert.ok(checkTool(entry), `${key}: ${JSON.stringify(checkTool.errors)}`)
  }
})

test('a record tool names its collection as a reference that holds the collection', () => {
  for (const key of RECORD_TOOLS) {
    const input = recordTool(key).$defs.input
    assert.ok(input.required.includes('collection'), key)
    assert.deepEqual(input.properties.collection['x-kn-ref'], { type: 'collections', by: 'key', scope: 'tenant', onDelete: 'restrict' }, key)
    assert.equal(input.additionalProperties, false, `${key}: unknown members are refused`)
  }
})

// JSON:API 1.1 → Attributes: an object in an attribute value never holds `relationships` or
// `links`. A tool's parameters (in `flows.definition`), its output (in a run's state) and its
// schemas (in `flow-tools`) are all served as attribute values (kn-dev spec p3/06 C1, C8).
test('no record tool schema names a JSON:API reserved member', () => {
  const names = (node, found = []) => {
    if (Array.isArray(node)) node.forEach((item) => names(item, found))
    else if (node && typeof node === 'object') {
      for (const [key, value] of Object.entries(node)) {
        if (key === 'properties' && value && typeof value === 'object') found.push(...Object.keys(value))
        names(value, found)
      }
    }
    return found
  }
  for (const key of RECORD_TOOLS) {
    const found = names(recordTool(key)).filter((name) => name === 'relationships' || name === 'links')
    assert.deepEqual(found, [], key)
  }
})

test('record tool inputs mirror the JSON:API request', () => {
  const ajvTools = new Ajv2020({ strict: false })
  const input = (key) => ajvTools.compile(recordTool(key).$defs.input)
  const create = input('record.create')
  assert.ok(create({ collection: 'orders', attributes: { amount: 7 }, references: { owner: { type: 'users', id: 'u' }, approver: null } }))
  assert.ok(
    !create({ collection: 'orders', attributes: {}, relationships: { owner: { data: { type: 'users', id: 'u' } } } }),
    'references, not relationships: a flow definition is served as an attribute value',
  )
  assert.ok(!create({ collection: 'orders' }), 'a create sends attributes')
  assert.ok(!create({ collection: 'orders', attributes: {}, fieldMappings: {} }), 'fieldMappings is gone')
  const update = input('record.update')
  assert.ok(update({ collection: 'orders', id: 'r', attributes: { status: 'triaged' } }))
  assert.ok(!update({ collection: 'orders', attributes: {} }), 'an update names its record')
  const query = input('record.query')
  assert.ok(query({ collection: 'orders', filter: { amount: { gte: 50 } }, sort: ['-amount'], fields: ['title'], pageSize: 2, page: 2 }))
  assert.ok(!query({ collection: 'orders', filter: { amount: 50 } }), 'a condition is an operator object')
  assert.ok(!query({ collection: 'orders', pageSize: 0 }), 'a page holds a record')
  assert.ok(!query({ collection: 'orders', include: 'owner' }), 'no include')
  const aggregate = input('record.aggregate')
  assert.ok(aggregate({ collection: 'orders', groupBy: ['stage'], sumOf: ['amount'] }))
  assert.ok(!aggregate({ collection: 'orders', aggregations: [] }), 'aggregations is gone')
})

test('record tool outputs are resource objects, a page and the aggregate attributes', () => {
  const ajvTools = new Ajv2020({ strict: false })
  const output = (key) => ajvTools.compile(recordTool(key).$defs.output)
  const resource = { type: 'orders', id: 'r', attributes: { amount: 7 }, meta: { protectedFields: ['note'] } }
  assert.ok(output('record.create')(resource))
  assert.ok(output('record.update')(resource))
  assert.ok(output('record.create')({ ...resource, references: { owner: { type: 'users', id: 'u' }, approver: null } }))
  assert.ok(
    !output('record.create')({ ...resource, relationships: { owner: { data: null } } }),
    'references, not relationships: run state is served as an attribute value',
  )
  assert.ok(output('record.delete')({ type: 'orders', id: 'r', deleted: true }))
  assert.ok(!output('record.delete')({ type: 'orders', id: 'r', deleted: false }))
  assert.ok(output('record.query')({ records: [resource], page: { number: 1, size: 2 }, hasMore: true }))
  assert.ok(!output('record.query')({ records: [], page: { number: 1, size: 2 }, hasMore: false, total: 0 }), 'no total')
  const groups = [{ key: { stage: 'open' }, count: 2, sum: { amount: 3 } }]
  assert.ok(output('record.aggregate')({ total: 3, groupBy: ['stage'], groups }))
})

test('a record refusal lists its codes and pointers, never a value', () => {
  assert.ok(checkRunError({ name: 'Record.Invalid', cause: 'required at /data/attributes/title', details: [{ code: 'required', pointer: '/data/attributes/title' }] }))
  assert.ok(checkRunError({ name: 'Record.RuleFailed', details: [{ code: 'VALIDATION_RULE_FAILED', pointer: '/data/attributes/amount', rule: 'no-big' }] }))
  assert.ok(checkRunError({ name: 'Record.QueryInvalid', details: [{ code: 'INVALID_QUERY', parameter: 'filter[title][bogus]' }] }))
  assert.ok(!checkRunError({ name: 'Record.Invalid', details: [{ code: 'required', pointer: '/x', parameter: 'y' }] }), 'a pointer or a parameter')
  assert.ok(!checkRunError({ name: 'Record.Invalid', details: [{ code: 'required', value: 'secret' }] }), 'no value member')
  for (const example of runError.examples) assert.ok(checkRunError(example), JSON.stringify(example))
})

test('a layout keys positions by state pointer (spec p3/13 C5)', () => {
  const positions = { '/states/Start': { x: 0, y: -40.5 }, '/states/Fan/branches/0/states/A': { x: 1, y: 2 }, '/states/Each/iterator/states/B': { x: 3, y: 4 } }
  assert.ok(checkLayout({ version: 1, positions }), JSON.stringify(checkLayout.errors))
  assert.ok(checkLayout({ version: 1, positions: {} }), 'no positions is a layout')
  assert.ok(!checkLayout({ positions }), 'version is required')
  assert.ok(!checkLayout({ version: 2, positions }), 'version 1 only')
  assert.ok(!checkLayout({ version: 1, positions: { Start: { x: 0, y: 0 } } }), 'a key is a state pointer')
  assert.ok(!checkLayout({ version: 1, positions: { '/states/Start/next': { x: 0, y: 0 } } }), 'a key names a state, not a member')
  assert.ok(!checkLayout({ version: 1, positions: { '/states/Start': { x: 1000001, y: 0 } } }), 'coordinates within ±1000000')
  assert.ok(!checkLayout({ version: 1, positions: { '/states/Start': { x: 0 } } }), 'both coordinates')
  assert.ok(!checkLayout({ version: 1, positions: { '/states/Start': { x: 0, y: 0, z: 1 } } }), 'nothing else')
  const many = Object.fromEntries(Array.from({ length: 2001 }, (_, n) => [`/states/S${n}`, { x: n, y: 0 }]))
  assert.ok(!checkLayout({ version: 1, positions: many }), 'at most 2000 positions')
})

test('the slice p3/13 constraint and record tool form hints are published', () => {
  const constraint = errors.constraints.find((entry) => entry.code === 'inputSchemaNotAllowed')
  assert.ok(constraint, 'inputSchemaNotAllowed')
  assert.equal(constraint.since, 'p3/13')
  for (const name of ['record.create', 'record.update']) {
    const tool = read(`schemas/flows/tools/${name}.v1.schema.json`)
    const attributes = tool.$defs.input.properties.attributes
    assert.equal(attributes['x-kn-widget'], 'field-map', name)
    assert.equal(attributes['x-kn-collection-from'], 'collection', name)
    assert.ok(tool.$defs.input.properties.collection, `${name}: the sibling it names exists`)
  }
})
