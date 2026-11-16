// The vault's sealing envelope (kn-dev spec p3/05 C5): every vector is recomputed here from the
// masters with node:crypto, so a Rust implementation and these files cannot agree on a mistake.
import assert from 'node:assert/strict'
import { createCipheriv, createDecipheriv, createHash, hkdfSync } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'

const root = join(import.meta.dirname, '..')
const vectors = JSON.parse(readFileSync(join(root, 'schemas/vault/envelope-vectors.json'), 'utf8'))
const masters = Object.fromEntries(Object.entries(vectors.masters).map(([slot, b64]) => [slot, Buffer.from(b64, 'base64')]))

// RFC 8785 for the values a binding or a secret holds: objects of strings.
function jcs(value) {
  if (value === null || typeof value !== 'object') return JSON.stringify(value)
  if (Array.isArray(value)) return `[${value.map(jcs).join(',')}]`
  const keys = Object.keys(value).sort()
  return `{${keys.map((key) => `${JSON.stringify(key)}:${jcs(value[key])}`).join(',')}}`
}

const uuid = (text) => Buffer.from(text.replaceAll('-', ''), 'hex')
const kidOf = (master) => Buffer.from(hkdfSync('sha256', master, 'kn-core/field-protection/key-id/v1', 'key-id', 8))

function keyOf(master, scope, tenantId) {
  const info = scope === 'tenant' ? Buffer.concat([Buffer.from('aes-256-gcm\0'), uuid(tenantId)]) : Buffer.from('aes-256-gcm\x01')
  return Buffer.from(hkdfSync('sha256', master, 'kn-core/vault/v1', info, 32))
}

function aadOf(kid, { scope, tenantId, credentialId, credentialType, binding }) {
  const type = Buffer.from(credentialType)
  return Buffer.concat([
    Buffer.from('KN-VAULT\0'),
    Buffer.from([1]),
    kid,
    Buffer.from([scope === 'tenant' ? 0 : 1]),
    scope === 'tenant' ? uuid(tenantId) : Buffer.alloc(16),
    uuid(credentialId),
    Buffer.from([type.length]),
    type,
    createHash('sha256').update(jcs(binding)).digest(),
    Buffer.from([1]),
  ])
}

// Opens an envelope with the whole ring, as core does: the kid picks the master.
function open(envelope, context) {
  if (envelope.length < 2 + 1 + 8 + 12 + 16 || envelope.subarray(0, 2).toString() !== 'KV' || envelope[2] !== 1) return { outcome: 'malformed' }
  const kid = envelope.subarray(3, 11)
  const slot = Object.keys(masters).find((name) => kidOf(masters[name]).equals(kid))
  if (!slot) return { outcome: 'unknown-key' }
  const decipher = createDecipheriv('aes-256-gcm', keyOf(masters[slot], context.scope, context.tenantId), envelope.subarray(11, 23))
  decipher.setAAD(aadOf(kid, context))
  decipher.setAuthTag(envelope.subarray(envelope.length - 16))
  try {
    return { outcome: 'opened', plaintext: Buffer.concat([decipher.update(envelope.subarray(23, envelope.length - 16)), decipher.final()]).toString() }
  } catch {
    return { outcome: 'tag' }
  }
}

test('the ring has two masters with distinct key ids', () => {
  assert.equal(masters.current.length, 32)
  assert.equal(masters.previous.length, 32)
  assert.notDeepEqual(kidOf(masters.current), kidOf(masters.previous))
})

test('every positive vector derives, seals and opens exactly', () => {
  assert.ok(vectors.vectors.length >= 5)
  const scopes = new Set(vectors.vectors.map((v) => v.scope))
  assert.deepEqual([...scopes].sort(), ['platform', 'tenant'])
  assert.ok(vectors.vectors.some((v) => v.master === 'previous'), 'a vector under the previous master')
  for (const v of vectors.vectors) {
    const master = masters[v.master]
    const kid = kidOf(master)
    assert.equal(kid.toString('hex'), v.kid, v.name)
    assert.equal(keyOf(master, v.scope, v.tenantId).toString('hex'), v.key, v.name)
    assert.equal(jcs(v.binding), v.bindingJcs, v.name)
    assert.equal(createHash('sha256').update(v.bindingJcs).digest('hex'), v.bindingDigest, v.name)
    assert.equal(jcs(v.secret), v.plaintext, v.name)
    const aad = aadOf(kid, v)
    assert.equal(aad.toString('hex'), v.aad, v.name)
    const cipher = createCipheriv('aes-256-gcm', keyOf(master, v.scope, v.tenantId), Buffer.from(v.nonce, 'hex'))
    cipher.setAAD(aad)
    const sealed = Buffer.concat([Buffer.from('KV'), Buffer.from([1]), kid, Buffer.from(v.nonce, 'hex'), cipher.update(v.plaintext), cipher.final(), cipher.getAuthTag()])
    assert.equal(sealed.toString('hex'), v.envelope, v.name)
    assert.deepEqual(open(sealed, v), { outcome: 'opened', plaintext: v.plaintext }, v.name)
  }
})

test('every negative vector is refused with its outcome', () => {
  const outcomes = new Set(vectors.negative.map((v) => v.outcome))
  assert.deepEqual([...outcomes].sort(), ['malformed', 'tag', 'unknown-key'])
  for (const v of vectors.negative) {
    assert.equal(open(Buffer.from(v.envelope, 'hex'), v).outcome, v.outcome, v.name)
  }
})

test('binding values normalize as the vectors list', () => {
  const normalize = { hostname: (s) => s.toLowerCase().replace(/\.$/, ''), uri: (s) => new URL(s).href.replace(/\/$/, '') }
  for (const { format, input, output } of vectors.normalization) {
    assert.equal(normalize[format] ? normalize[format](input) : input, output, `${format} ${input}`)
  }
})
