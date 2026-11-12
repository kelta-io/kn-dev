// kn-dev spec p4/02 C7–C13, M1–M12, and kn-dev spec p4/06 C14, C15 (M14, the `route` claim): the
// module-call vectors verify as they say, with the
// reference verifier of scripts/module-call.mjs; their key, JWKS, normalization and path cases are
// consistent; and every valid vector's assertion is the contract's header and claims.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

import { CALL_TYP, isRoutePath, normalizeBaseUrl, pathEscapes, readVectors, sha256, thumbprint, verifyCall } from './module-call.mjs'

const vectors = readVectors()
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
const read = (path) => JSON.parse(readFileSync(path, 'utf8'))
ajv.addSchema(read('schemas/modules/module-jwks.v1.schema.json'))
const assertion = ajv.compile(read('schemas/modules/module-call-assertion.v1.schema.json'))
const jwks = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/modules/module-jwks.v1.schema.json')

const bodyOf = (vector) => Buffer.from(vector.request.body, 'base64')
const contextOf = (vector) => ({
  issuer: vectors.issuer,
  audience: vectors.audience,
  keys: vectors.jwks.keys,
  now: vector.now,
  skew: vectors.skew,
  seen: new Set(vector.seen),
})
const decoded = (vector) => {
  const [header, claims] = vector.request.headers.authorization.replace(/^Bearer /, '').split('.')
  return { header: JSON.parse(Buffer.from(header, 'base64url')), claims: JSON.parse(Buffer.from(claims, 'base64url')) }
}

test('the JWKS is the test key\'s public half, its kid the RFC 7638 thumbprint', () => {
  assert.equal(jwks(vectors.jwks), true, JSON.stringify(jwks.errors))
  const [key] = vectors.jwks.keys
  assert.equal(key.kid, thumbprint(vectors.key))
  assert.deepEqual([key.x, key.y], [vectors.key.x, vectors.key.y])
  assert.equal(Object.hasOwn(key, 'd'), false)
})

test('every vector verifies to its expected result, one check at a time', () => {
  const names = new Set()
  for (const vector of vectors.vectors) {
    assert.equal(names.has(vector.name), false, `${vector.name} twice`)
    names.add(vector.name)
    const verdict = verifyCall({ ...vector.request, body: bodyOf(vector) }, contextOf(vector))
    if (vector.expect.ok) assert.equal(verdict.ok, true, `${vector.name}: ${JSON.stringify(verdict)}`)
    else assert.deepEqual([verdict.ok, verdict.check], [false, vector.expect.check], `${vector.name}: ${JSON.stringify(verdict)}`)
  }
})

test('every check M1 to M12 and M14 has a failing vector', () => {
  const checks = new Set(vectors.vectors.filter((v) => !v.expect.ok).map((v) => v.expect.check))
  for (const n of [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14]) assert.equal(checks.has(`M${n}`), true, `M${n}`)
})

test('the route claim is on a call at or below {base path}/routes and on no other (M14, kn-dev spec p4/06 C15)', () => {
  for (const vector of vectors.vectors.filter((v) => v.expect.ok)) {
    const { claims } = decoded(vector)
    assert.equal(claims.route !== undefined, isRoutePath(vector.request.url, vectors.audience), vector.name)
  }
  for (const vector of vectors.vectors.filter((v) => v.expect.check === 'M14')) {
    const { claims } = decoded(vector)
    assert.notEqual(claims.route !== undefined, isRoutePath(vector.request.url, vectors.audience), vector.name)
    // Every other check passes: with the claim made consistent, only M14 stood in the way.
    const verdict = verifyCall({ ...vector.request, body: bodyOf(vector) }, contextOf(vector))
    assert.equal(verdict.reason, 'route claim and path')
  }
  assert.equal(isRoutePath(`${vectors.audience}/routes`, vectors.audience), true)
  assert.equal(isRoutePath(`${vectors.audience}/routes?x=1`, vectors.audience), true)
  assert.equal(isRoutePath(`${vectors.audience}/routes/a/b?x=/routes`, vectors.audience), true)
  assert.equal(isRoutePath(`${vectors.audience}/routesx`, vectors.audience), false)
  assert.equal(isRoutePath(`${vectors.audience}/lifecycle?next=${vectors.audience}/routes/x`, vectors.audience), false)
})

test('a public route call names the client and no caller, a required one the caller and no client (kn-dev spec p4/06 C14)', () => {
  const claimsOf = (name) => decoded(vectors.vectors.find((v) => v.name === name)).claims
  const open = claimsOf('route-public-with-raw-body')
  assert.equal(typeof open.route.client, 'string')
  assert.equal(open.caller, undefined)
  const signedIn = claimsOf('route-required-with-caller')
  assert.equal(signedIn.route.client, undefined)
  assert.deepEqual(Object.keys(signedIn.caller).sort(), ['sub', 'user_type'])
  const socket = claimsOf('route-socket-handshake-without-token')
  assert.equal(socket.ath, undefined)
  assert.equal(socket.body_sha256, '47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU')
  // The public vector's body is not valid UTF-8: it is hashed and sent as bytes, never as text.
  const body = bodyOf(vectors.vectors.find((v) => v.name === 'route-public-with-raw-body'))
  assert.notEqual(Buffer.from(body.toString('utf8'), 'utf8').equals(body), true)
})

test('a valid vector carries the contract\'s header and claims', () => {
  for (const vector of vectors.vectors.filter((v) => v.expect.ok)) {
    const { header, claims } = decoded(vector)
    assert.equal(header.typ.toLowerCase(), CALL_TYP)
    const strict = { header: { alg: header.alg, kid: header.kid, typ: CALL_TYP }, claims }
    assert.equal(assertion(strict), true, `${vector.name}: ${JSON.stringify(assertion.errors)}`)
    assert.equal(claims.body_sha256, sha256(bodyOf(vector)))
  }
})

test('the empty body hashes as the empty string (C10)', () => {
  const vector = vectors.vectors.find((v) => v.name === 'get-without-body-with-query')
  assert.equal(decoded(vector).claims.body_sha256, '47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU')
  for (const claim of ['hct', 'idk', 'ath']) assert.equal(Object.hasOwn(decoded(vector).claims, claim), false, claim)
})

test('alg none and HS256 fail before the key is looked up (M2)', () => {
  for (const name of ['alg-none', 'alg-hs256']) {
    const vector = vectors.vectors.find((v) => v.name === name)
    assert.equal(vectors.jwks.keys.some((key) => key.kid === decoded(vector).header.kid), false)
    assert.equal(vector.expect.check, 'M2')
  }
})

test('base URLs normalize as C9 says, and the audience is in that form', () => {
  for (const { input, normalized } of vectors.normalization) assert.equal(normalizeBaseUrl(input), normalized, input)
  assert.equal(normalizeBaseUrl(vectors.audience), vectors.audience)
})

test('a path with a dot segment or an encoded slash is refused (C9)', () => {
  for (const { path, escapes } of vectors.pathEscapes) assert.equal(pathEscapes(path), escapes, path)
})
