// kn-dev spec p4/14 C13–C16, Annex B: the ui-bridge.v1 schema and its vectors. Every valid vector
// is the `$defs` entry it names and the whole schema; every invalid one fails the whole schema;
// every message type has a valid vector; the limits are Annex B's; the reply codes are errors.yaml's
// `protocolCodes`; and an `ArrayBuffer` passes where the schema takes a buffer.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'
import { hydrate } from './ui-bridge.mjs'

const read = (path) => JSON.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const ID = 'https://schemas.kelta.io/kn-protocol/schemas/ui/ui-bridge.v1.schema.json'
const schema = read('schemas/ui/ui-bridge.v1.schema.json')
const vectors = read('schemas/ui/ui-bridge-vectors.json')
const ajv = new Ajv2020({ strict: true, strictTypes: false, strictRequired: false, allErrors: true })
addFormats(ajv)
ajv.addSchema(read('schemas/ui/ui-message-catalog.v1.schema.json'))
ajv.addSchema(schema)
const whole = ajv.getSchema(ID)
const def = (name) => ajv.getSchema(`${ID}#/$defs/${name}`)

test('every valid vector is its $defs entry and a ui-bridge.v1 message', () => {
  assert.ok(vectors.valid.length >= 20)
  for (const v of vectors.valid) {
    const message = hydrate(v.message)
    const check = def(v.def)
    assert.ok(check, `${v.name}: no $defs/${v.def}`)
    assert.equal(check(message), true, `${v.name}: ${JSON.stringify(check.errors)}`)
    assert.equal(whole(message), true, `${v.name}: ${JSON.stringify(whole.errors)}`)
    const side = v.def === 'handshake' ? null : v.from === 'host' ? def('hostMessage') : def('frameMessage')
    if (side) assert.equal(side(message), true, `${v.name} is a ${v.from} message`)
  }
})

test('every invalid vector fails the whole schema', () => {
  assert.ok(vectors.invalid.length >= 30)
  for (const v of vectors.invalid) {
    assert.equal(whole(hydrate(v.message)), false, `${v.name} (${v.why}) passed`)
  }
  const names = [...vectors.valid, ...vectors.invalid].map((v) => v.name)
  assert.equal(new Set(names).size, names.length, 'vector names are unique')
})

test('every message type of Annex B has a valid vector, and no other type exists', () => {
  const types = (v) => (v.def === 'handshake' ? v.message.type : v.message.type)
  const seen = new Set(vectors.valid.map(types))
  const annex = ['hello', 'connect', 'init', 'props', 'context', 'reply', 'resize', 'emit', 'navigate', 'call', 'cancel']
  assert.deepEqual([...seen].sort(), [...annex].sort())
  // The schema's own types: each leaf message def has `type` as a const.
  const consts = new Set()
  const walk = (node) => {
    if (Array.isArray(node)) return node.forEach(walk)
    if (node && typeof node === 'object') {
      if (node.properties?.type?.const) consts.add(node.properties.type.const)
      Object.values(node).forEach(walk)
    }
  }
  walk(schema.$defs)
  assert.deepEqual([...consts].sort(), [...annex].sort())
})

test('the limits are Annex B\'s and the description states each', () => {
  const limits = schema.$defs.limits.const
  assert.deepEqual(limits, {
    handshakeTimeoutMs: 10000,
    helloRepeatMs: 100,
    framesPerPage: 32,
    resizePerSecond: 30,
    emitPerSecond: 20,
    messageBytes: 262144,
    callBodyBytes: 1048576,
    answerBodyBytes: 4194304,
    callsInFlight: 4,
    emitPayloadBytes: 65536,
    resizeHeightMax: 8192,
    callQueryPairs: 64,
    callQueryBytes: 2048,
    navigateParams: 16,
    navigateParamLength: 256,
    callPathLength: 1024,
  })
  for (const value of Object.values(limits)) assert.ok(schema.description.includes(String(value)), `${value} is in the description`)
  const call = schema.$defs.call.allOf[0].properties
  assert.equal(call.path.maxLength, limits.callPathLength)
  assert.equal(call.path.pattern, undefined, 'the path grammar is the host\'s check, not the schema\'s')
  assert.equal(call.query.maxItems, limits.callQueryPairs)
  const params = schema.$defs.navigate.properties.params
  assert.equal(params.maxProperties, limits.navigateParams)
  assert.equal(params.additionalProperties.maxLength, limits.navigateParamLength)
})

test('the reply codes are errors.yaml\'s ui-bridge.v1 protocol codes, and none is an HTTP code', () => {
  const catalog = YAML.parse(readFileSync(new URL('../errors.yaml', import.meta.url), 'utf8'))
  const bridge = catalog.protocolCodes.filter((c) => c.protocol === 'ui-bridge.v1').map((c) => c.code)
  assert.deepEqual([...schema.$defs.replyCode.enum].sort(), [...bridge].sort())
  assert.deepEqual([...bridge].sort(), ['BRIDGE_BUSY', 'BRIDGE_INVALID', 'BRIDGE_NOT_ALLOWED', 'BRIDGE_TOO_LARGE', 'BRIDGE_UNSUPPORTED', 'NETWORK', 'ROUTE_UNKNOWN', 'SESSION_ENDED'])
  const http = new Set([...catalog.codes, ...(catalog.findings ?? []), ...(catalog.notServed ?? [])].map((c) => c.code))
  for (const code of bridge) assert.ok(!http.has(code), `${code} is not an HTTP code`)
  for (const v of vectors.valid.filter((x) => x.message.ok === false)) assert.ok(bridge.includes(v.message.error.code))
  assert.deepEqual(new Set(vectors.valid.filter((x) => x.message.ok === false).map((x) => x.message.error.code)), new Set(bridge), 'each code has an error reply vector')
})

test('an ArrayBuffer passes as a buffer, as a call body and as an answer body', () => {
  const buffer = new ArrayBuffer(3)
  assert.equal(def('buffer')(buffer), true)
  assert.equal(whole({ type: 'call', id: 1, method: 'POST', path: '/x', query: [], headers: {}, body: buffer }), true)
  assert.equal(whole({ type: 'reply', id: 1, ok: true, result: { status: 200, headers: {}, body: buffer } }), true)
  assert.equal(whole({ type: 'call', id: 1, method: 'GET', path: '/x', query: [], headers: {}, body: buffer }), false, 'no body on GET')
  const hydrated = hydrate({ body: { $arrayBuffer: 'AAEC' } }).body
  assert.ok(hydrated instanceof ArrayBuffer)
  assert.deepEqual([...new Uint8Array(hydrated)], [0, 1, 2])
})

test('no member of any message names a token, a cookie or a credential', () => {
  const names = new Set()
  const walk = (node) => {
    if (Array.isArray(node)) return node.forEach(walk)
    if (node && typeof node === 'object') {
      for (const k of Object.keys(node.properties ?? {})) names.add(k)
      Object.values(node).forEach(walk)
    }
  }
  walk(schema.$defs)
  // `theme.tokens` are design tokens (CSS values), the one name the pattern would catch.
  names.delete('tokens')
  for (const name of names) assert.doesNotMatch(name, /token|cookie|authorization|password|secret|session|tenant|user|url/i, name)
})
