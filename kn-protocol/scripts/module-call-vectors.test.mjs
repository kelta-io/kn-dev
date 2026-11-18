// kn-dev spec p4/02 C7–C13, M1–M12, kn-dev spec p4/06 C14, C15 (M14, the `route` claim), and kn-dev
// spec p4/07 C7, C15 (native bases, the platform-scope credential test, the `port` caller): the
// module-call vectors verify as they say, with the
// reference verifier of scripts/module-call.mjs; their key, JWKS, normalization and path cases are
// consistent; and every valid vector's assertion is the contract's header and claims.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

import { CALL_TYP, isInstallId, isNativeBase, isRoutePath, normalizeBaseUrl, pathEscapes, readVectors, sha256, thumbprint, verifyCall } from './module-call.mjs'

const vectors = readVectors()
const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
const read = (path) => JSON.parse(readFileSync(path, 'utf8'))
ajv.addSchema(read('schemas/modules/module-jwks.v1.schema.json'))
const assertion = ajv.compile(read('schemas/modules/module-call-assertion.v1.schema.json'))
const jwks = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/modules/module-jwks.v1.schema.json')

const bodyOf = (vector) => Buffer.from(vector.request.body, 'base64')
const audienceOf = (vector) => vector.audience ?? vectors.audience
const contextOf = (vector) => ({
  issuer: vectors.issuer,
  audience: audienceOf(vector),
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

test('every check M1 to M14 has a failing vector', () => {
  const checks = new Set(vectors.vectors.filter((v) => !v.expect.ok).map((v) => v.expect.check))
  for (const n of [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]) assert.equal(checks.has(`M${n}`), true, `M${n}`)
})

test('a native call is signed for its native base, without a token, and the two audiences never cross (kn-dev spec p4/07 C15)', () => {
  const { base, address } = vectors.native
  assert.equal(base, 'kn-native://kn-notify')
  assert.equal(isNativeBase(base), true)
  assert.equal(isNativeBase(vectors.audience), false)
  const native = vectors.vectors.filter((v) => isNativeBase(audienceOf(v)))
  assert.ok(native.length >= 8)
  for (const vector of native.filter((v) => v.request.url.startsWith(base))) {
    assert.equal(vector.receivedUrl, `${address}${vector.request.url.slice(base.length)}`, vector.name)
  }
  const hasToken = (vector) => Object.keys(vector.request.headers).some((h) => h.toLowerCase() === 'kn-access-token')
  for (const vector of native.filter((v) => v.expect.ok && decoded(v).claims.sub === 'kn-notify')) {
    const { claims } = decoded(vector)
    assert.equal(claims.aud, base, vector.name)
    assert.ok(claims.htu.startsWith(`${base}/`), vector.name)
    assert.equal(claims.ath, undefined, vector.name)
    assert.equal(hasToken(vector), false, vector.name)
  }
  // Kn-dev spec p5/14 C2, C3: an installed native call's `sub` is the install id, with the token
  // bound by `ath` and the tenant claims; the two kinds each fail the other's check (M10).
  const installed = native.filter((v) => v.expect.ok && decoded(v).claims.sub !== 'kn-notify')
  assert.deepEqual(installed.map((v) => v.name), ['native-installed-route-call'])
  for (const vector of installed) {
    const { claims } = decoded(vector)
    assert.equal(isInstallId(claims.sub), true, vector.name)
    assert.equal(claims.aud, base, vector.name)
    assert.equal(hasToken(vector), true, vector.name)
    assert.equal(claims.ath, sha256(Buffer.from(vector.request.headers['kn-access-token'], 'utf8')), vector.name)
    assert.equal(typeof claims.tenant_id, 'string', vector.name)
    assert.equal(typeof claims.route, 'object', vector.name)
  }
  for (const name of ['native-installed-call-without-a-token', 'native-module-sub-with-ath', 'native-with-an-access-token']) {
    const vector = vectors.vectors.find((v) => v.name === name)
    assert.equal(vector.expect.check, 'M10', name)
  }
  assert.equal(isInstallId(decoded(vectors.vectors.find((v) => v.name === 'native-installed-call-without-a-token')).claims.sub), true)
  assert.equal(decoded(vectors.vectors.find((v) => v.name === 'native-module-sub-with-ath')).claims.sub, 'kn-notify')
  const crossing = (name) => vectors.vectors.find((v) => v.name === name)
  const nativeAtHttp = crossing('native-assertion-at-an-http-module')
  assert.equal(decoded(nativeAtHttp).claims.aud, base)
  assert.equal(audienceOf(nativeAtHttp), vectors.audience)
  const httpAtNative = crossing('http-assertion-at-a-native-module')
  assert.equal(decoded(httpAtNative).claims.aud, vectors.audience)
  assert.equal(audienceOf(httpAtNative), base)
  for (const vector of [nativeAtHttp, httpAtNative]) assert.equal(vector.expect.check, 'M6')
})

test('the platform scope is taken only on a native credential test, without a tenant (kn-dev spec p4/07 C15)', () => {
  const claimsOrNull = (v) => {
    try {
      return decoded(v).claims
    } catch {
      return null
    }
  }
  const scoped = vectors.vectors.filter((v) => claimsOrNull(v)?.scope !== undefined)
  const accepted = scoped.filter((v) => v.expect.ok)
  assert.deepEqual(accepted.map((v) => v.name), ['native-platform-credential-test'])
  const [test] = accepted
  const { claims } = decoded(test)
  assert.equal(claims.scope, 'platform')
  assert.equal(Object.hasOwn(claims, 'tenant_id') || Object.hasOwn(claims, 'tenant_slug'), false)
  assert.equal(test.request.method, 'POST')
  assert.match(test.request.url, /^kn-native:\/\/kn-notify\/credential-tests\/smtp-login$/)
  for (const vector of scoped.filter((v) => !v.expect.ok)) assert.equal(vector.expect.check, 'M13', vector.name)
  assert.ok(scoped.some((v) => !isNativeBase(audienceOf(v))), 'an http module refuses scope too')
  assert.ok(scoped.some((v) => !v.request.url.includes('/credential-tests/')), 'scope on another path is refused')
  // Every caller user type of a port call: an install's principal and a system module.
  const types = vectors.vectors.filter((v) => v.expect.ok).map((v) => decoded(v).claims.caller).filter(Boolean)
  assert.ok(types.some((c) => c.user_type === 'SYSTEM' && c.source === 'port' && c.sub === 'kn-identity'))
  assert.ok(types.some((c) => c.user_type === 'SERVICE' && c.source === 'port'))
})

test('the route claim is on a call at or below {base path}/routes and on no other (M14, kn-dev spec p4/06 C15)', () => {
  for (const vector of vectors.vectors.filter((v) => v.expect.ok)) {
    const { claims } = decoded(vector)
    assert.equal(claims.route !== undefined, isRoutePath(vector.request.url, audienceOf(vector)), vector.name)
  }
  for (const vector of vectors.vectors.filter((v) => v.expect.check === 'M14')) {
    const { claims } = decoded(vector)
    assert.notEqual(claims.route !== undefined, isRoutePath(vector.request.url, audienceOf(vector)), vector.name)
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

test('route.deadline is an absolute instant in epoch milliseconds (kn-dev spec p5/14 C18)', () => {
  const vector = vectors.vectors.find((v) => v.name === 'route-with-deadline')
  const { claims } = decoded(vector)
  assert.equal(vector.expect.ok, true)
  assert.equal(Number.isInteger(claims.route.deadline), true)
  assert.ok(claims.route.deadline > claims.iat * 1000, 'after the call starts, in milliseconds')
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
