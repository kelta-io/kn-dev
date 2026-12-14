// The module-call assertion (kn-dev spec p4/02 C7–C10) and the reference verifier of the checks a
// module makes, M1–M12 and M14, in order (module/openapi.yaml → Authenticating the platform). M13
// is the module's own data; the vectors cover only its structural part (kn-dev spec p4/07 C15: the
// native base's `sub`, and the tenant claims or the platform-scope credential test), checked last. M14 (kn-dev spec p4/06 C15) binds the `route`
// claim to the path: present exactly on a call at or below `{base path}/routes`. schemas/modules/module-call-vectors.json is built
// with `sign` and checked with `verifyCall` (scripts/module-call-vectors.test.mjs):
//
//   node scripts/module-call.mjs --write         # adds the vectors the file lacks
//   node scripts/module-call.mjs --write --all   # signs every vector again
//
// An ECDSA signature is random, so `--write` keeps each committed vector as it is, by name, and
// signs only the new ones; a vector whose definition changed needs `--all`.
//
// The vector key is test-only: it signs nothing outside the vectors.

import { createHash, createPrivateKey, createPublicKey, sign as signBytes, timingSafeEqual, verify as verifyBytes } from 'node:crypto'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

export const CALL_TYP = 'kn-module-call+jwt'
export const MAX_LIFETIME_SECONDS = 60
export const MAX_SKEW_SECONDS = 30
export const MAX_ASSERTION_BYTES = 8 * 1024
export const PROTOCOL_VERSION = 2

const b64url = (bytes) => Buffer.from(bytes).toString('base64url')

/** base64url (unpadded) SHA-256 of `bytes` (C8 `body_sha256`, `ath`). */
export function sha256(bytes) {
  return b64url(createHash('sha256').update(bytes).digest())
}

/** The RFC 7638 thumbprint of a P-256 public JWK. */
export function thumbprint(jwk) {
  return sha256(Buffer.from(JSON.stringify({ crv: jwk.crv, kty: jwk.kty, x: jwk.x, y: jwk.y }), 'utf8'))
}

/**
 * C9: the base URL as slice p4/01 stores it, or null when it cannot be one. WHATWG URL
 * serialization (scheme and host lower case, IDNA A-labels, the default port dropped, existing
 * percent-encoding kept), `https` only, no userinfo, query or fragment, then no trailing `/`.
 */
export function normalizeBaseUrl(input) {
  let url
  try {
    url = new URL(input)
  } catch {
    return null
  }
  if (url.protocol !== 'https:' || url.username !== '' || url.password !== '' || url.search !== '' || url.hash !== '') return null
  if (input.includes('?') || input.includes('#')) return null
  const serialized = url.href
  return serialized.endsWith('/') ? serialized.slice(0, -1) : serialized
}

/** C9: a path below the base URL that could leave it (`.`/`..` segments, `%2F`, `%5C`). */
export function pathEscapes(path) {
  if (/%2f|%5c/i.test(path)) return true
  return path.split('/').some((segment) => segment === '.' || segment === '..' || /^%2e(%2e)?$/i.test(segment) || /^\.%2e$|^%2e\.$/i.test(segment))
}

/** Signs `claims` with `privateJwk` as a module-call assertion; `header` overrides the header. */
export function sign(privateJwk, claims, header = {}) {
  const key = createPrivateKey({ key: privateJwk, format: 'jwk' })
  const fullHeader = { alg: 'ES256', kid: thumbprint(privateJwk), typ: CALL_TYP, ...header }
  for (const [name, value] of Object.entries(fullHeader)) if (value === undefined) delete fullHeader[name]
  const input = `${b64url(JSON.stringify(fullHeader))}.${b64url(JSON.stringify(claims))}`
  const signature = signBytes('sha256', Buffer.from(input, 'ascii'), { key, dsaEncoding: 'ieee-p1363' })
  return `${input}.${b64url(signature)}`
}

function decode(token) {
  const parts = token.split('.')
  if (parts.length !== 3 || parts.some((part) => !/^[A-Za-z0-9_-]*$/.test(part))) return null
  try {
    const header = JSON.parse(Buffer.from(parts[0], 'base64url').toString('utf8'))
    const claims = JSON.parse(Buffer.from(parts[1], 'base64url').toString('utf8'))
    if (!header || typeof header !== 'object' || Array.isArray(header)) return null
    if (!claims || typeof claims !== 'object' || Array.isArray(claims)) return null
    return { header, claims, input: `${parts[0]}.${parts[1]}`, signature: Buffer.from(parts[2], 'base64url') }
  } catch {
    return null
  }
}

function sameText(expected, claimed) {
  const a = Buffer.from(expected, 'utf8')
  const b = Buffer.from(typeof claimed === 'string' ? claimed : '', 'utf8')
  return a.length === b.length && timingSafeEqual(a, b)
}

const usable = (jwk) =>
  jwk.kty === 'EC' && jwk.crv === 'P-256' && (jwk.use === undefined || jwk.use === 'sig') && (jwk.alg === undefined || jwk.alg === 'ES256')

const header = (request, name) => {
  const found = Object.entries(request.headers ?? {}).find(([key]) => key.toLowerCase() === name)
  return found === undefined ? undefined : found[1]
}

const BOUND = [
  ['hct', 'content-type', (value) => value],
  ['idk', 'idempotency-key', (value) => value],
  ['ath', 'kn-access-token', (value) => sha256(Buffer.from(value, 'utf8'))],
  // Kn-dev spec p5/01 C25, C27: the install's principal token on an acting `principal` route.
  ['pth', 'kn-principal-token', (value) => sha256(Buffer.from(value, 'utf8'))],
]

/**
 * M1–M12 and M14 on one request, in order. `request` is `{method, url, headers, body}` (`url` the full
 * request URL as received, `body` a Buffer); `context` is `{issuer, audience, keys, now, skew,
 * seen}`. Answers `{ok: true}` or `{ok: false, check, reason}`.
 */
