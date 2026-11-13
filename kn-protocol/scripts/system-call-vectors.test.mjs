// kn-dev spec p4/07 C9: the system-call vectors verify as they say with the reference verifier of
// scripts/system-call.mjs; their key and JWKS are consistent; every valid vector's assertion is the
// contract's header and claims; and the vectors are what the generator builds (RS256 is
// deterministic, so a hand edit fails here).
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

import { HEADER, SYSTEM_CALL_TYP, buildVectors, readVectors, sha256, thumbprint, verifySystemCall } from './system-call.mjs'

const vectors = readVectors()
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
const read = (path) => JSON.parse(readFileSync(path, 'utf8'))
const assertion = ajv.compile(read('schemas/modules/system-call.v1.schema.json'))
const ports = read('schemas/modules/port-calls.v1.schema.json')
for (const path of ['schemas/module/manifest.v2.schema.json', 'schemas/modules/port-call.v1.schema.json']) ajv.addSchema(read(path))
ajv.addSchema(ports)
const body = ajv.getSchema(`${ports.$id}#/$defs/systemRequest`)

const bodyOf = (vector) => Buffer.from(vector.request.body, 'base64')
const contextOf = (vector) => ({ issuer: vectors.issuer, audience: vectors.audience, keys: vectors.jwks.keys, now: vector.now, skew: vectors.skew, seen: new Set(vector.seen) })
const decoded = (vector) => {
  const [header, claims] = vector.request.headers[HEADER].split('.')
  return { header: JSON.parse(Buffer.from(header, 'base64url')), claims: JSON.parse(Buffer.from(claims, 'base64url')) }
}

test('the file is what scripts/system-call.mjs builds', () => {
  assert.deepEqual(vectors, JSON.parse(JSON.stringify(buildVectors())))
})

test("the JWKS is the test key's public half, its kid the RFC 7638 thumbprint", () => {
  const [key] = vectors.jwks.keys
  assert.equal(vectors.jwks.keys.length, 1)
  assert.equal(key.kid, thumbprint(vectors.key))
  assert.deepEqual([key.kty, key.n, key.e, key.alg], ['RSA', vectors.key.n, vectors.key.e, 'RS256'])
  for (const member of ['d', 'p', 'q', 'dp', 'dq', 'qi']) assert.equal(Object.hasOwn(key, member), false, member)
  assert.match(vectors.description, /TEST-ONLY/)
})

test('every vector verifies to its expected result, one check at a time', () => {
  const names = new Set()
  for (const vector of vectors.vectors) {
    assert.equal(names.has(vector.name), false, `${vector.name} twice`)
    names.add(vector.name)
    const verdict = verifySystemCall({ ...vector.request, body: bodyOf(vector) }, contextOf(vector))
    if (vector.expect.ok) assert.deepEqual(verdict, vector.expect, vector.name)
    else assert.deepEqual([verdict.ok, verdict.check], [false, vector.expect.check], `${vector.name}: ${JSON.stringify(verdict)}`)
  }
})

test('every check S1 to S9 has a failing vector, and the cases C9 names are there', () => {
  const checks = new Set(vectors.vectors.filter((v) => !v.expect.ok).map((v) => v.expect.check))
  for (let n = 1; n <= 9; n++) assert.equal(checks.has(`S${n}`), true, `S${n}`)
  const names = new Set(vectors.vectors.map((v) => v.name))
  for (const name of ['valid', 'typ-access-token', 'aud-other', 'body-tampered', 'expired', 'lifetime-over-60', 'jti-replayed']) assert.ok(names.has(name), name)
})

test("a valid vector carries the contract's header and claims, and a body the internal route takes", () => {
  for (const vector of vectors.vectors.filter((v) => v.expect.ok)) {
    const { header, claims } = decoded(vector)
    assert.equal(header.typ.toLowerCase(), SYSTEM_CALL_TYP)
    const strict = { header: { ...header, typ: SYSTEM_CALL_TYP }, claims }
    assert.equal(assertion(strict), true, `${vector.name}: ${JSON.stringify(assertion.errors)}`)
    assert.equal(claims.body_sha256, sha256(bodyOf(vector)))
    assert.ok(claims.exp - claims.iat <= 60)
    const request = JSON.parse(bodyOf(vector).toString('utf8'))
    assert.equal(body(request), true, JSON.stringify(body.errors))
  }
})

test('the internal body names no caller and no tenant (C9)', () => {
  const [example] = ports.$defs.systemRequest.examples
  assert.equal(body(example), true, JSON.stringify(body.errors))
  assert.equal(body({ ...example, module: 'kn-identity' }), false, 'module is refused')
  assert.equal(body({ ...example, tenantId: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0701' }), false, 'tenantId is refused')
})
