// Flow definitions and the automation catalogs (kn-dev spec p3/02): the language schema agrees
// with its corpus, every corpus code is a published `FLOW_*` code, and the catalog entry schemas
// accept what packages and tenants write and refuse the rest.
import assert from 'node:assert/strict'
import { randomBytes } from 'node:crypto'
import { readFileSync, readdirSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'

import { storedIds, wireId, wireInput } from './event-input-schema.mjs'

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
const signals = read('schemas/flows/flow-signals.v1.schema.json')
for (const schema of [subset, language, trigger, tools, triggerTypes, runTrigger, runError, layout, signals]) ajv.addSchema(schema)
const checkDefinition = ajv.getSchema(language.$id)
const checkTrigger = ajv.getSchema(trigger.$id)
const checkTool = ajv.getSchema(tools.$id)
const checkTriggerType = ajv.getSchema(triggerTypes.$id)
const checkRunTrigger = ajv.getSchema(runTrigger.$id)
const checkRunError = ajv.getSchema(runError.$id)
const checkLayout = ajv.getSchema(layout.$id)
const checkSignals = ajv.getSchema(signals.$id)
const vectors = read('ids.vectors.json')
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
    // FLOW_NOT_RUNNABLE needs an active flow; FLOW_STATE_TYPE_UNAVAILABLE no state type since slice p3/08.
    .filter((code) => code.code.startsWith('FLOW_') && code.since === 'p3/02')
    .filter((code) => !['FLOW_NOT_RUNNABLE', 'FLOW_STATE_TYPE_UNAVAILABLE'].includes(code.code))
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
  const core = { key: 'record.create', displayName: 'Create a record', kind: 'core', owner: 'core', inputSchema: { type: 'object' }, outputSchema: { type: 'object' } }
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

// Wait and resume (kn-dev spec p3/08).

test('a wait takes one wait member; timeoutSeconds and resultPath only with a signal', () => {
  const wait = (members) => ({ startAt: 'W', states: { W: { type: 'wait', end: true, ...members } } })
  for (const members of [{ seconds: 0 }, { secondsPath: '$.input.s' }, { timestamp: '2026-11-09T00:00:00Z' }, { timestampPath: '$.at' }]) {
    assert.ok(checkDefinition(wait(members)), JSON.stringify(members))
  }
  assert.ok(checkDefinition(wait({ signal: { name: 'go', keyPath: '$.item' }, timeoutSeconds: 5, resultPath: '$.answer', catch: [{ errorEquals: ['States.Timeout'], next: 'W' }] })))
  assert.ok(!checkDefinition(wait({ seconds: 5, timeoutSeconds: 5 })), 'timeoutSeconds needs a signal')
  assert.ok(!checkDefinition(wait({ seconds: 5, resultPath: '$.x' })), 'resultPath needs a signal')
  assert.ok(!checkDefinition(wait({ seconds: 5, retry: [] })), 'a wait has no retry')
  assert.ok(!checkDefinition(wait({ signal: { name: 'go', key: 'a', keyPath: '$.k' } })), 'at most one of key and keyPath')
  assert.ok(!checkDefinition(wait({ signal: { name: 'Go' } })), 'a signal name is lower case')
  assert.ok(checkRunError({ name: 'States.WaitInvalid', cause: 'secondsPath does not select an integer of at least 0' }))
})

test('the slice p3/08 codes are published with their statuses', () => {
  const codes = new Map(errors.codes.map((code) => [code.code, code]))
  const expected = { FLOW_SIGNAL_UNDECLARED: 422, FLOW_RUN_NOT_ROOT: 422, FLOW_SIGNAL_BUFFER_FULL: 409, FLOW_RUN_FINAL: 409 }
  for (const [code, status] of Object.entries(expected)) assert.equal(codes.get(code)?.status, status, code)
  assert.equal(codes.get('FLOW_SIGNAL_UNDECLARED').source, 'pointer')
  assert.ok(corpus.context.unavailableStateTypes.length === 0, 'no state type is unavailable')
  assert.ok(corpus.cases.some((item) => item.errors.some((error) => error.code === 'FLOW_SIGNAL_UNDECLARED')))
})

// Record tools (kn-dev spec p3/06).

const RECORD_TOOLS = ['record.create', 'record.update', 'record.delete', 'record.query', 'record.aggregate']
const recordTool = (key) => read(`schemas/flows/tools/${key}.v1.schema.json`)
const checkSubset = ajv.getSchema(subset.$id)

test('a flow declares its signals by name, each with an optional payload schema', () => {
  for (const example of signals.examples) assert.ok(checkSignals(example), JSON.stringify(checkSignals.errors))
  assert.ok(checkSignals({}))
  assert.ok(checkSignals({ go: { description: 'Go on' } }))
  assert.ok(!checkSignals({ Go: {} }), 'a signal name is lower-case kebab')
  assert.ok(!checkSignals({ go: { payloadSchema: { type: 'object' }, extra: 1 } }), 'no other member')
  assert.ok(!checkSignals({ go: { payloadSchema: { $ref: '#/x' } } }), 'a payload schema is in the p1/04 subset')
})

test('each record tool has an input and an output schema in the p1/04 subset', () => {
  for (const key of RECORD_TOOLS) {
    const schema = recordTool(key)
    assert.equal(schema.$id, `https://schemas.kelta.io/kn-protocol/schemas/flows/tools/${key}.v1.schema.json`)
    for (const part of ['input', 'output']) {
      assert.ok(checkSubset(schema.$defs[part]), `${key} ${part}: ${JSON.stringify(checkSubset.errors)}`)
    }
    const entry = { key, displayName: key, kind: 'core', owner: 'core', category: 'records', inputSchema: schema.$defs.input, outputSchema: schema.$defs.output }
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
  assert.ok(checkRunError({ name: 'Flow.OrgContextEnded', details: { reason: 'node-suspended' } }), 'the tree errors\' object')
  assert.ok(checkRunError({ name: 'Flow.RunAsOutOfReach', details: { reason: 'not-covered', node: '0190f3a0-0000-7000-8000-000000000001' } }))
  assert.ok(!checkRunError({ name: 'Flow.OrgContextEnded', details: { reason: 'node-suspended', value: 'x' } }), 'no other member')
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

// Inbound webhooks (kn-dev spec p3/14).

const openapi = (path) => YAML.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const webhooks = openapi('openapi/core/webhooks.yaml')
const deliver = webhooks.paths['/hooks/{flow}'].post

test('a webhook run names its verified delivery; no other run does (C10, C12)', () => {
  const webhook = { type: 'webhook', webhookId: 'msg_1', sentAt: '2026-11-09T12:00:00Z', receivedAt: '2026-11-09T12:00:01Z' }
  assert.ok(checkRunTrigger(webhook), JSON.stringify(checkRunTrigger.errors))
  assert.ok(!checkRunTrigger({ ...webhook, receivedAt: undefined }), 'a webhook run has all three members')
  assert.ok(!checkRunTrigger({ ...webhook, webhookId: 'a.b' }), 'the id grammar of Standard Webhooks')
  assert.ok(!checkRunTrigger({ ...webhook, webhookId: 'x'.repeat(257) }), 'at most 256 characters')
  assert.ok(!checkRunTrigger({ ...webhook, headers: {} }), 'no header reaches the run')
  assert.ok(!checkRunTrigger({ type: 'launch', webhookId: 'msg_1' }), 'only a webhook run names a delivery')
  for (const example of runTrigger.examples) assert.ok(checkRunTrigger(example), JSON.stringify(example))
})

test('the slice p3/14 constraint codes and pointers are published (C3, C4, C6)', () => {
  const constraints = new Map(errors.constraints.map((entry) => [entry.code, entry]))
  const unavailable = constraints.get('webhookSecretUnavailable')
  assert.ok(unavailable, 'webhookSecretUnavailable')
  assert.equal(unavailable.since, 'p3/14')
  assert.match(unavailable.description, /\/data\/attributes\/trigger\/config\/secret/)
  const runAs = constraints.get('runAsNotPermitted').description
  for (const pointer of ['/data/attributes/secret', '/data/attributes/properties/flow', '/data/attributes/trigger/config/secret']) {
    assert.ok(runAs.includes(`\`${pointer}\``), pointer)
  }
  assert.match(constraints.get('routePathReserved').description, /`hooks`/)
  const uiRoutes = read('schemas/config/types/ui-routes.v1.schema.json')
  assert.match(uiRoutes.properties.path.description, /\bhooks\b/)
})

test('a flow trigger is an access attribute only to or from a webhook (C1)', () => {
  const flows = read('schemas/config/types/flows.v1.schema.json')
  assert.deepEqual(flows.properties.trigger['x-kn-access'], { when: { pointer: '/type', in: ['webhook'] } })
  assert.equal(flows.properties.runAs['x-kn-access'], true)
  assert.equal(flows.properties.webhookUrl, undefined, 'webhookUrl is computed, never an item field (C14)')
  const meta = read('schemas/config/config-type-schema.v1.schema.json')
  const checkAccess = new Ajv2020({ strict: false }).compile(meta.$defs.property.properties['x-kn-access'])
  assert.ok(checkAccess(true))
  assert.ok(checkAccess({ when: { pointer: '/type', in: ['webhook'] } }))
  assert.ok(!checkAccess(false), 'absent, never false')
  assert.ok(!checkAccess({ when: { pointer: 'type', in: ['webhook'] } }), 'an RFC 6901 pointer')
  assert.ok(!checkAccess({ when: { pointer: '/type', in: [] } }), 'at least one value')
})

test('the receiver is not JSON:API: Standard Webhooks in, problem documents out (C8, C11)', () => {
  assert.deepEqual(webhooks.servers.map((server) => server.url), ['/{tenantSlug}'])
  assert.deepEqual(Object.keys(webhooks.paths), ['/hooks/{flow}'])
  assert.deepEqual(Object.keys(webhooks.paths['/hooks/{flow}']), ['post'])
  const headers = deliver.parameters.filter((p) => p.in === 'header')
  assert.deepEqual(headers.map((p) => p.name), ['webhook-id', 'webhook-timestamp', 'webhook-signature'])
  assert.ok(headers.every((p) => p.required))
  assert.deepEqual(Object.keys(deliver.requestBody.content), ['application/json'])
  assert.deepEqual(Object.keys(deliver.responses).sort(), ['202', '400', '401', '403', '404', '413', '415', '429', '503'])
  assert.equal(deliver.responses['202'].content, undefined, '202 has no body')
  for (const status of ['400', '401', '413', '415', '503']) {
    assert.ok(deliver.responses[status].content['application/problem+json'], `${status} is a problem document`)
  }
  for (const status of ['403', '404', '429']) {
    assert.deepEqual(Object.keys(deliver.responses[status].content), ['application/vnd.api+json'], `${status} is the edge's`)
  }
  assert.equal(deliver.responses['401'].headers['WWW-Authenticate'].schema.const, 'StandardWebhooks')
  assert.equal(deliver.responses['503'].headers['Retry-After'].required, true)
  const timestamp = new RegExp(headers[1].schema.pattern)
  assert.ok(timestamp.test('1794225600'))
  for (const bad of ['-1', '+1', '1'.repeat(13), '']) assert.ok(!timestamp.test(bad), `timestamp ${bad}`)
  const signature = new RegExp(headers[2].schema.pattern)
  const entry = `v1,${Buffer.alloc(32).toString('base64')}`
  assert.ok(signature.test(`${entry} v1a,${Buffer.alloc(64).toString('base64')}`))
  assert.ok(!signature.test(Array(17).fill(entry).join(' ')), 'at most 16 entries')
  assert.ok(!signature.test(`${entry},${entry}`), 'a comma-joined field')
})

test('a problem document carries type, status and title, and a 400 its errors', () => {
  const ajvProblems = new Ajv2020({ strict: false })
  addFormats(ajvProblems)
  const problem = ajvProblems.compile(webhooks.components.schemas.Problem)
  const validation = ajvProblems.compile(webhooks.components.schemas.ValidationProblem)
  assert.ok(problem({ type: 'about:blank', status: 401, title: 'Unauthorized' }))
  assert.ok(!problem({ type: 'about:blank', status: 401, title: 'Unauthorized', detail: 'unknown flow' }), 'no detail: nothing names the reason')
  assert.ok(!problem({ type: 'https://example.com/probs/x', status: 401, title: 'Unauthorized' }), 'type is about:blank')
  assert.ok(validation(deliver.responses['400'].content['application/problem+json'].example))
  assert.ok(validation({ type: 'about:blank', status: 400, title: 'Bad Request', errors: [{ pointer: '', code: 'type' }] }))
  assert.ok(!validation({ type: 'about:blank', status: 400, title: 'Bad Request', errors: [] }), 'at least one error')
  assert.ok(!validation({ type: 'about:blank', status: 400, title: 'Bad Request', errors: [{ pointer: '/a', code: 'required', value: 1 }] }), 'never a value')
  assert.ok(!validation({ type: 'about:blank', status: 400, title: 'Bad Request', errors: [{ pointer: 'a', code: 'required' }] }), 'an RFC 6901 pointer')
  const url = ajvProblems.compile(webhooks.components.schemas.FlowWebhookUrl)
  for (const example of webhooks.components.schemas.FlowWebhookUrl.examples) assert.ok(url(example), String(example))
})

test('no route serves a flow its webhook URL (C14)', () => {
  for (const dir of readdirSync(new URL('../openapi/', import.meta.url))) {
    for (const file of readdirSync(new URL(`../openapi/${dir}/`, import.meta.url))) {
      for (const path of Object.keys(openapi(`openapi/${dir}/${file}`).paths ?? {})) {
        assert.ok(!path.includes('webhook-url'), `${dir}/${file} ${path}`)
      }
    }
  }
})

test('the webhook-secret schemas bind the secret to a flow and take a Standard Webhooks key (C2)', () => {
  const schemas = read('schemas/vault/credential-type-schema.v1.schema.json').examples
  const properties = schemas.find((schema) => schema.properties.flow)
  const secret = schemas.find((schema) => schema.properties.key)
  assert.equal(properties.properties.flow['x-kn-secret-binding'], true)
  assert.equal(properties.properties.flow.pattern, read('schemas/config/types/flows.v1.schema.json').properties.name.pattern)
  assert.equal(secret.properties.key.writeOnly, true)
  const key = new RegExp(secret.properties.key.pattern)
  const whsec = (bytes) => `whsec_${randomBytes(bytes).toString('base64')}`
  for (const bytes of [24, 32, 64]) {
    const value = whsec(bytes)
    assert.ok(key.test(value), `${bytes} bytes`)
    assert.ok(value.length >= secret.properties.key.minLength && value.length <= secret.properties.key.maxLength, `${bytes} bytes`)
  }
  for (const bytes of [23, 65]) assert.ok(!key.test(whsec(bytes)), `${bytes} bytes`)
  assert.ok(!key.test(randomBytes(32).toString('base64')), 'the whsec_ prefix')
})

test('the route flows.webhook is public, POST only and capped at 1 MiB (C6)', () => {
  const routes = read('schemas/internal/edge-route.v1.schema.json').examples.flatMap((example) => example.routes)
  const route = routes.find((r) => r.id === 'flows.webhook')
  assert.deepEqual(
    { base: route.base, tenant: route.tenant, path: route.path, methods: route.methods, auth: route.auth, maxBodyBytes: route.maxBodyBytes, forwardCredentials: route.forwardCredentials },
    { base: 'root', tenant: true, path: '/hooks/*', methods: ['POST'], auth: 'public', maxBodyBytes: 1048576, forwardCredentials: undefined },
  )
})

// Event triggers (kn-dev spec p3/09).

const catalog = YAML.parse(readFileSync(new URL('../schemas/events/event-types.v1.yaml', import.meta.url), 'utf8'))

test('the event trigger type names an event-types entry and takes its input schema from it', () => {
  const event = {
    key: 'event',
    displayName: 'Event',
    description: 'Started by an event of a triggerable event-types entry.',
    configSchema: {
      type: 'object',
      additionalProperties: false,
      required: ['event'],
      properties: { event: { type: 'string', maxLength: 100, 'x-kn-ref': { type: 'event-types', by: 'name', scope: 'tenant', onDelete: 'restrict' } } },
    },
    requiresRunAs: true,
    inputSchemaAllowed: false,
    runState: { type: 'object', properties: { input: { type: 'object' }, trigger: { type: 'object' } }, required: ['trigger', 'input'] },
    since: 'p3/09',
  }
  assert.ok(checkTriggerType(event), JSON.stringify(checkTriggerType.errors))
})

test('an event run names its event, its id and when it happened', () => {
  const run = { type: 'event', event: 'vault-credential.created', eventId: wireId('evt', '0193a1b2-0000-7000-8000-000000000009'), occurredAt: '2026-11-09T08:00:00Z' }
  assert.ok(checkRunTrigger(run), JSON.stringify(checkRunTrigger.errors))
  assert.ok(!checkRunTrigger({ ...run, eventId: undefined }), 'an event run names the event id')
  assert.ok(!checkRunTrigger({ type: 'launch', event: run.event }), 'only an event run names an event')
  assert.ok(checkRunError({ name: 'Flow.RunAsInactive' }))
  assert.ok(checkRunError({ name: 'Flow.ChainDepthExceeded' }))
})

test('flows start on eight phase 3 tenant audit entries, account.unlocked (kn-dev spec p5/04) and mfa.locked and mfa.reset (kn-dev spec p5/05), read with MANAGE_USERS, on a module install degrading or recovering (kn-dev spec p4/04 C31), and on document.generated (kn-dev spec p6/12 C36) and form-document.signed (kn-dev spec p6/17 R30), and on the five native sign-in events (kn-dev spec p8/03 R24), and on org-node.purged, read with MANAGE_ORG_TREE (kn-dev spec p9/12 R54), on connector-request events (kn-dev spec p10/16) on analytics-schema.changed (kn-dev spec p10/17) and on report.delivery-failed (kn-dev spec p11/06 R15)', () => {
  const triggerable = catalog.eventTypes.filter((entry) => entry.triggerable)
  assert.deepEqual(
    triggerable.map((entry) => entry.eventType).sort(),
    ['account.locked', 'account.unlocked', 'analytics-schema.changed', 'connector-request.completed', 'connector-request.created', 'connector-request.updated', 'device-authorization.approved', 'device-authorization.denied', 'device-session.revoked', 'document.generated', 'form-document.signed', 'mfa.locked', 'mfa.reset', 'org-node.purged', 'pat.created', 'pat.revoked', 'report.delivery-failed', 'tenant-module.degraded', 'tenant-module.recovered', 'token.dpop-mismatch', 'token.reuse-detected', 'user.profile-changed', 'user.signed-out-everywhere', 'user.status-changed', 'vault-credential.created', 'vault-credential.deleted'],
  )
  for (const entry of triggerable) {
    assert.equal(entry.scope, 'tenant', entry.eventType)
    const readBy = { 'tenant-module.': 'VIEW_SETUP', 'org-node.': 'MANAGE_ORG_TREE', 'connector-request.': 'VIEW_CONNECTOR_LOG', 'analytics-schema.': 'VIEW_ANALYTICS', 'report.': 'MANAGE_REPORTS' }
    const prefix = Object.keys(readBy).find((p) => entry.eventType.startsWith(p))
    assert.equal(entry.readPermission, prefix ? readBy[prefix] : 'MANAGE_USERS', entry.eventType)
    assert.deepEqual(Object.keys(entry.inputSchema.properties.details?.properties ?? {}), Object.keys(entry.detailsSchema?.properties ?? {}), entry.eventType)
    assert.deepEqual(storedIds(entry.inputSchema), [], entry.eventType)
  }
  const codes = new Set(errors.constraints.map((c) => c.code))
  for (const code of ['eventNotTriggerable', 'eventNotPermitted', 'inputSchemaNotAllowed']) assert.ok(codes.has(code), code)
})

// Record triggers (kn-dev spec p3/07).

const recordTriggerType = {
  key: 'record',
  displayName: 'Record change',
  description: 'Started when a record of a collection is created, updated or deleted.',
  configSchema: {
    type: 'object',
    additionalProperties: false,
    required: ['collection', 'changeTypes'],
    properties: {
      collection: { type: 'string', maxLength: 100, 'x-kn-ref': { type: 'collections', by: 'key', scope: 'tenant', onDelete: 'restrict' } },
      changeTypes: { type: 'array', minItems: 1, maxItems: 3, uniqueItems: true, items: { enum: ['CREATED', 'UPDATED', 'DELETED'] } },
      fields: {
        type: 'array',
        minItems: 1,
        maxItems: 100,
        uniqueItems: true,
        items: { type: 'string', maxLength: 100, 'x-kn-ref': { type: 'fields', by: 'key', scope: 'tenant', onDelete: 'restrict', within: { member: 'collection' } } },
      },
      condition: { type: 'string', minLength: 1 },
    },
  },
  requiresRunAs: false,
  inputSchemaAllowed: false,
  runState: { type: 'object', properties: { input: { type: 'object' }, trigger: { type: 'object' }, record: { type: 'object' } }, required: ['trigger', 'input', 'record'] },
  since: 'p3/07',
}

test('the record trigger type names a collection, its change types and fields within it (C1)', () => {
  assert.ok(checkTriggerType(recordTriggerType), JSON.stringify(checkTriggerType.errors))
  const meta = read('schemas/config/config-type-schema.v1.schema.json')
  const checkRef = ajv.compile({ $defs: meta.$defs, $ref: '#/$defs/ref' })
  const field = recordTriggerType.configSchema.properties.fields.items['x-kn-ref']
  assert.ok(checkRef(field), JSON.stringify(checkRef.errors))
  assert.ok(checkRef(recordTriggerType.configSchema.properties.collection['x-kn-ref']))
  assert.ok(!checkRef({ ...field, within: { member: 'collection', attribute: 'collectionId' } }), 'one within form at a time')
  assert.ok(!checkRef({ ...field, within: { member: '' } }), 'a member is a property name')
})

test('a trigger config takes its schema and its references from the trigger type (C2)', () => {
  assert.deepEqual(trigger.properties.config['x-kn-schema-from'], { ref: 'type', pointer: '/configSchema' })
  assert.ok(trigger.properties.type['x-kn-ref'], 'the sibling reference the config schema comes from')
  const published = read('schemas/config/types/flows.v1.schema.json').$defs['flow-trigger.v1']
  assert.deepEqual(published.properties.config['x-kn-schema-from'], trigger.properties.config['x-kn-schema-from'])
  assert.ok(checkTrigger({ type: 'record', config: { collection: 'invoices', changeTypes: ['UPDATED'], fields: ['status'] } }))
})

test('a record run names the change, the readable changed fields and its event (C6)', () => {
  const run = { type: 'record', change: 'UPDATED', changedFields: ['status'], eventId: wireId('evt', '0193a1b2-0000-7000-8000-00000000000a'), occurredAt: '2026-11-09T08:00:00Z' }
  assert.ok(checkRunTrigger(run), JSON.stringify(checkRunTrigger.errors))
  assert.ok(checkRunTrigger({ ...run, change: 'CREATED', changedFields: [], payloadOmitted: true }))
  assert.ok(checkRunTrigger({ ...run, previous: { attributes: { status: 'open' }, references: {} } }), 'the run state adds previous')
  assert.ok(checkRunTrigger({ ...run, previous: null }))
  assert.ok(!checkRunTrigger({ ...run, change: 'UPDATE' }), 'a change is CREATED, UPDATED or DELETED')
  assert.ok(!checkRunTrigger({ ...run, changedFields: undefined }), 'a record run lists its changed fields')
  assert.ok(!checkRunTrigger({ ...run, payloadOmitted: false }), 'payloadOmitted only when true')
  assert.ok(!checkRunTrigger({ ...run, event: 'record.updated' }), 'a record run names no event')
  assert.ok(!checkRunTrigger({ ...run, previous: { attributes: {}, relationships: {} } }), 'previous holds references, as record tools answer')
  for (const member of ['change', 'changedFields', 'previous', 'payloadOmitted']) {
    assert.ok(!checkRunTrigger({ type: 'launch', [member]: run[member] ?? true }), `only a record run has ${member}`)
    assert.ok(!checkRunTrigger({ type: 'event', event: 'pat.created', eventId: run.eventId, occurredAt: run.occurredAt, [member]: run[member] ?? true }), `an event run has no ${member}`)
  }
  assert.ok(checkRunError({ name: 'Flow.RunAsRequired' }))
  assert.match(runError.description, /Flow\.RunAsRequired/)
})

test('the slice p3/07 constraints, filters and launch relationship are published (C2, C8, C9)', () => {
  const codes = new Map(errors.constraints.map((c) => [c.code, c]))
  for (const code of ['noFlowAccess', 'fieldsNeedUpdate', 'recordNotAllowed']) assert.equal(codes.get(code)?.since, 'p3/07', code)
  assert.ok(codes.has('inputSchemaNotAllowed'))
  const runs = YAML.parse(readFileSync(new URL('../openapi/core/flow-runs.yaml', import.meta.url), 'utf8'))
  const names = runs.paths['/api/flow-runs'].get.parameters.map((p) => p.name).filter(Boolean)
  for (const name of ['filter[collection]', 'filter[record]']) assert.ok(names.includes(name), name)
  const relationships = runs.components.schemas.create.properties.data.properties.relationships
  assert.equal(relationships.maxProperties, 2)
  assert.deepEqual(relationships.properties.record.properties.data.required, ['type', 'id'])
  assert.match(runs.info.description, /`WRITER`/)
})

// Approvals in the app (kn-dev spec p3/12): a record's readers read its runs, projected (C6), a run's
// flowDisplayName (C7), and a manual flow that declares its collection (C8).

const manualTriggerType = {
  key: 'manual',
  displayName: 'Manual',
  description: 'Started by the launch API or by a scheduled job of the flow.run job type.',
  configSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      collection: { type: 'string', maxLength: 100, 'x-kn-ref': { type: 'collections', by: 'key', scope: 'tenant', onDelete: 'restrict' } },
    },
  },
  requiresRunAs: false,
  inputSchemaAllowed: true,
  runState: { type: 'object', properties: { input: { type: 'object' }, trigger: { type: 'object' }, record: { type: 'object' } }, required: ['trigger', 'input'] },
  since: 'p3/02',
}

test('a manual flow may declare its collection, a graph edge as the record trigger names one (C8)', () => {
  assert.ok(checkTriggerType(manualTriggerType), JSON.stringify(checkTriggerType.errors))
  const meta = read('schemas/config/config-type-schema.v1.schema.json')
  const checkRef = ajv.compile({ $defs: meta.$defs, $ref: '#/$defs/ref' })
  assert.ok(checkRef(manualTriggerType.configSchema.properties.collection['x-kn-ref']))
  assert.deepEqual(manualTriggerType.configSchema.properties.collection['x-kn-ref'], recordTriggerType.configSchema.properties.collection['x-kn-ref'])
  assert.ok(checkTrigger({ type: 'manual', config: { collection: 'invoices' } }))
  assert.ok(checkTrigger({ type: 'manual', config: {} }), 'the collection is optional')
  assert.match(triggerTypes.description, /p3\/12 C8/)
  assert.ok(checkRunTrigger({ type: 'launch' }), "a launch's trigger stays launch")
})

test('a launch names a record of its flow collection, after its own checks (C8)', () => {
  const runs = YAML.parse(readFileSync(new URL('../openapi/core/flow-runs.yaml', import.meta.url), 'utf8'))
  const launch = runs.paths['/api/flow-runs'].post.description
  for (const phrase of [/manual flow\s+that declares one/, /one answer for both/, /unknown collection''?s name\s+included/, /retry keeps both/, /without `record` stays allowed/]) {
    assert.match(launch, phrase)
  }
  assert.match(runs.components.schemas.create.properties.data.properties.relationships.properties.record.description, /p3\/12 C8/)
})

test("a record's readers read its runs projected, on the list and its aggregate (C6, C7)", () => {
  const runs = YAML.parse(readFileSync(new URL('../openapi/core/flow-runs.yaml', import.meta.url), 'utf8'))
  const list = runs.paths['/api/flow-runs'].get
  const aggregate = runs.paths['/api/flow-runs/_aggregate']?.get
  assert.ok(aggregate, 'the aggregate is declared')
  for (const op of [list, aggregate]) {
    assert.equal(op['x-kn-caller'], 'member')
    const names = op.parameters.map((p) => p.name).filter(Boolean)
    for (const name of ['filter[collection]', 'filter[record]']) assert.ok(names.includes(name), name)
    assert.ok(op.responses['400'] && op.responses['403'])
  }
  assert.match(list.description, /`400 INVALID_QUERY`/)
  assert.match(list.description, /without both is `403 FORBIDDEN`/)
  assert.match(list.description, /`filter\[test\]` names a hidden field/)
  const info = runs.info.description
  for (const name of ['status', 'flowName', 'flowDisplayName', 'queuedAt', 'startedAt', 'finishedAt']) assert.match(info, new RegExp(`\`${name}\``))
  assert.match(info, /`trigger` reduced to `\{"type"\}`/)
  assert.match(info, /`actor` and `record` with `data` only/)
  assert.match(info, /no `meta`/)
  assert.match(info, /`flowDisplayName`, its pinned version''?s `displayName`/)
  // Kn-dev spec p8/19 R19: a launcher reads their own run, projected; steps stay admin-only.
  assert.equal(runs.paths['/api/flow-runs/{id}'].get['x-kn-caller'], 'member')
  assert.equal(runs.paths['/api/flow-runs/{id}/steps'].get['x-kn-caller'], 'admin')
})

test('a member launches a flow that names their profile (kn-dev spec p8/19 R5–R13, R18, R19, R24)', () => {
  const runs = YAML.parse(readFileSync(new URL('../openapi/core/flow-runs.yaml', import.meta.url), 'utf8'))
  const launch = runs.paths['/api/flow-runs'].post
  assert.equal(launch['x-kn-caller'], 'member')
  assert.deepEqual(launch['x-kn-agent'], { expose: 'tool', tier: 'write', gate: 'none' })
  for (const phrase of [/`launchers`/, /one answer for every case/, /`400 inputNotAllowed`/, /`meta.reason` `recordAccess`/, /`429 FLOW_LAUNCH_LIMIT`/, /`runAs` never applies/, /no\s+`input`, no `meta`/]) {
    assert.match(launch.description, phrase)
  }
  assert.ok(launch.responses['429'])
  const read = runs.paths['/api/flow-runs/{id}'].get
  assert.deepEqual(read['x-kn-agent'], { expose: 'tool', tier: 'read', gate: 'none' })
  assert.match(read.description, /`404 NOT_FOUND`, the answer of an unknown id/)
  for (const path of ['/api/flow-runs/{id}/steps', '/api/flow-runs/{id}/signals']) {
    assert.deepEqual(runs.paths[path].get['x-kn-agent'].gate, { system: 'MANAGE_WORKFLOWS' }, path)
  }
  assert.deepEqual(runs.paths['/api/flow-runs'].get['x-kn-agent'].gate, { system: 'MANAGE_WORKFLOWS' })
})

test('launchable flows: the read the confirmation and the agents use (kn-dev spec p8/19 R14, R15, R24)', () => {
  const doc = YAML.parse(readFileSync(new URL('../openapi/core/launchable-flows.yaml', import.meta.url), 'utf8'))
  const list = doc.paths['/api/launchable-flows'].get
  const one = doc.paths['/api/launchable-flows/{id}'].get
  for (const [op, id] of [[list, 'listLaunchableFlows'], [one, 'getLaunchableFlow']]) {
    assert.equal(op.operationId, id)
    assert.equal(op['x-kn-caller'], 'member')
    assert.deepEqual(op['x-kn-agent'], { expose: 'tool', tier: 'read', gate: 'none' })
    assert.equal(op.responses['200'].headers['Cache-Control'].schema.const, 'private, no-store')
  }
  assert.deepEqual(list.parameters.map((p) => p.name), ['filter[name][eq]', 'sort', 'page[size]', 'page[after]', 'fields[launchable-flows]'])
  const schema = JSON.parse(readFileSync(new URL('../schemas/flows/launchable-flow.v1.schema.json', import.meta.url), 'utf8'))
  assert.deepEqual(Object.keys(schema.$defs.attributes.properties).sort(), ['collection', 'description', 'displayName', 'inputSchema', 'name'])
  assert.equal(schema.$defs.attributes.additionalProperties, false)
  assert.equal(schema.$defs.resource.additionalProperties, false)
  assert.equal(schema.$defs.resource.properties.id['x-kn-id-prefix'], 'flw')
  assert.match('flw_0000000000000000000001', new RegExp(schema.$defs.resource.properties.id.pattern))
})


test('llm.complete publishes the review and replay guard input/output contract', () => {
  const schema = read('schemas/flows/llm-tool-io.v1.schema.json')
  const catalog = JSON.parse(readFileSync(new URL('../../kn-core/metadata/system/records/flow-tools.json', import.meta.url), 'utf8'))
  const tool = catalog.records.find((item) => item.key === 'llm.complete')
  assert.deepEqual(schema.$defs.input, tool.inputSchema)
  assert.deepEqual(schema.$defs.output, tool.outputSchema)
  const input = ajv.compile(schema.$defs.input)
  assert.ok(input({ prompt: { name: 'p' }, review: { process: 'review' }, replay: false }))
  assert.ok(!input({ prompt: { name: 'p' }, review: { timeoutSeconds: 10 } }))
  assert.match(schema.$defs.input.properties.replay.description, /Tenant replay mode always refuses live egress/)
  const output = ajv.compile(schema.$defs.output)
  assert.ok(output({ output: {}, call: 'call', promptVersion: 1, model: 'm', usage: {}, cost: {}, replayed: true }))
  assert.ok(!output({ output: {}, call: 'call', promptVersion: 1, model: 'm', usage: {}, cost: {} }))
})

test('an event run gets wire ids, by the annotations of its input schema (kn-dev spec p10/09 R37)', () => {
  for (const vector of vectors.encode) assert.equal(wireId(vector.prefix, vector.uuid), vector.wire)
  const schema = catalog.eventTypes.find((entry) => entry.eventType === 'form-document.signed').inputSchema
  const id = vectors.encode[1].uuid
  const input = wireInput(
    schema,
    { target: { type: 'form-document', id, name: null }, user: null, details: { collection: 'employments', record: id, document: id, app: id } },
    { employments: 'emp' },
  )
  assert.equal(input.target.id, wireId('fdo', id))
  assert.equal(input.details.record, wireId('emp', id))
  assert.equal(input.details.document, wireId('gdo', id))
  assert.equal(input.details.app, id, 'only an annotated member is an id')
  assert.equal(input.user, null)
})

test('script.run takes a source and any input (kn-dev spec p8/42 R1, R6)', () => {
  const schema = read('schemas/flows/tools/script.run.v1.schema.json')
  for (const part of ['input', 'output']) {
    assert.ok(checkSubset(schema.$defs[part]), `${part}: ${JSON.stringify(checkSubset.errors)}`)
  }
  const input = ajv.compile(schema.$defs.input)
  const source = 'export default function (state) { return state }'
  for (const value of [null, 0, '', [], {}]) assert.ok(input({ source, input: value }), JSON.stringify(value))
  assert.ok(!input({ source }), 'the input is always named: a script sees what the flow says')
  assert.ok(!input({ source: '', input: {} }), 'an empty script is refused')
  assert.ok(!input({ input: {} }), 'the source is required')
  assert.ok(!input({ source, input: {}, timeoutSeconds: 5 }), 'nothing else')
  const output = ajv.compile(schema.$defs.output)
  for (const value of [null, 1, 'x', [1], { a: 1 }]) assert.ok(output(value), JSON.stringify(value))
})

test('a script evaluation answers an output, an error or neither (kn-dev spec p8/42 R21, R22)', () => {
  const schema = read('schemas/core/flow-script-evaluation.v1.schema.json')
  const request = ajv.compile({ ...schema, $id: undefined, $defs: undefined })
  const ask = (attributes) => request({ data: { type: 'flow-script-evaluations', attributes } })
  assert.ok(ask({ source: 'x' }), 'a check only')
  assert.ok(ask({ source: 'x', input: null }), 'null is an input')
  assert.ok(!ask({ input: {} }), 'the source is required')
  const attributes = ajv.compile(schema.$defs.response.properties.data.properties.attributes)
  const usage = { fuel: 1, memoryBytes: 1, durationMs: 1 }
  assert.ok(attributes({ status: 'VALID' }))
  assert.ok(attributes({ status: 'SUCCEEDED', output: null, logs: [], usage }))
  assert.ok(attributes({ status: 'FAILED', error: { name: 'Script.Invalid', cause: 'x', line: 1, column: 2 } }))
  assert.ok(!attributes({ status: 'SUCCEEDED', logs: [], usage }), 'a success has its output')
  assert.ok(!attributes({ status: 'FAILED' }), 'a failure says why')
  assert.ok(!attributes({ status: 'VALID', output: 1 }), 'a check runs nothing')
  assert.ok(!attributes({ status: 'FAILED', output: 1, error: { name: 'Script.Failed', cause: 'x' } }))
})
