// The system call (kn-dev spec p4/07 C9): the `Kn-System-Call` assertion a system module (today
// kn-identity) signs for one `POST /internal/port-calls`, and the reference verifier of core's checks,
// in order. schemas/modules/system-call-vectors.json is built with `sign` and checked with
// `verifySystemCall` (scripts/system-call-vectors.test.mjs); kn-sdk-rust's `kn-jose` `system_call`
// vendors the file.
//
//   node scripts/system-call.mjs --write         # rewrites the vectors (RS256 is deterministic)
//
// The vector key is test-only: it signs nothing outside the vectors. A real system call is signed
// with a key of kn-identity's access-token ring, which core already trusts (`GET /internal/jwks`).

import { createHash, createPrivateKey, createPublicKey, sign as signBytes, timingSafeEqual, verify as verifyBytes } from 'node:crypto'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

export const SYSTEM_CALL_TYP = 'kn-system-call+jwt'
export const ALG = 'RS256'
export const MAX_LIFETIME_SECONDS = 60
export const MAX_SKEW_SECONDS = 30
export const MAX_ASSERTION_BYTES = 8 * 1024
export const HEADER = 'kn-system-call'

const b64url = (bytes) => Buffer.from(bytes).toString('base64url')

/** base64url (unpadded) SHA-256 of `bytes` (`body_sha256`). */
export function sha256(bytes) {
  return b64url(createHash('sha256').update(bytes).digest())
}

/** The RFC 7638 thumbprint of an RSA public JWK. */
export function thumbprint(jwk) {
  return sha256(Buffer.from(JSON.stringify({ e: jwk.e, kty: jwk.kty, n: jwk.n }), 'utf8'))
}