export function verifyCall(request, context) {
  const fail = (check, reason) => ({ ok: false, check, reason })
  const skew = context.skew ?? MAX_SKEW_SECONDS
  const authorization = header(request, 'authorization')
  const match = typeof authorization === 'string' ? /^Bearer ([^\s]+)$/.exec(authorization) : null
  if (match === null) return fail('M1', 'no Bearer credential')
  const token = match[1]
  if (Buffer.byteLength(token, 'utf8') > MAX_ASSERTION_BYTES) return fail('M1', 'over 8 KiB')
  const decoded = decode(token)
  if (decoded === null) return fail('M1', 'not a compact JWS')
  const { header: jose, claims } = decoded
  if (typeof jose.typ !== 'string' || jose.typ.toLowerCase() !== CALL_TYP) return fail('M2', 'typ')
  if (jose.alg !== 'ES256') return fail('M2', 'alg')
  if (jose.crit !== undefined) return fail('M2', 'crit')
  if (typeof jose.kid !== 'string' || jose.kid === '') return fail('M2', 'kid missing')
  const jwk = context.keys.filter(usable).find((key) => key.kid === jose.kid)
  if (jwk === undefined) return fail('M3', 'unknown kid')
  const key = createPublicKey({ key: { kty: jwk.kty, crv: jwk.crv, x: jwk.x, y: jwk.y }, format: 'jwk' })
  if (decoded.signature.length !== 64) return fail('M4', 'signature length')
  if (!verifyBytes('sha256', Buffer.from(decoded.input, 'ascii'), { key, dsaEncoding: 'ieee-p1363' }, decoded.signature)) return fail('M4', 'signature')
  if (claims.iss !== context.issuer) return fail('M5', 'iss')
  if (claims.aud !== context.audience) return fail('M6', 'aud')
  if (!Number.isInteger(claims.iat) || !Number.isInteger(claims.exp)) return fail('M7', 'iat or exp')
  if (claims.iat > context.now + skew) return fail('M7', 'iat in the future')
  if (claims.exp <= context.now - skew) return fail('M7', 'expired')
  if (claims.exp - claims.iat > MAX_LIFETIME_SECONDS) return fail('M7', 'lifetime')
  if (claims.htm !== request.method.toUpperCase()) return fail('M8', 'htm')
  if (claims.htu !== request.url) return fail('M9', 'htu')
  if (!sameText(sha256(request.body), claims.body_sha256)) return fail('M10', 'body_sha256')
  for (const [claim, name, expected] of BOUND) {
    const value = header(request, name)
    if (value === undefined) {
      if (claims[claim] !== undefined) return fail('M10', `${claim} without ${name}`)
    } else if (!sameText(expected(value), claims[claim])) {
      return fail('M10', `${claim}`)
    }
  }
  // Kn-dev spec p5/01 C27: `pth` only on a route call whose `route` claim carries `actsFor`.
  if (claims.pth !== undefined && claims.route?.actsFor !== 'caller') return fail('M10', 'pth off an acting route call')
  // The two tokens are never the same token (§9 review finding 10).
  if (claims.pth !== undefined && claims.pth === claims.ath) return fail('M10', 'pth equals ath')
  // Kn-dev spec p4/07 C15: a native module's own call (`sub` its module id) carries no
  // `Kn-Access-Token`, so no `ath`. Kn-dev spec p5/14 C3: an installed native call (`sub` an
  // install id) carries both, and the loop above bound them.
  if (isNativeBase(context.audience)) {
    const token = header(request, 'kn-access-token') !== undefined || claims.ath !== undefined
    if (isInstalledNativeCall(claims, context.audience)) {
      if (header(request, 'kn-access-token') === undefined || claims.ath === undefined) return fail('M10', 'installed native call without a token')
    } else if (token) return fail('M10', 'access token on a native call')
  }
  if (claims.kpv !== PROTOCOL_VERSION) return fail('M11', 'kpv')
  if (typeof claims.jti !== 'string' || claims.jti === '') return fail('M12', 'jti missing')
  if (context.seen?.has(claims.jti)) return fail('M12', 'jti replayed')
  context.seen?.add(claims.jti)
  if (isRoutePath(request.url, context.audience) !== (claims.route !== undefined)) return fail('M14', 'route claim and path')
  const scope = scopeProblem(request, claims, context.audience)
  if (scope !== null) return fail('M13', scope)
  return { ok: true }
}

/** Kn-dev spec p4/07 C15: the native base of a native module, `kn-native://<module id>`. */
export const NATIVE_SCHEME = 'kn-native://'
export const isNativeBase = (base) => typeof base === 'string' && base.startsWith(NATIVE_SCHEME)
export const nativeBase = (moduleId) => `${NATIVE_SCHEME}${moduleId}`

/** A UUID in its canonical lower-case form: an install id. */
export const isInstallId = (value) => typeof value === 'string' && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value)

/**
 * Kn-dev spec p5/14 C2, C3: on a native base, a call whose `sub` is an install id (not the
 * module's id) is an installed call, which carries `Kn-Access-Token` and `ath` like an `http`
 * install's.
 */
export const isInstalledNativeCall = (claims, base) => isNativeBase(base) && claims.sub !== base.slice(NATIVE_SCHEME.length) && isInstallId(claims.sub)

/** C15: the path, below the native address, of the one platform-scope call: `POST /credential-tests/{type}`. */
export const isCredentialTestPath = (url, base) => /^\/credential-tests\/[a-z][a-z0-9-]{0,99}$/.test(url.split('?')[0].slice(base.length)) && url.startsWith(`${base}/`)

/**
 * The part of M13 a library checks before the module reads its own data (kn-dev spec p4/07 C15,
 * C18): on a native base, `sub` is the module's id or, on an installed call (kn-dev spec p5/14 C2), an
 * install id; a call carries `tenant_id` and `tenant_slug`,
 * except the platform-scope credential test, which carries `scope: "platform"` and neither, and is
 * accepted only as `POST {base}/credential-tests/{type}` of a native module. Null when it holds.
 */
