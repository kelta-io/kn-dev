// kn-dev spec p4/04 C4 and p5/16 C2, C4: an action call's body, a flow's and a direct one, and a
// direct call's id. The call-id vectors are UUIDv5 in the schema's namespace; the schema takes
// exactly the shapes the specs name.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

import { NAMESPACE, buildVectors, callId, callIdName, readVectors } from './action-call.mjs'

const read = (path) => JSON.parse(readFileSync(path, 'utf8'))
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
for (const path of ['schemas/module/manifest.v2.schema.json', 'schemas/modules/action-call.v1.schema.json']) ajv.addSchema(read(path))
const ACTION_CALL = 'https://schemas.kelta.io/kn-protocol/schemas/modules/action-call.v1.schema.json'
const body = ajv.getSchema(ACTION_CALL)
const vectors = readVectors()
const schema = read('schemas/modules/action-call.v1.schema.json')
const [flow, direct] = schema.examples

test('the namespace is the schema\'s, in the vectors too', () => {
  assert.match(NAMESPACE, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/)
  assert.notEqual(NAMESPACE, read('schemas/modules/port-call.v1.schema.json')['x-kn-call-id-namespace'], 'its own namespace')
  assert.equal(vectors.namespace, NAMESPACE)
})

test('every direct call id is the UUIDv5 of its four parts, each followed by a newline (C4)', () => {
  assert.deepEqual(vectors, JSON.parse(JSON.stringify(buildVectors())))
  for (const vector of vectors.vectors) {
    assert.equal(vector.name, `${vector.install}\n${vector.caller}\n${vector.action}\n${vector.key}\n`)
    assert.equal(vector.name, callIdName(vector))
    assert.equal(vector.callId, callId(vector))
    assert.match(vector.callId, /^[0-9a-f]{8}-[0-9a-f]{4}-5[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/)
  }
  assert.equal(new Set(vectors.vectors.map((v) => v.callId)).size, vectors.vectors.length, 'two callers, installs or actions never meet')
})

test("a flow's call and a direct call are one shape (C2)", () => {
  assert.equal(body(flow), true, JSON.stringify(body.errors))
  assert.equal(body(direct), true, JSON.stringify(body.errors))
  assert.equal(flow.direct, false)
  assert.equal(direct.direct, true)
  assert.equal(direct.callId, vectors.vectors[0].callId)
  assert.equal(direct.visitId, direct.callId, 'a direct call is its own visit')
  assert.ok(schema.required.includes('direct'))
  const { direct: _, ...withoutDirect } = flow
  assert.equal(body(withoutDirect), false, 'direct is required')
})

test('a direct call has no run, no step, one attempt and no task (C2)', () => {
  assert.equal(body({ ...direct, runId: flow.runId }), false)
  assert.equal(body({ ...direct, flowId: flow.flowId }), false)
  assert.equal(body({ ...direct, step: 'Sync' }), false)
  assert.equal(body({ ...direct, attempt: 2 }), false)
  assert.equal(body({ ...direct, task: flow.task }), false)
  assert.equal(body({ ...direct, record: null }), true)
  assert.equal(body({ ...flow, runId: null }), false, "a flow's call names its run")
  assert.equal(body({ ...flow, step: null }), false)
})