/** Signs `claims` with `privateJwk` as a system call; `header` overrides the header (undefined drops a member). */
export function sign(privateJwk, claims, header = {}) {
  const key = createPrivateKey({ key: privateJwk, format: 'jwk' })
  const fullHeader = { alg: ALG, kid: thumbprint(privateJwk), typ: SYSTEM_CALL_TYP, ...header }
  for (const [name, value] of Object.entries(fullHeader)) if (value === undefined) delete fullHeader[name]
  const input = `${b64url(JSON.stringify(fullHeader))}.${b64url(JSON.stringify(claims))}`
  const signature = signBytes('sha256', Buffer.from(input, 'ascii'), key)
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

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/
const MODULE_ID = /^[a-z][a-z0-9-]{1,62}$/

/**
 * Core's checks of one `POST /internal/port-calls`, after `KN_INTERNAL_TOKEN` opened the route and
 * before the body is parsed, in order (S1–S9). `request` is `{headers, body}` (`body` a Buffer);
 * `context` is `{issuer, audience, keys, now, skew, seen}` (`keys` the identity JWKS core trusts for
 * access tokens). Answers `{ok: true, sub, tenantId}` or `{ok: false, check, reason}`: every
 * failure is `401` with no body.
 */
export function verifySystemCall(request, context) {
  const fail = (check, reason) => ({ ok: false, check, reason })
  const skew = context.skew ?? MAX_SKEW_SECONDS
  const found = Object.entries(request.headers ?? {}).find(([name]) => name.toLowerCase() === HEADER)
  const token = found?.[1]
  if (typeof token !== 'string' || token === '') return fail('S1', 'no Kn-System-Call')
  if (Buffer.byteLength(token, 'utf8') > MAX_ASSERTION_BYTES) return fail('S1', 'over 8 KiB')
  const decoded = decode(token)
  if (decoded === null) return fail('S1', 'not a compact JWS')
  const { header, claims } = decoded
  if (typeof header.typ !== 'string' || header.typ.toLowerCase() !== SYSTEM_CALL_TYP) return fail('S2', 'typ')
  if (header.alg !== ALG) return fail('S2', 'alg')
  if (header.crit !== undefined) return fail('S2', 'crit')
  if (typeof header.kid !== 'string' || header.kid === '') return fail('S2', 'kid missing')
  const jwk = context.keys.find((key) => key.kid === header.kid && key.kty === 'RSA' && (key.use === undefined || key.use === 'sig') && (key.alg === undefined || key.alg === ALG))
  if (jwk === undefined) return fail('S3', 'unknown kid')
  const key = createPublicKey({ key: { kty: 'RSA', n: jwk.n, e: jwk.e }, format: 'jwk' })
  if (!verifyBytes('sha256', Buffer.from(decoded.input, 'ascii'), key, decoded.signature)) return fail('S4', 'signature')
  if (claims.iss !== context.issuer) return fail('S5', 'iss')
  if (claims.aud !== context.audience) return fail('S6', 'aud')
  if (!Number.isInteger(claims.iat) || !Number.isInteger(claims.exp)) return fail('S7', 'iat or exp')
  if (claims.iat > context.now + skew) return fail('S7', 'iat in the future')
  if (claims.exp <= context.now - skew) return fail('S7', 'expired')
  if (claims.exp - claims.iat > MAX_LIFETIME_SECONDS) return fail('S7', 'lifetime')
  if (!sameText(sha256(request.body), claims.body_sha256)) return fail('S8', 'body_sha256')
  if (typeof claims.sub !== 'string' || !MODULE_ID.test(claims.sub)) return fail('S9', 'sub')
  if (typeof claims.tenant_id !== 'string' || !UUID.test(claims.tenant_id)) return fail('S9', 'tenant_id')
  if (typeof claims.jti !== 'string' || !UUID.test(claims.jti)) return fail('S9', 'jti missing')
  if (context.seen?.has(claims.jti)) return fail('S9', 'jti replayed')
  context.seen?.add(claims.jti)
  return { ok: true, sub: claims.sub, tenantId: claims.tenant_id }
}

// ---------------------------------------------------------------------------------------------
// The vectors.

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const VECTORS_FILE = join(root, 'schemas/modules/system-call-vectors.json')

/** The fixed test-only key (RSA 2048). Never used outside the vectors. */
export const TEST_KEY = {
  kty: 'RSA',
  n: 'q7ubk_ZFIcNtT82k7W15XQXL1W3ZLyA5h390xUVK3HBa2IkXkseMZ8SmpKRyz2k8DEpDhoMIMMU3-78ixIAHgdyhvVpXye53fZ53D_FMab-vHqx4DdAig90jKjioMfz7stpFX3oIfjVXpFjAQIwLljUn72HY16j36WXceoQlejhFYSUQY2u34OamiQvT_of45ZcigWNEX8iMOkzGwXZX0b5Fbt0Q2DQ6Z6zP2fGioKn6XIl3pnsL9Wcug4JCTG0BZKGYCEpgpSVTtihlCOxtSV9VeP2eAN_3o-8NHTXNwMTO3HQg80c-qr5Vd_tHDmogddoRFCXRUKqNfHnLbD0mNw',
  e: 'AQAB',
  d: 'A2qjlpF_NZlAOvwMjHFcSUFSGVMVT46KESE0LwUzuef9qVzXhw2I7xA7_9Q1DohO8AWoNexfGi1KRwFkooPTjRNZH73E4lkSr9aaaCBKVLjstc-uQcQYHlx6FHR1GtgoH8T06AiIU7khnxI-8j8hrzbWg7jZdLeWsGIyPTkUz8t3aWbXSz79pt3_5uQd84LiTNV7xc26EU8xd9wCZW59hbmz5tohDJ1x0Bp2dv2tYrOnseQu8Lau-36mn3QsBuL_e88uBL9x0ziiJQhSa4iPj9z5YsJ69736bpxAnF_zWPPyDPN0F2TyL2Di7ywBjbchlCm7DcGCPSSeZGGKaZsz7Q',
  p: '6HLoWuIcRF31u3MO4O8Z_x4aJxGAxw8THiPSqua9ngdBRCXosIf5Rbj2jcRn9iaXCJIZCHWhDMrG-yjjjoaqlgp0bCKhnaGp2Ez9l95iMY6RbcfuK0CEnAOCv6r7M8ptre0kCZb7vTCrECRO3XxfJrKibJiYuy2QYmPSABU48sM',
  q: 'vSHkN7Jn6oYeSVHejA13PavpYDxxUomyCaW_RRkmCHMrTQfDJVy7aWZOFY5LU3Vi8TmxKawqAE9AIeyb_Ww4vfxKuOtLhEglP3XnRLPi7e1KVpzlWm0u2g4LhuJ10isZcXTLF69XVhYnoRLTgYvjIB9wNmbTFY0OzmOjrctDH30',
  dp: 'EAgczmfZ2z0_vXXqCMl02YuR8i_a2d_IScPeu7q-SS_m6HRU4BgAsTZYit6I7QksUYMCBvtV6DP0FU50o1fWXBLMhMi-rMiBllF5DAhibViP3ypy2rjQbJIxala4jJHhjqVUXvTy19GLesmGRvBU_65CVYsQvZge5SpNSYQtMVE',
  dq: 'ZqXrR_NTBO0PqPl_EIIKcnVIL0v-sS48a5ICkk0I4FMpcCBDYJbIvHai8H4PEdfHAGcwaQ6gqRRaGU9ihhNjZHF2WJCTptLFLIEgKKB9DGbaDtIOhJp3cC9pQCbOjWeI4pPh2hP3Eajqjzg5hLjYZ0nIzC3YaHzrSUa4wg1se70',
  qi: 'W_Rb7WjA_tlWoD5D01uet0CkBC3bIWW8LU21ilbdyxpJfF751JkL8c51JvBIjWSXhddu1nwHMpP9QRScTNdzlYTpL2xXFQNYr4tz-vTAEjiqJZU0c7rhrSNMWjo2pT_X2ghl-m49lSA5VNfAOAcuIE_jWnHzc_9ex-pZhgExMsQ',
}

const ISSUER = 'https://auth.app.example.com'
const AUDIENCE = 'kn-internal://kn-core/internal/port-calls'
const NOW = 1762851600
const TENANT = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0701'
const JTI = '6a1d3c2b-4e5f-4a7b-8c9d-0e1f2a3b4c5d'

export function publicJwk(jwk) {
  return { kty: 'RSA', n: jwk.n, e: jwk.e, kid: thumbprint(jwk), use: 'sig', alg: ALG }
}

const BODY = JSON.stringify({
  port: 'kn-notify.send',
  op: 'send',
  input: { to: 'ada@example.com', templateKey: 'user.invite', locale: 'en', variables: { firstName: 'Ada' }, record: { type: 'users', id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0801' } },
  idempotencyKey: '019a7a10-0000-7000-8000-0000000007b1',
  timeoutMs: 5000,
})

function claimsFor(body, overrides = {}) {
  const claims = { iss: ISSUER, aud: AUDIENCE, sub: 'kn-identity', tenant_id: TENANT, body_sha256: sha256(Buffer.from(body, 'utf8')), jti: JTI, iat: NOW, exp: NOW + 30 }
  for (const [name, value] of Object.entries(overrides)) {
    if (value === undefined) delete claims[name]
    else claims[name] = value
  }
  return claims
}

/** Builds every vector: a request (`headers` with `kn-system-call`, `body` base64) and the expected result. */
export function buildVectors() {
  const vectors = []
  const add = (name, { claims = {}, header = {}, body = BODY, mutate, seen = [], expect, description }) => {
    const token = sign(TEST_KEY, claimsFor(body, claims), header)
    const request = { headers: { authorization: 'Bearer <KN_INTERNAL_TOKEN>', 'content-type': 'application/json', [HEADER]: token }, body: Buffer.from(body, 'utf8').toString('base64') }
    vectors.push({ name, description, request: mutate ? mutate(request, token) : request, now: NOW, seen, expect })
  }
  add('valid', { expect: { ok: true, sub: 'kn-identity', tenantId: TENANT }, description: 'kn-identity sends one mail in a tenant: the caller and the tenant are the signed `sub` and `tenant_id`.' })
  add('typ-case-insensitive', { header: { typ: 'KN-System-Call+JWT' }, claims: { jti: '6a1d3c2b-4e5f-4a7b-8c9d-0e1f2a3b4c01' }, expect: { ok: true, sub: 'kn-identity', tenantId: TENANT }, description: '`typ` is compared case-insensitively.' })
  add('no-system-call', { mutate: (r) => ({ ...r, headers: Object.fromEntries(Object.entries(r.headers).filter(([k]) => k !== HEADER)) }), expect: { ok: false, check: 'S1' }, description: 'The internal token alone names no caller.' })
  add('not-a-compact-jws', { mutate: (r, t) => ({ ...r, headers: { ...r.headers, [HEADER]: t.split('.').slice(0, 2).join('.') } }), expect: { ok: false, check: 'S1' } })
  add('typ-access-token', { header: { typ: 'at+jwt' }, expect: { ok: false, check: 'S2' }, description: 'An access token of the same ring is not a system call: `typ` keeps the two apart.' })
  add('typ-missing', { header: { typ: undefined }, expect: { ok: false, check: 'S2' } })
  add('typ-module-call', { header: { typ: 'kn-module-call+jwt' }, expect: { ok: false, check: 'S2' } })
  add('alg-none', { header: { alg: 'none', kid: 'unknown-kid-never-looked-up' }, expect: { ok: false, check: 'S2' }, description: '`alg` other than the ring\'s fails before a key is looked up.' })
  add('alg-es256', { header: { alg: 'ES256' }, expect: { ok: false, check: 'S2' } })
  add('kid-unknown', { header: { kid: 'not-a-key-of-the-identity-ring' }, expect: { ok: false, check: 'S3' } })
  add('signature-tampered', {
    mutate: (r, t) => {
      const [h, , s] = t.split('.')
      const forged = claimsFor(BODY, { tenant_id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0999' })
      return { ...r, headers: { ...r.headers, [HEADER]: `${h}.${b64url(JSON.stringify(forged))}.${s}` } }
    },
    expect: { ok: false, check: 'S4' },
    description: 'The tenant changed after signing.',
  })
  add('iss-tenant-issuer', { claims: { iss: 'https://auth.app.example.com/acme' }, expect: { ok: false, check: 'S5' }, description: '`iss` is the issuer base, never a tenant issuer: the tenant is `tenant_id`.' })
  add('aud-other', { claims: { aud: 'kn-internal://kn-core/internal/vault/capabilities/notify.smtp/reads' }, expect: { ok: false, check: 'S6' }, description: 'A system call is signed for `/internal/port-calls` only.' })
  add('aud-module-base', { claims: { aud: 'kn-native://kn-notify' }, expect: { ok: false, check: 'S6' } })
  add('expired', { claims: { iat: NOW - 100, exp: NOW - 31 }, expect: { ok: false, check: 'S7' }, description: '`exp` before now minus the 30 s skew.' })
  add('expired-within-skew', { claims: { iat: NOW - 60, exp: NOW - 29, jti: '6a1d3c2b-4e5f-4a7b-8c9d-0e1f2a3b4c02' }, expect: { ok: true, sub: 'kn-identity', tenantId: TENANT }, description: '`exp` inside the skew still verifies.' })
  add('iat-in-the-future', { claims: { iat: NOW + 31, exp: NOW + 61 }, expect: { ok: false, check: 'S7' } })
  add('lifetime-over-60', { claims: { exp: NOW + 61 }, expect: { ok: false, check: 'S7' }, description: '`exp` more than 60 s after `iat`.' })
  add('body-tampered', { mutate: (r) => ({ ...r, body: Buffer.from(BODY.replace('ada@example.com', 'eve@example.com'), 'utf8').toString('base64') }), expect: { ok: false, check: 'S8' }, description: 'The body changed after signing: the digest binds the exact bytes.' })
  add('body-reserialized', { mutate: (r) => ({ ...r, body: Buffer.from(JSON.stringify(JSON.parse(BODY), null, 1), 'utf8').toString('base64') }), expect: { ok: false, check: 'S8' }, description: 'The same JSON with other whitespace is other bytes.' })
  add('sub-not-a-module-id', { claims: { sub: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0806' }, expect: { ok: false, check: 'S9' }, description: '`sub` is a module id, never a user.' })
  add('tenant-missing', { claims: { tenant_id: undefined }, expect: { ok: false, check: 'S9' } })
  add('jti-replayed', { seen: [JTI], expect: { ok: false, check: 'S9' }, description: 'A `jti` core already admitted (it keeps each until `exp` plus skew).' })
  return {
    description:
      'System-call verification vectors (kn-dev spec p4/07 C9; openapi/internal/modules.yaml → POST /internal/port-calls; schemas/modules/system-call.v1.schema.json). `key` is a fixed TEST-ONLY RSA key: it signs nothing outside this file. Each vector is a `POST /internal/port-calls` request as core receives it after `KN_INTERNAL_TOKEN` opened the route (`headers`, `body` base64), the verifier context (`issuer`, `audience`, `jwks`, `skew` and the vector\'s `now` and already-`seen` `jti`s) and the expected result: `ok` with the caller (`sub`) and tenant, or the first check that fails. S1: `Kn-System-Call` is a compact JWS of at most 8 KiB. S2: `typ` `kn-system-call+jwt` (case-insensitive), `alg` RS256 (any other fails before a key is looked up), no `crit`, a `kid`. S3: the key is in the identity JWKS. S4: the signature. S5: `iss`. S6: `aud` is core\'s `/internal/port-calls`. S7: `iat`, `exp` with 30 s skew, `exp - iat` at most 60. S8: `body_sha256` over the exact body bytes, before parsing. S9: `sub` a module id, `tenant_id` a UUID, `jti` a UUID not seen (kept until `exp` plus skew). Every failure is `401` with no body. scripts/system-call-vectors.test.mjs checks every entry; `node scripts/system-call.mjs --write` regenerates the file.',
    key: TEST_KEY,
    issuer: ISSUER,
    audience: AUDIENCE,
    skew: MAX_SKEW_SECONDS,
    jwks: { keys: [publicJwk(TEST_KEY)] },
    vectors,
  }
}

if (process.argv.includes('--write')) {
  writeFileSync(VECTORS_FILE, `${JSON.stringify(buildVectors(), null, 2)}\n`)
  console.log(`wrote ${VECTORS_FILE}`)
}

/** The committed vectors. */
export function readVectors() {
  return JSON.parse(readFileSync(VECTORS_FILE, 'utf8'))
}