export function scopeProblem(request, claims, base) {
  const native = isNativeBase(base)
  const installed = isInstalledNativeCall(claims, base)
  if (native && claims.sub !== base.slice(NATIVE_SCHEME.length) && !installed) return 'sub is neither the native module nor an install'
  if (installed && claims.scope !== undefined) return 'platform scope on an installed call'
  if (claims.scope === undefined) {
    if (claims.tenant_id === undefined || claims.tenant_slug === undefined) return 'tenant claims missing'
    return null
  }
  if (claims.scope !== 'platform') return 'scope'
  if (!native) return 'platform scope on an http module'
  if (claims.tenant_id !== undefined || claims.tenant_slug !== undefined) return 'platform scope with tenant claims'
  if (request.method.toUpperCase() !== 'POST' || !isCredentialTestPath(request.url, base)) return 'platform scope outside a credential test'
  return null
}

/** M14: `url`'s path is `{base path}/routes` or below it (`base` the module's own base URL). */
export function isRoutePath(url, base) {
  const path = url.split('?')[0]
  return path === `${base}/routes` || path.startsWith(`${base}/routes/`)
}

// ---------------------------------------------------------------------------------------------
// The vectors.

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const VECTORS_FILE = join(root, 'schemas/modules/module-call-vectors.json')

/** The fixed test-only key (P-256). Never used outside the vectors. */
export const TEST_KEY = {
  kty: 'EC',
  crv: 'P-256',
  x: 'xJGlFhjZOaaAg21H7FlL003hbMehVnjWd1fSbtfMHko',
  y: 'xQDIMl7xcRmiIjUr4IL9898xjVt9-fYozsVDek_a-As',
  d: 'rM-1nMnJrhmcBw3KJ1UOLqB4Zoq7E2o4TLjGnArJjiQ',
}

const ISSUER = 'https://platform.example.com/api/modules'
const BASE = 'https://modules.example.com/example/api'
const NOW = 1762851600
const TENANT = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0701'
const INSTALL = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0806'
const TOKEN = 'eyJ0eXAiOiJhdCtqd3QiLCJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ4In0.c2lnbmF0dXJl'
const NATIVE_ID = 'kn-notify'
const NATIVE_BASE = `kn-native://${NATIVE_ID}`
const NATIVE_ADDRESS = 'http://127.0.0.1:41873/modules/kn-notify'

function publicJwk(jwk) {
  return { kty: jwk.kty, crv: jwk.crv, x: jwk.x, y: jwk.y, kid: thumbprint(jwk), use: 'sig', alg: 'ES256' }
}

function claimsFor(request, overrides = {}) {
  const claims = {
    iss: ISSUER,
    aud: BASE,
    sub: INSTALL,
    tenant_id: TENANT,
    tenant_slug: 'acme',
    kpv: PROTOCOL_VERSION,
    htm: request.method,
    htu: request.url,
    body_sha256: sha256(Buffer.from(request.body, 'base64')),
    iat: NOW,
    exp: NOW + 30,
    jti: overrides.jti ?? '5b0c1e8a-3d2f-4a6b-9c7e-1f2a3b4c5d6e',
  }
  const contentType = header(request, 'content-type')
  const idempotencyKey = header(request, 'idempotency-key')
  const token = header(request, 'kn-access-token')
  const principalToken = header(request, 'kn-principal-token')
  if (contentType !== undefined) claims.hct = contentType
  if (idempotencyKey !== undefined) claims.idk = idempotencyKey
  if (token !== undefined) claims.ath = sha256(Buffer.from(token, 'utf8'))
  if (principalToken !== undefined) claims.pth = sha256(Buffer.from(principalToken, 'utf8'))
  for (const [name, value] of Object.entries(overrides)) {
    if (value === undefined) delete claims[name]
    else claims[name] = value
  }
  return claims
}

