// kn-dev spec p4/07 C7, C8, C11, C12: a port call's id, the provider's request and answer, and the
// broker's resource. The call-id vectors are UUIDv5 in the schema's namespace; the schemas take
// exactly the shapes the spec names.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

import { NAMESPACE, buildVectors, callId, callIdName, readVectors, uuidv5 } from './port-call.mjs'

const read = (path) => JSON.parse(readFileSync(path, 'utf8'))
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
for (const path of ['schemas/module/manifest.v2.schema.json', 'schemas/modules/port-call.v1.schema.json', 'schemas/modules/port-calls.v1.schema.json']) ajv.addSchema(read(path))
const PORT_CALL = 'https://schemas.kelta.io/kn-protocol/schemas/modules/port-call.v1.schema.json'
const PORT_CALLS = 'https://schemas.kelta.io/kn-protocol/schemas/modules/port-calls.v1.schema.json'
const request = ajv.getSchema(PORT_CALL)
const answer = ajv.getSchema(`${PORT_CALL}#/$defs/answer`)
const resource = ajv.getSchema(PORT_CALLS)
const create = ajv.getSchema(`${PORT_CALLS}#/$defs/create`)
const result = ajv.getSchema(`${PORT_CALLS}#/$defs/result`)
const vectors = readVectors()

test('the namespace is the one C11 names, in the schema and the vectors', () => {
  assert.equal(NAMESPACE, '5fe5ef97-380a-4c88-8200-b3f11752057a')
  assert.equal(vectors.namespace, NAMESPACE)
  // RFC 9562 Appendix A.4: the DNS namespace and www.example.com.
  assert.equal(uuidv5('6ba7b810-9dad-11d1-80b4-00c04fd430c8', 'www.example.com'), '2ed6657d-e927-568b-95e1-2665a8aea6a2')
})