/** Builds every vector. A vector's request carries its signed assertion in `Authorization`. */
export function buildVectors() {
  const post = {
    method: 'POST',
    url: `${BASE}/lifecycle/installed`,
    headers: { 'content-type': 'application/json', 'idempotency-key': '019a7a10-0000-7000-8000-0000000005a1', 'kn-access-token': TOKEN },
    body: Buffer.from('{"installId":"019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0806"}').toString('base64'),
  }
  const get = { method: 'GET', url: `${BASE}/health?b=2&a=1&c=%2Fx`, headers: {}, body: '' }
  const vectors = []
  const add = (name, request, { claims = {}, header: jose = {}, authorization, mutate, seen, expect, description }) => {
    const token = sign(TEST_KEY, claimsFor(request, claims), jose)
    const signed = { ...request, headers: { ...request.headers, authorization: authorization ?? `Bearer ${token}` } }
    const final = mutate ? mutate(signed, token) : signed
    vectors.push({ name, description, request: final, now: NOW, seen: seen ?? [], expect })
  }
  // Kn-dev spec p4/07 C15: a native call. `request.url` is the native base followed by the path
  // below the native address and the query (what `htu` binds); `receivedUrl` is the URL the module's
  // listener saw, at its native address.
  const addNative = (name, request, { claims = {}, header: jose = {}, mutate, audience = NATIVE_BASE, expect, description }) => {
    const signedClaims = claimsFor(request, { aud: NATIVE_BASE, sub: NATIVE_ID, ...claims })
    const token = sign(TEST_KEY, signedClaims, jose)
    const signed = { ...request, headers: { ...request.headers, authorization: `Bearer ${token}` } }
    const final = mutate ? mutate(signed, token) : signed
    vectors.push({ name, description, audience, receivedUrl: `${NATIVE_ADDRESS}${final.url.slice(NATIVE_BASE.length)}`, request: final, now: NOW, seen: [], expect })
  }
  add('post-with-body-and-bound-headers', post, { expect: { ok: true }, description: 'A notice with a body, Content-Type, Idempotency-Key and Kn-Access-Token: every bound header present.' })
  add('get-without-body-with-query', get, { expect: { ok: true }, description: 'No body (the hash of the empty string), no bound header, and a query kept in its order and encoding.' })
  add('typ-case-insensitive', post, { header: { typ: 'KN-Module-Call+JWT' }, expect: { ok: true }, description: '`typ` is compared case-insensitively (M2).' })
  add('jku-and-x5u-ignored', post, { header: { jku: 'https://attacker.example/jwks.json', x5u: 'https://attacker.example/cert.pem' }, expect: { ok: true }, description: '`jku`, `jwk`, `x5u` and `x5c` are ignored: the key comes only from the configured issuer (M2, M3).' })
  add('no-authorization', post, { authorization: '', mutate: (r) => ({ ...r, headers: Object.fromEntries(Object.entries(r.headers).filter(([k]) => k !== 'authorization')) }), expect: { ok: false, check: 'M1' }, description: 'No credential.' })
  add('not-bearer', post, { mutate: (r, t) => ({ ...r, headers: { ...r.headers, authorization: `Basic ${t}` } }), expect: { ok: false, check: 'M1' } })
  add('not-a-compact-jws', post, { mutate: (r, t) => ({ ...r, headers: { ...r.headers, authorization: `Bearer ${t.split('.').slice(0, 2).join('.')}` } }), expect: { ok: false, check: 'M1' } })
  add('over-8-kib', post, { claims: { pad: 'x'.repeat(8200) }, expect: { ok: false, check: 'M1' }, description: 'An assertion over 8 KiB fails before it is parsed.' })
  add('typ-jwt', post, { header: { typ: 'JWT' }, expect: { ok: false, check: 'M2' } })
  add('typ-missing', post, { header: { typ: undefined }, expect: { ok: false, check: 'M2' } })
  add('alg-none', post, { header: { alg: 'none', kid: 'unknown-kid-never-looked-up' }, expect: { ok: false, check: 'M2' }, description: '`alg` other than ES256 fails before a key is looked up: the unknown `kid` is never reached.' })
  add('alg-hs256', post, { header: { alg: 'HS256', kid: 'unknown-kid-never-looked-up' }, expect: { ok: false, check: 'M2' } })
  add('crit', post, { header: { crit: ['exp'] }, expect: { ok: false, check: 'M2' } })
  add('kid-missing', post, { header: { kid: undefined }, expect: { ok: false, check: 'M2' } })
  add('kid-unknown', post, { header: { kid: 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA' }, expect: { ok: false, check: 'M3' }, description: 'An unknown `kid` starts one refetch of the issuer JWKS; still unknown, the call is refused (`503` while the last fetch failed).' })
  add('signature-tampered', post, {
    mutate: (r, t) => {
      const [h, , s] = t.split('.')
      const claims = { ...claimsFor(post), sub: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0999' }
      return { ...r, headers: { ...r.headers, authorization: `Bearer ${h}.${b64url(JSON.stringify(claims))}.${s}` } }
    },
    expect: { ok: false, check: 'M4' },
    description: 'The payload changed after signing.',
  })
  add('iss-other', post, { claims: { iss: 'https://other.example.com/api/modules' }, expect: { ok: false, check: 'M5' } })
  add('aud-other', post, { claims: { aud: 'https://modules.example.com/other' }, expect: { ok: false, check: 'M6' } })
  add('aud-not-normalized', post, { claims: { aud: 'https://Modules.Example.com:443/example/api/' }, expect: { ok: false, check: 'M6' }, description: '`aud` is compared byte for byte with the normalized base URL: the platform always sends the normalized form.' })
  add('expired', post, { claims: { iat: NOW - 100, exp: NOW - 31 }, expect: { ok: false, check: 'M7' }, description: '`exp` before now minus the 30 s skew.' })
  add('expired-within-skew', post, { claims: { iat: NOW - 60, exp: NOW - 29 }, expect: { ok: true }, description: '`exp` inside the skew still verifies.' })
  add('iat-in-the-future', post, { claims: { iat: NOW + 31, exp: NOW + 61 }, expect: { ok: false, check: 'M7' } })
  add('lifetime-over-60', post, { claims: { exp: NOW + 61 }, expect: { ok: false, check: 'M7' } })
  add('htm-other', post, { mutate: (r) => ({ ...r, method: 'PUT' }), expect: { ok: false, check: 'M8' } })
  add('htu-other-path', post, { mutate: (r) => ({ ...r, url: `${BASE}/lifecycle/enabled` }), expect: { ok: false, check: 'M9' } })
  add('htu-query-reordered', get, { mutate: (r) => ({ ...r, url: `${BASE}/health?a=1&b=2&c=%2Fx` }), expect: { ok: false, check: 'M9' }, description: 'The query is compared as written on the request line: reordering it fails.' })
  add('htu-query-reencoded', get, { mutate: (r) => ({ ...r, url: `${BASE}/health?b=2&a=1&c=/x` }), expect: { ok: false, check: 'M9' } })
  add('body-tampered', post, { mutate: (r) => ({ ...r, body: Buffer.concat([Buffer.from(r.body, 'base64'), Buffer.from(' ')]).toString('base64') }), expect: { ok: false, check: 'M10' } })
  add('content-type-changed', post, { mutate: (r) => ({ ...r, headers: { ...r.headers, 'content-type': 'text/plain' } }), expect: { ok: false, check: 'M10' } })
  add('idempotency-key-changed', post, { mutate: (r) => ({ ...r, headers: { ...r.headers, 'idempotency-key': '019a7a10-0000-7000-8000-0000000005a2' } }), expect: { ok: false, check: 'M10' } })
  add('idempotency-key-added', get, { mutate: (r) => ({ ...r, headers: { ...r.headers, 'idempotency-key': 'k' } }), expect: { ok: false, check: 'M10' }, description: 'A bound header the assertion does not name.' })
  add('idempotency-key-removed', post, { mutate: (r) => ({ ...r, headers: Object.fromEntries(Object.entries(r.headers).filter(([k]) => k !== 'idempotency-key')) }), expect: { ok: false, check: 'M10' }, description: 'A bound claim whose header is missing.' })
  add('token-changed', post, { mutate: (r) => ({ ...r, headers: { ...r.headers, 'kn-access-token': 'a.b.c' } }), expect: { ok: false, check: 'M10' } })
  add('kpv-1', post, { claims: { kpv: 1 }, expect: { ok: false, check: 'M11' } })
  const route = { key: 'stripe-webhook', url: 'https://platform.example.com/acme/modules/example/webhooks/stripe?x=1' }
  const publicRoute = {
    method: 'POST',
    url: `${BASE}/routes/webhooks/stripe?x=1`,
    headers: { 'content-type': 'application/json; charset=utf-8', 'kn-access-token': TOKEN, 'stripe-signature': 't=1762851600,v1=5257a869e7ecebeda32affa62cdca3fa51cad7e77a0e56ff536d0ce8e108d8bd' },
    body: Buffer.from([0x7b, 0x22, 0x69, 0x64, 0x22, 0x3a, 0x22, 0x65, 0x76, 0x74, 0x5f, 0x31, 0x22, 0x2c, 0x22, 0x62, 0x22, 0x3a, 0x22, 0xff, 0xfe, 0x00, 0x22, 0x7d]).toString('base64'),
  }
  const requiredRoute = { method: 'GET', url: `${BASE}/routes/plans?page%5Bsize%5D=2`, headers: { accept: 'application/json', 'kn-access-token': TOKEN }, body: '' }
  const rootRoute = { method: 'GET', url: `${BASE}/routes`, headers: { 'kn-access-token': TOKEN }, body: '' }
  const socket = { method: 'GET', url: `${BASE}/routes/live`, headers: { 'sec-websocket-protocol': 'chat.v1' }, body: '' }
  const user = { sub: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0a01', user_type: 'INTERNAL' }
  const m14 = 'c1d2e3f4-0000-4000-8000-0000000014'
  add('route-public-with-raw-body', publicRoute, {
    claims: { jti: `${m14}01`, route: { ...route, client: '203.0.113.7' } },
    expect: { ok: true },
    description: 'A `public` route call (kn-dev spec p4/06 C14): the body is the caller\'s bytes as received (not UTF-8 here), `route` carries the public URL and the client address, and there is no `caller`.',
  })
  add('route-required-with-caller', requiredRoute, {
    claims: { jti: `${m14}02`, route: { key: 'plans', url: 'https://platform.example.com/acme/modules/example/plans?page%5Bsize%5D=2' }, caller: user },
    expect: { ok: true },
    description: 'A `required` route call: `caller` names the signed-in user, `route` has no `client`, and the query is the caller\'s, byte for byte.',
  })
  add('route-at-the-prefix', rootRoute, {
    claims: { jti: `${m14}03`, route: { key: 'root', url: 'https://platform.example.com/acme/modules/example' }, caller: user },
    expect: { ok: true },
    description: 'The route whose path is `/`: the call\'s path is `{base path}/routes` itself.',
  })
  add('route-socket-handshake-without-token', socket, {
    claims: { jti: `${m14}04`, route: { key: 'live', url: 'https://platform.example.com/acme/modules/example/live' }, caller: user },
    expect: { ok: true },
    description: 'A `ws` route\'s handshake (C19): a `GET` with the empty body\'s hash and no `Kn-Access-Token`, so no `ath`.',
  })
  add('route-required-with-ui-base', { method: 'POST', url: `${BASE}/routes/checkout-sessions`, headers: { 'content-type': 'application/vnd.api+json', 'idempotency-key': '019a7a10-0000-7000-8000-0000000012a1', 'kn-access-token': TOKEN }, body: Buffer.from('{"data":{"type":"checkout-sessions","attributes":{"plan":"019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0c01"}}}').toString('base64') }, {
    claims: { jti: `${m14}08`, route: { key: 'checkout-sessions', url: 'https://platform.example.com/acme/modules/example/checkout-sessions', ui: 'https://app.example.com/acme' }, caller: user },
    expect: { ok: true },
    description: 'A route call with `route.ui` (kn-dev spec p4/12 C33): the tenant\'s shell base, which a module joins its return paths to. A verifier accepts the claim with and without it.',
  })
  add('route-with-resolved-settings', { method: 'POST', url: `${BASE}/routes/portal-sessions`, headers: { 'content-type': 'application/vnd.api+json', 'idempotency-key': '019a7a10-0000-7000-8000-0000000012a2', 'kn-access-token': TOKEN }, body: Buffer.from('{"data":{"type":"portal-sessions"}}').toString('base64') }, {
    claims: { jti: `${m14}09`, route: { key: 'portal-sessions', url: 'https://platform.example.com/acme/modules/example/portal-sessions', ui: 'https://app.example.com/acme', settings: { portalReturnPath: '/m/example/account', webhookToleranceSeconds: 300 } }, caller: user },
    expect: { ok: true },
    description: 'A route call with `route.settings` (kn-dev spec p4/12 C8, C14): the install\'s resolved settings, signed, so the caller cannot choose them. A verifier accepts the claim with and without it.',
  })
  add('route-with-deadline', requiredRoute, {
    claims: { jti: `${m14}10`, route: { key: 'plans', url: 'https://platform.example.com/acme/modules/example/plans?page%5Bsize%5D=2', deadline: NOW * 1000 + 30000 }, caller: user },
    expect: { ok: true },
    description: 'A route call with `route.deadline` (kn-dev spec p5/14 C18): the absolute deadline in Unix epoch milliseconds, the call\'s start plus the route\'s `timeoutMs`. A module stops its work and its platform calls there. A verifier accepts the claim with and without it.',
  })
  add('route-required-with-binding', requiredRoute, {
    claims: { jti: `${m14}11`, route: { key: 'plans', url: 'https://platform.example.com/acme/modules/example/plans?page%5Bsize%5D=2' }, caller: { ...user, nid: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0b01', aid: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0b02' } },
    expect: { ok: true },
    description: 'A route call whose caller is bound in the org tree (kn-dev spec p9/06 R43): `caller.nid` and `caller.aid` name the node and assignment of the binding, information for the module (a `self` route scopes its own state by them).',
  })
  add('route-path-without-route-claim', requiredRoute, {
    claims: { jti: `${m14}05`, caller: user },
    expect: { ok: false, check: 'M14' },
    description: 'A call at or below `{base path}/routes` without a `route` claim (M14): every other check passes.',
  })
  add('route-claim-on-a-lifecycle-path', post, {
    claims: { jti: `${m14}06`, route },
    expect: { ok: false, check: 'M14' },
    description: 'A `route` claim on a call whose path is not at or below `{base path}/routes` (M14): a route call is never taken for a lifecycle notice or an action.',
  })
  add('route-claim-on-a-routes-lookalike-path', { ...get, url: `${BASE}/routesx/plans` }, {
    claims: { jti: `${m14}07`, route },
    expect: { ok: false, check: 'M14' },
    description: '`/routesx` is not below `/routes`: the prefix ends at a segment boundary.',
  })
  // Kn-dev spec p5/01 C25, C27: an acting route that declares `principal` carries the install's
  // principal token in `Kn-Principal-Token`, bound by `pth`, beside the delegated `Kn-Access-Token`.
  const PRINCIPAL_TOKEN = 'eyJ0eXAiOiJhdCtqd3QiLCJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJwcmluY2lwYWwifQ.c2lnbmF0dXJlLXA'
  const OTHER_PRINCIPAL_TOKEN = 'eyJ0eXAiOiJhdCtqd3QiLCJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJwcmluY2lwYWwiLCJqdGkiOiJvdGhlciJ9.c2lnbmF0dXJlLXE'
  const principalRoute = {
    method: 'POST',
    url: `${BASE}/routes/checkout`,
    headers: { 'content-type': 'application/vnd.api+json', 'kn-access-token': TOKEN, 'kn-principal-token': PRINCIPAL_TOKEN },
    body: Buffer.from('{"data":{"type":"checkout-sessions"}}').toString('base64'),
  }
  const actingClaim = { key: 'checkout', url: 'https://platform.example.com/acme/modules/example/checkout', actsFor: 'caller' }
  const p501 = 'f4a5b6c7-0000-4000-8000-0000000501'
  const withHeaders = (headers) => (r) => ({ ...r, headers: { ...headers, authorization: r.headers.authorization } })
  const { 'kn-principal-token': _dropped, ...withoutPrincipal } = principalRoute.headers
  add('route-acting-with-principal-token', principalRoute, {
    claims: { jti: `${p501}01`, route: actingClaim, caller: user },
    expect: { ok: true },
    description: 'An acting route that declares `principal` (kn-dev spec p5/01 C25): `Kn-Access-Token` is the caller\'s delegated token bound by `ath`, and `Kn-Principal-Token` the install\'s principal token bound by `pth`, on a route claim with `actsFor`.',
  })
  add('pth-mismatch', principalRoute, {
    claims: { jti: `${p501}02`, route: actingClaim, caller: user },
    mutate: withHeaders({ ...principalRoute.headers, 'kn-principal-token': `${PRINCIPAL_TOKEN}x` }),
    expect: { ok: false, check: 'M10' },
    description: '`Kn-Principal-Token` whose hash is not `pth` (kn-dev spec p5/01 C27).',
  })
  add('pth-another-calls-principal-token', principalRoute, {
    claims: { jti: `${p501}03`, route: actingClaim, caller: user },
    mutate: withHeaders({ ...principalRoute.headers, 'kn-principal-token': OTHER_PRINCIPAL_TOKEN }),
    expect: { ok: false, check: 'M10' },
    description: 'A principal token captured from another call, sent with this call\'s assertion: `pth` binds this call\'s token only (kn-dev spec p5/01 C27).',
  })
  add('pth-without-the-header', principalRoute, {
    claims: { jti: `${p501}04`, route: actingClaim, caller: user },
    mutate: withHeaders(withoutPrincipal),
    expect: { ok: false, check: 'M10' },
    description: '`pth` without `Kn-Principal-Token` (kn-dev spec p5/01 C27).',
  })
  add('principal-token-without-pth', principalRoute, {
    claims: { jti: `${p501}05`, route: actingClaim, caller: user, pth: undefined },
    expect: { ok: false, check: 'M10' },
    description: '`Kn-Principal-Token` without `pth` (kn-dev spec p5/01 C27).',
  })
  add('pth-without-acts-for', principalRoute, {
    claims: { jti: `${p501}06`, route: { key: 'checkout', url: actingClaim.url }, caller: user },
    expect: { ok: false, check: 'M10' },
    description: '`pth` on a route call whose `route` claim has no `actsFor`: a principal token rides only on an acting route (kn-dev spec p5/01 C27).',
  })
  add('principal-and-access-token-swapped', principalRoute, {
    claims: { jti: `${p501}08`, route: actingClaim, caller: user },
    mutate: withHeaders({ ...principalRoute.headers, 'kn-access-token': PRINCIPAL_TOKEN, 'kn-principal-token': TOKEN }),
    expect: { ok: false, check: 'M10' },
    description: 'The two headers swapped: each hash differs from its claim, so the module never takes the principal token for the delegated one (kn-dev spec p5/01 C27).',
  })
  add('same-token-in-both-headers', { ...principalRoute, headers: { ...principalRoute.headers, 'kn-principal-token': TOKEN } }, {
    claims: { jti: `${p501}09`, route: actingClaim, caller: user },
    expect: { ok: false, check: 'M10' },
    description: 'One token in both headers, each bound: `pth` equal to `ath` is refused, so the two tokens are always two (kn-dev spec p5/01 C27, §9 review finding 10).',
  })
  add('pth-on-a-lifecycle-path', { ...post, headers: { ...post.headers, 'kn-principal-token': PRINCIPAL_TOKEN } }, {
    claims: { jti: `${p501}07` },
    expect: { ok: false, check: 'M10' },
    description: '`pth` off a route path (a lifecycle notice, an action, a job, a delivery, a port call): never valid (kn-dev spec p5/01 C27).',
  })
  const nativePort = {
    method: 'POST',
    url: `${NATIVE_BASE}/ports/kn-notify.send/send`,
    headers: { 'content-type': 'application/json', 'idempotency-key': '82f73fe9-d545-5073-bf96-544fe4748ae7' },
    body: Buffer.from('{"callId":"82f73fe9-d545-5073-bf96-544fe4748ae7","port":"kn-notify.send","version":1,"op":"send","input":{"to":"ada@example.com","templateKey":"acc_shop.welcome"},"caller":{"module":"acc-shop","tier":"tenant","tenantModule":"0193f5a2-7000-7000-8000-000000000a01"},"timeoutMs":10000}').toString('base64'),
  }
  const nativeTest = {
    method: 'POST',
    url: `${NATIVE_BASE}/credential-tests/smtp-login`,
    headers: { 'content-type': 'application/json' },
    body: Buffer.from('{"credentialType":"smtp-login","properties":{"host":"smtp.example.com","username":"kelta"},"secret":{"password":"not-a-real-password"},"timeoutMs":10000}').toString('base64'),
  }
  const platform = { tenant_id: undefined, tenant_slug: undefined, scope: 'platform' }
  const n = 'd2e3f4a5-0000-4000-8000-0000000007'
  addNative('native-port-call-from-an-install', nativePort, {
    claims: { jti: `${n}01`, caller: { sub: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0a02', user_type: 'SERVICE', source: 'port' } },
    expect: { ok: true },
    description: 'A port call to a native provider (kn-dev spec p4/07 C7, C15): `aud` the native base, `htu` the native base and the path below the native address, `sub` the module id, no `Kn-Access-Token` and so no `ath`; `caller` the requirer\'s principal with `source` `port`.',
  })
  addNative('native-port-call-from-a-system-module', nativePort, {
    claims: { jti: `${n}02`, caller: { sub: 'kn-identity', user_type: 'SYSTEM', source: 'port' } },
    expect: { ok: true },
    description: 'A system caller\'s port call (C7): `caller.sub` is the system module\'s id and `user_type` `SYSTEM`.',
  })
  addNative('native-job-with-query', { method: 'POST', url: `${NATIVE_BASE}/jobs/email-log.retention?attempt=2`, headers: { 'content-type': 'application/json', 'idempotency-key': '019a4b2c-3d4e-7f50-8a61-000000000401' }, body: Buffer.from('{}').toString('base64') }, {
    claims: { jti: `${n}03` },
    expect: { ok: true },
    description: 'A native job run (C21): the query stays on `htu` as sent.',
  })
  addNative('native-platform-credential-test', nativeTest, {
    claims: { jti: `${n}04`, ...platform },
    expect: { ok: true },
    description: 'The one platform-scope call (C15, C23): a `platform` credential type\'s test has no tenant, so no `tenant_id` or `tenant_slug`, and `scope: "platform"`, accepted only on `POST {base}/credential-tests/{type}`.',
  })
  addNative('native-platform-scope-on-a-port', nativePort, {
    claims: { jti: `${n}05`, ...platform },
    expect: { ok: false, check: 'M13' },
    description: '`scope` on any path but a credential test is refused: a platform-scope call reaches no tenant data.',
  })
  addNative('native-platform-scope-with-a-tenant', nativeTest, {
    claims: { jti: `${n}06`, scope: 'platform' },
    expect: { ok: false, check: 'M13' },
    description: 'A platform-scope call names no tenant.',
  })
  addNative('native-tenant-call-without-a-tenant', nativePort, {
    claims: { jti: `${n}07`, tenant_id: undefined, tenant_slug: undefined },
    expect: { ok: false, check: 'M13' },
    description: 'Without `scope`, a call carries its tenant.',
  })
  addNative('native-sub-another-module', nativePort, {
    claims: { jti: `${n}08`, sub: 'kn-identity' },
    expect: { ok: false, check: 'M13' },
    description: 'On a native base, `sub` is the module\'s own id (C15, C18) or an install id (kn-dev spec p5/14 C2), never another module\'s id.',
  })
  addNative('native-with-an-access-token', { ...nativePort, headers: { ...nativePort.headers, 'kn-access-token': TOKEN } }, {
    claims: { jti: `${n}09` },
    expect: { ok: false, check: 'M10' },
    description: 'A native module has no install and no principal: a call that carries `Kn-Access-Token` (and its `ath`) is refused.',
  })
  // Kn-dev spec p5/14 C2, C3: an installed native version's route call, signed as an `http`
  // install's route call but for the native base: `sub` the install id, `Kn-Access-Token` and `ath`.
  const nativeRoute = {
    method: 'POST',
    url: `${NATIVE_BASE}/routes/mcp`,
    headers: { 'content-type': 'application/json', 'kn-access-token': TOKEN },
    body: Buffer.from('{"jsonrpc":"2.0","id":1,"method":"tools/list"}').toString('base64'),
  }
  const nativeRouteClaim = { key: 'mcp', url: 'https://platform.example.com/acme/modules/kn-notify/mcp', ui: 'https://app.example.com/acme' }
  const p514 = 'e3f4a5b6-0000-4000-8000-0000000514'
  addNative('native-installed-route-call', nativeRoute, {
    claims: { jti: `${p514}01`, sub: INSTALL, route: nativeRouteClaim, caller: user },
    expect: { ok: true },
    description: 'An installed native version\'s route call (kn-dev spec p5/14 C2, C3): `aud` the native base, `htu` the native base and the path below the native address, `sub` the install id, the tenant claims, and `Kn-Access-Token` bound by `ath`, exactly as an `http` install\'s route call.',
  })
  addNative('native-installed-call-without-a-token', { ...nativeRoute, headers: { 'content-type': 'application/json' } }, {
    claims: { jti: `${p514}02`, sub: INSTALL, route: nativeRouteClaim, caller: user },
    expect: { ok: false, check: 'M10' },
    description: 'A UUID `sub` on a native base is an installed call: without `Kn-Access-Token` and `ath` it is refused (kn-dev spec p5/14 C3), so a native module\'s own call never passes as an installed one.',
  })
  addNative('native-module-sub-with-ath', nativePort, {
    claims: { jti: `${p514}03`, ath: sha256(Buffer.from(TOKEN, 'utf8')) },
    expect: { ok: false, check: 'M10' },
    description: 'A native module\'s own call (`sub` the module id) carries no `ath` (kn-dev spec p4/07 C15, p5/14 C3), so an installed call never passes as a module\'s own.',
  })
  addNative('native-htu-at-the-address', nativePort, {
    claims: { jti: `${n}10`, htu: `${NATIVE_ADDRESS}/ports/kn-notify.send/send` },
    expect: { ok: false, check: 'M9' },
    description: '`htu` is the native base and the path below the native address, never the address itself, so a call signed for one deployment is not bound to its network address.',
  })
  addNative('native-assertion-at-an-http-module', nativePort, {
    claims: { jti: `${n}11` },
    audience: BASE,
    expect: { ok: false, check: 'M6' },
    description: 'The native base is not an `https` URL: a native assertion never passes an `http` module\'s `aud` check.',
  })
  add('http-assertion-at-a-native-module', post, {
    claims: { jti: `${n}12` },
    expect: { ok: false, check: 'M6' },
    description: 'And no `http` module\'s assertion passes a native module\'s.',
  })
  vectors[vectors.length - 1].audience = NATIVE_BASE
  add('platform-scope-at-an-http-module', { ...post, url: `${BASE}/credential-tests/smtp-login` }, {
    claims: { jti: `${n}13`, ...platform },
    expect: { ok: false, check: 'M13' },
    description: 'Only a native module takes a platform-scope call: an `http` module refuses `scope` on every path.',
  })
  add('jti-replayed', post, { seen: ['5b0c1e8a-3d2f-4a6b-9c7e-1f2a3b4c5d6e'], expect: { ok: false, check: 'M12' }, description: 'A `jti` the module already admitted (it keeps each until `exp` plus skew).' })
  return {
    description:
      'Module-call verification vectors (kn-dev spec p4/02 C7–C13, M1–M12, and kn-dev spec p4/06 C15, M14; module/openapi.yaml → Authenticating the platform). `key` is a fixed TEST-ONLY P-256 key: it signs nothing outside this file. Each vector is a request as the module receives it (`url` the full request URL, `body` base64), the verifier context (`issuer`, `audience`, `jwks`, `skew` and the vector\'s `now` and already-`seen` `jti`s), and the expected result: `ok`, or the first check that fails. M14 runs after M12: a call whose path is `audience + "/routes"` or below it carries a `route` claim, and no other call does. Kn-dev spec p4/07 C15 adds native calls: a vector with its own `audience` is verified with it (a native module\'s is its native base `kn-native://<id>`, `native.base`), its `request.url` is the native base followed by the path below the native address and the query (what `htu` binds), and `receivedUrl` is the URL at the native address (`native.address`) the listener saw. A native module\'s own call (`sub` its module id) carries no `Kn-Access-Token` and no `ath` (M10); kn-dev spec p5/14 C2, C3 add the installed native call, whose `sub` is an install id (a UUID) and which carries both, bound as any `ath`. After M14 the vectors check the part of M13 a library can: on a native base `sub` is the module id or an install id; a call carries `tenant_id` and `tenant_slug`, except the platform-scope credential test (`scope: \"platform\"`, neither tenant claim), accepted only as a native module\'s `POST {base}/credential-tests/{type}`. `normalization` lists C9 base URLs with their stored form (null: refused); M6 compares `aud` with the module\'s own base URL in that form. `pathEscapes` lists paths below the base URL that core refuses to sign (`MODULE_CALL_INVALID`). scripts/module-call-vectors.test.mjs checks every entry; `node scripts/module-call.mjs --write` regenerates the file.',
    key: TEST_KEY,
    issuer: ISSUER,
    audience: BASE,
    native: { base: NATIVE_BASE, address: NATIVE_ADDRESS },
    skew: MAX_SKEW_SECONDS,
    jwks: { keys: [publicJwk(TEST_KEY)] },
    vectors,
    normalization: [
      { input: 'https://modules.example.com/example/api', normalized: 'https://modules.example.com/example/api' },
      { input: 'https://Modules.Example.COM/example/api/', normalized: 'https://modules.example.com/example/api' },
      { input: 'HTTPS://modules.example.com:443/example/api', normalized: 'https://modules.example.com/example/api' },
      { input: 'https://modules.example.com:8443/example/api', normalized: 'https://modules.example.com:8443/example/api' },
      { input: 'https://bücher.example/api', normalized: 'https://xn--bcher-kva.example/api' },
      { input: 'https://modules.example.com/Example/%7Eapi', normalized: 'https://modules.example.com/Example/%7Eapi' },
      { input: 'https://modules.example.com/a%2fb', normalized: 'https://modules.example.com/a%2fb' },
      { input: 'https://modules.example.com', normalized: 'https://modules.example.com' },
      { input: 'https://modules.example.com/', normalized: 'https://modules.example.com' },
      { input: 'http://modules.example.com/api', normalized: null },
      { input: 'https://user:secret@modules.example.com/api', normalized: null },
      { input: 'https://modules.example.com/api?x=1', normalized: null },
      { input: 'https://modules.example.com/api#frag', normalized: null },
      { input: 'not a url', normalized: null },
    ],
    pathEscapes: [
      { path: '/actions/send', escapes: false },
      { path: '/actions/a.b', escapes: false },
      { path: '/actions/../admin', escapes: true },
      { path: '/actions/./send', escapes: true },
      { path: '/actions/%2e%2e/admin', escapes: true },
      { path: '/actions/a%2Fb', escapes: true },
      { path: '/actions/a%5cb', escapes: true },
    ],
  }
}

if (process.argv.includes('--write')) {
  const built = buildVectors()
  if (!process.argv.includes('--all')) {
    const committed = new Map(readVectors().vectors.map((vector) => [vector.name, vector]))
    built.vectors = built.vectors.map((vector) => committed.get(vector.name) ?? vector)
  }
  writeFileSync(VECTORS_FILE, `${JSON.stringify(built, null, 2)}\n`)
  console.log(`wrote ${VECTORS_FILE}`)
}

/** The committed vectors. */
export function readVectors() {
  return JSON.parse(readFileSync(VECTORS_FILE, 'utf8'))
}