test('every call id is the UUIDv5 of its five parts, each followed by a newline', () => {
  assert.deepEqual(vectors, JSON.parse(JSON.stringify(buildVectors())))
  for (const vector of vectors.vectors) {
    assert.equal(vector.name, `${vector.tenantId}\n${vector.caller}\n${vector.port}\n${vector.op}\n${vector.key}\n`)
    assert.equal(vector.name, callIdName(vector))
    assert.equal(vector.callId, callId(vector))
    assert.match(vector.callId, /^[0-9a-f]{8}-[0-9a-f]{4}-5[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/)
  }
  assert.equal(new Set(vectors.vectors.map((v) => v.callId)).size, vectors.vectors.length, 'two callers, tenants, ports or ops never meet')
  assert.ok(vectors.vectors.some((v) => v.caller.startsWith('module:')) && vectors.vectors.some((v) => v.caller.startsWith('tenant-module:')))
})

test("the provider's request carries the call, the caller and the deadline, and no tenant (C7)", () => {
  const schema = read('schemas/modules/port-call.v1.schema.json')
  const [example] = schema.examples
  assert.equal(request(example), true, JSON.stringify(request.errors))
  assert.equal(example.callId, vectors.vectors[0].callId)
  assert.deepEqual([...schema.required].sort(), ['callId', 'caller', 'input', 'op', 'port', 'timeoutMs', 'version'])
  assert.equal(request({ ...example, tenantId: vectors.vectors[0].tenantId }), false, 'the tenant is the assertion\'s')
  assert.equal(request({ ...example, caller: { ...example.caller, tenantModule: undefined } }), false)
  assert.equal(request({ ...example, caller: { module: 'kn-identity', tier: 'system', tenantModule: null } }), true)
  assert.equal(request({ ...example, timeoutMs: 30001 }), false)
  assert.equal(request({ ...example, op: 'Find' }), false)
})

test('the answer is exactly output or a named error (C12)', () => {
  assert.equal(answer({ output: {} }), true)
  assert.equal(answer({ error: { name: 'Crm.NotFound', cause: 'x'.repeat(1000) } }), true)
  assert.equal(answer({ error: { name: 'Crm.NotFound', cause: 'x'.repeat(1001) } }), false, 'cause at most 1000 characters')
  assert.equal(answer({ output: {}, error: { name: 'Crm.NotFound' } }), false, 'not both')
  assert.equal(answer({ output: [] }), false, 'output is an object')
  assert.equal(answer({}), false)
  assert.equal(answer({ error: { name: 'Crm.NotFound', value: 'secret' } }), false)
  for (const name of ['States.Timeout', 'Flow.Failed', 'Port.Unavailable', 'Module.Unavailable']) assert.equal(answer({ error: { name } }), false, `${name} is the platform's`)
  for (const name of ['notify.invalid', 'Notify', 'Notify.', 'Notify.in_valid']) assert.equal(answer({ error: { name } }), false, name)
  assert.equal(answer({ error: { name: 'Notify.UnknownTemplate' } }), true)
})

test('the public request, the internal request and the result (C8, C9)', () => {
  const schema = read('schemas/modules/port-calls.v1.schema.json')
  for (const example of schema.examples) assert.equal(resource(example), true, JSON.stringify(resource.errors))
  const [doc] = schema.$defs.create.examples
  assert.equal(create(doc), true, JSON.stringify(create.errors))
  const attributes = doc.data.attributes
  const withAttributes = (a) => create({ data: { type: 'port-calls', attributes: a } })
  assert.equal(withAttributes({ ...attributes, idempotencyKey: 'a b' }), false, 'key grammar')
  assert.equal(withAttributes({ ...attributes, idempotencyKey: 'x'.repeat(201) }), false)
  assert.equal(withAttributes({ ...attributes, timeoutMs: 99 }), false)
  assert.equal(withAttributes({ ...attributes, timeoutMs: 30000 }), true)
  assert.equal(withAttributes({ ...attributes, input: 'x' }), false, 'input is an object')
  assert.equal(withAttributes({ ...attributes, module: 'acc-shop' }), false)
  const ok = schema.examples[0].attributes
  assert.equal(result(ok), true)
  assert.equal(result({ ...ok, error: { name: 'Crm.NotFound' } }), false, 'an output outcome has no error')
  assert.equal(result({ ...schema.examples[1].attributes, output: {} }), false, 'an error outcome has no output')
})

test('kn-notify provides kn-notify.send v6 (which serves v1 to v5), kn-identity requires v1 optionally (C19, C22; p6/06 C13; p6/08 C14)', () => {
  const notify = read('modules/kn-notify/kn-module.json')
  const identity = read('modules/kn-identity/kn-module.json')
  assert.equal(notify.version, '3.6.1') // p11/06: report deliveries
  assert.deepEqual(notify.provides, [
    {
      port: 'kn-notify.send',
      version: 6,
      description: 'Sends email and notifications from your tenant with its message templates.',
      operations: [
        { op: 'send', runtime: 'native', timeoutMs: 10000 },
        { op: 'statuses', runtime: 'native', timeoutMs: 10000 },
        { op: 'notify', runtime: 'native', timeoutMs: 30000 },
      ],
    },
    {
      port: 'kn-notify.deliveries',
      version: 1,
      description: 'Reports the later outcome of a message a connector sent.',
      operations: [{ op: 'report', runtime: 'native', timeoutMs: 10000 }],
    },
  ])
  assert.equal(notify.baseUrl, undefined, 'a native module has no base URL')
  assert.equal(identity.version, '1.21.2')
  assert.deepEqual(identity.requires, [{ port: 'kn-notify.send', version: 1, optional: true }])
})

test('the kn-notify.send contract: a closed input without tenant, source or key, and its names (C22)', () => {
  const port = read('schemas/ports/kn-notify.send.v1.schema.json')
  const portAjv = new Ajv2020({ strict: false })
  addFormats(portAjv)
  for (const path of ['schemas/notify/message-body.v1.schema.json', 'schemas/notify/message-template.v1.schema.json', 'schemas/jsonapi/document.schema.json', 'schemas/notify/email-message.v1.schema.json']) portAjv.addSchema(read(path))
  portAjv.addSchema(port)
  const input = portAjv.getSchema(port.$id)
  const output = portAjv.getSchema(`${port.$id}#/$defs/output`)
  for (const example of port.examples) assert.ok(input(example), JSON.stringify(input.errors))
  const good = { to: 'ada@example.com', templateKey: 'user.invite' }
  for (const member of ['tenantId', 'source', 'idempotencyKey']) assert.ok(!input({ ...good, [member]: 'x' }), `${member} is not an input member`)
  assert.ok(!input({ to: 'ada@example.com' }), 'a template is required')
  assert.ok(output({ id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0b02', status: 'QUEUED', locale: 'en', replayed: true }))
  assert.ok(!output({ id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0b02', status: 'QUEUED', locale: 'en' }), 'replayed is always said')
  assert.deepEqual(port.$defs.errorName.enum, ['Notify.UnknownTemplate', 'Notify.Invalid', 'Notify.LimitExceeded'])
  for (const name of port.$defs.errorName.enum) assert.ok(answer({ error: { name } }), name)
})

test('kn-notify.send v2: v1 plus six checked header members, and messageId in the output (p6/06 C13)', () => {
  const v1 = read('schemas/ports/kn-notify.send.v1.schema.json')
  const port = read('schemas/ports/kn-notify.send.v2.schema.json')
  const portAjv = new Ajv2020({ strict: false })
  addFormats(portAjv)
  for (const path of ['schemas/notify/message-body.v1.schema.json', 'schemas/notify/message-template.v1.schema.json', 'schemas/jsonapi/document.schema.json', 'schemas/notify/email-message.v1.schema.json']) portAjv.addSchema(read(path))
  portAjv.addSchema(v1)
  portAjv.addSchema(port)
  const input = portAjv.getSchema(port.$id)
  const inputV1 = portAjv.getSchema(v1.$id)
  const output = portAjv.getSchema(`${port.$id}#/$defs/output`)
  for (const example of port.examples) assert.ok(input(example), JSON.stringify(input.errors))
  // Every v1 input is a v2 input; the header members are v2's only.
  for (const example of v1.examples) assert.ok(input(example), JSON.stringify(input.errors))
  const [reply] = port.examples
  assert.ok(!inputV1(reply), 'v1 is closed: the header members are unknown to it')
  assert.deepEqual(Object.keys(port.$defs.input.properties).sort(), [...Object.keys(v1.$defs.input.properties), 'replyTo', 'fromName', 'fromAddress', 'inReplyTo', 'references', 'autoSubmitted'].sort())
  // A record of a tenant collection with underscores (kn_support_threads) is a valid linkage, in v1 and v2.
  assert.ok(inputV1({ to: 'ada@example.com', templateKey: 'acc_shop.welcome', record: { type: 'kn_support_threads', id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0901' } }))
  assert.ok(!inputV1({ to: 'ada@example.com', templateKey: 'acc_shop.welcome', record: { type: 'Threads', id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0901' } }))
  const good = { to: 'ada@example.com', templateKey: 'acc_shop.welcome' }
  const vectors = [
    ['inReplyTo', '<a@b>', true],
    ['inReplyTo', `<${'a'.repeat(250)}@${'b'.repeat(250)}>`, true],
    ['inReplyTo', `<${'a'.repeat(251)}@b>`, false],
    ['inReplyTo', 'a@b', false],
    ['inReplyTo', '<a b@c>', false],
    ['inReplyTo', '<a@b>\r\nBcc: x@example.com', false],
    ['inReplyTo', '<ab>', false],
    ['inReplyTo', '<a<b@c>', false],
    ['references', ['<a@b>'], true],
    ['references', [], false],
    ['references', Array.from({ length: 21 }, (_, n) => `<${n}@b>`), false],
    ['references', ['<a@b>', 'x'], false],
    ['replyTo', 'support+r.k1@reply.example.com', true],
    ['replyTo', 'x'.repeat(255), false],
    ['fromName', 'Example Support', true],
    ['fromName', '', false],
    ['fromName', 'x'.repeat(101), false],
    ['fromName', 'Evil\r\nBcc: x@example.com', false],
    ['autoSubmitted', 'no', true],
    ['autoSubmitted', 'auto-replied', true],
    ['autoSubmitted', 'auto-notified', false],
  ]
  for (const [member, value, valid] of vectors) assert.equal(input({ ...good, [member]: value }), valid, `${member} ${JSON.stringify(value).slice(0, 60)}`)
  const [answer0] = port.$defs.output.examples
  assert.ok(output(answer0), JSON.stringify(output.errors))
  assert.match(answer0.messageId, /^<[^<>@ ]+@[^<>@ ]+>$/, 'messageId carries its angle brackets')
  assert.ok(output({ ...answer0, messageId: null }))
  const { messageId, ...v1Shape } = answer0
  assert.ok(!output(v1Shape), 'messageId is always said')
  assert.ok(portAjv.getSchema(`${v1.$id}#/$defs/output`)(v1Shape), 'without it, the output is v1\'s')
  assert.deepEqual(port.$defs.errorName.enum, v1.$defs.errorName.enum)
})

test('module mail has its own hourly cap, which a tenant may only lower (C22)', () => {
  const settings = read('modules/kn-notify/package/platform/setting-definitions.json').records
  const cap = settings.find((s) => s.key === 'notify.modules.max-sends-per-hour')
  const flows = settings.find((s) => s.key === 'notify.flows.max-sends-per-hour')
  assert.deepEqual(cap.schema, { type: 'integer', minimum: 0, maximum: 100000, 'x-kn-check': 'at-most-inherited' })
  assert.equal(cap.default, 1000)
  assert.deepEqual([cap.allowedScopes, cap.exposure, cap.category], [flows.allowedScopes, flows.exposure, flows.category])
})

test("the broker's limits are core's platform guard settings (C13)", () => {
  const settings = read('packages/core/platform/setting-definitions.json').records
  const rate = settings.find((s) => s.key === 'modules.ports.max-calls-per-minute')
  const bytes = settings.find((s) => s.key === 'modules.ports.max-payload-bytes')
  assert.deepEqual([rate.schema.minimum, rate.schema.maximum, rate.default], [1, 60000, 600])
  assert.deepEqual([bytes.schema.minimum, bytes.schema.maximum, bytes.default], [1024, 4194304, 262144])
  for (const s of [rate, bytes]) assert.deepEqual([s.allowedScopes, s.guard], [['platform'], true])
})

test('kn-files provides kn-files.attachments v1: six native operations, closed inputs, its names (kn-dev spec p6/04 C9)', () => {
  const files = read('modules/kn-files/kn-module.json')
  const [provided] = files.provides
  assert.equal(files.provides.length, 1)
  assert.deepEqual([provided.port, provided.version], ['kn-files.attachments', 1])
  assert.deepEqual(provided.operations.map((o) => [o.op, o.runtime, o.timeoutMs]), ['create', 'complete', 'get', 'list', 'download-link', 'delete'].map((op) => [op, 'native', 10000]))
  assert.equal(files.baseUrl, undefined, 'a native module has no base URL')
  const port = read('schemas/ports/kn-files.attachments.v1.schema.json')
  const portAjv = new Ajv2020({ strict: false })
  addFormats(portAjv)
  portAjv.addSchema(port)
  const of = (name) => portAjv.getSchema(`${port.$id}#/$defs/${name}`)
  for (const op of ['create', 'complete', 'get', 'list', 'downloadLink', 'delete']) assert.ok(of(`${op}Input`) && of(`${op}Output`), op)
  const create = portAjv.getSchema(port.$id)
  for (const example of port.examples) assert.ok(create(example), JSON.stringify(create.errors))
  const good = port.examples[0]
  for (const member of ['tenantId', 'caller', 'contentType', 'status', 'key']) assert.ok(!create({ ...good, [member]: 'x' }), `${member} is not an input member`)
  assert.ok(!create({ ...good, sha256: good.sha256.toUpperCase() }), 'sha256 is lowercase hex')
  const attachment = port.$defs.attachment.examples[0]
  assert.ok(of('getOutput')(attachment))
  assert.ok(!of('getOutput')({ ...attachment, key: 't/x/a/y' }), 'an attachment never carries its object key')
  const upload = {
    url: 'https://files.example.net/bucket/t/x/a/y?X-Amz-Signature=0',
    method: 'PUT',
    headers: { 'content-type': 'application/octet-stream', 'content-length': '812', 'x-amz-checksum-sha256': 'n4bQgYhMfWWaL+qgxVrQFaO/TxsrC4Is0V1sFbDwCgg=', 'if-none-match': '*' },
    expiresAt: '2026-11-20T09:05:00Z',
  }
  const pending = { ...attachment, status: 'PENDING', contentType: null, storedAt: null }
  assert.ok(of('createOutput')({ ...pending, upload }), JSON.stringify(of('createOutput').errors))
  assert.ok(!of('createOutput')(pending), 'create answers its upload link')
  assert.ok(of('listOutput')({ attachments: [attachment], next: null }))
  assert.ok(!of('listOutput')({ attachments: [attachment] }), 'next is always said')
  assert.ok(of('deleteOutput')({}))
  assert.ok(!of('idInput')({ id: 'not-a-uuid' }))
  assert.deepEqual(port.$defs.errorName.enum, ['Files.NotFound', 'Files.Forbidden', 'Files.Invalid', 'Files.TooLarge', 'Files.TypeNotAllowed', 'Files.LimitReached', 'Files.StorageFull', 'Files.NotUploaded', 'Files.Unavailable'])
  for (const name of port.$defs.errorName.enum) assert.ok(answer({ error: { name } }), name)
})

test('kn-notify.send v3: v2 plus statuses, ids in, the caller\'s own states out (p6/08 C14)', () => {
  const v1 = read('schemas/ports/kn-notify.send.v1.schema.json')
  const v2 = read('schemas/ports/kn-notify.send.v2.schema.json')
  const port = read('schemas/ports/kn-notify.send.v3.schema.json')
  const portAjv = new Ajv2020({ strict: false })
  addFormats(portAjv)
  for (const path of ['schemas/notify/message-body.v1.schema.json', 'schemas/notify/message-template.v1.schema.json', 'schemas/jsonapi/document.schema.json', 'schemas/notify/email-message.v1.schema.json']) portAjv.addSchema(read(path))
  for (const schema of [v1, v2, port]) portAjv.addSchema(schema)
  const send = portAjv.getSchema(port.$id)
  const input = portAjv.getSchema(`${port.$id}#/$defs/statusesInput`)
  const output = portAjv.getSchema(`${port.$id}#/$defs/statusesOutput`)
  for (const example of [...v2.examples, ...port.examples]) assert.ok(send(example), JSON.stringify(send.errors))
  for (const example of port.$defs.statusesInput.examples) assert.ok(input(example), JSON.stringify(input.errors))
  for (const example of port.$defs.statusesOutput.examples) assert.ok(output(example), JSON.stringify(output.errors))
  const id = (n) => `019a3d6e-5f00-7c3a-9b1e-${String(n).padStart(12, '0')}`
  assert.ok(input({ ids: Array.from({ length: 200 }, (_, n) => id(n)) }))
  assert.ok(!input({ ids: Array.from({ length: 201 }, (_, n) => id(n)) }), 'at most 200')
  assert.ok(!input({ ids: [] }), 'at least one')
  assert.ok(!input({ ids: [id(1), id(1)] }), 'distinct')
  assert.ok(!input({ ids: ['x'] }), 'uuids')
  assert.ok(!input({ ids: [id(1)], module: 'acc-shop' }), 'closed: the caller is the call\'s')
  assert.ok(output({ messages: [] }), 'none of the ids may be the caller\'s')
  assert.ok(!output({ messages: [{ id: id(1), status: 'SENT' }] }), 'error is always said')
  assert.ok(!output({ messages: [{ id: id(1), status: 'FAILED', error: 'RELAY_REJECTED (535) the relay said no' }] }), 'a code, never text')
  assert.deepEqual(port.$defs.errorName.enum, v2.$defs.errorName.enum)
})
