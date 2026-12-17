// The vault's sealing envelope (kn-dev spec p3/05 C5): every vector is recomputed here from the
// fixed DEKs (spec p10/18 R7) with node:crypto, so a Rust implementation and these files cannot agree on a mistake.
import assert from 'node:assert/strict'
import { createCipheriv, createDecipheriv, createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'

const root = join(import.meta.dirname, '..')
const vectors = JSON.parse(readFileSync(join(root, 'schemas/vault/envelope-vectors.json'), 'utf8'))
const deks = vectors.deks.map((d) => ({ ...d, key: Buffer.from(d.key, 'hex') }))

// RFC 8785 for the values a binding or a secret holds: objects of strings.
function jcs(value) {
  if (value === null || typeof value !== 'object') return JSON.stringify(value)
  if (Array.isArray(value)) return `[${value.map(jcs).join(',')}]`
  const keys = Object.keys(value).sort()
  return `{${keys.map((key) => `${JSON.stringify(key)}:${jcs(value[key])}`).join(',')}}`
}

const uuid = (text) => Buffer.from(text.replaceAll('-', ''), 'hex')

function aadOf(dekId, { scope, tenantId, credentialId, credentialType, binding }) {
  const type = Buffer.from(credentialType)
  return Buffer.concat([
    Buffer.from('KN-VAULT\0'),
    Buffer.from([2]),
    uuid(dekId),
    Buffer.from([scope === 'tenant' ? 0 : 1]),
    scope === 'tenant' ? uuid(tenantId) : Buffer.alloc(16),
    uuid(credentialId),
    Buffer.from([type.length]),
    type,
    createHash('sha256').update(jcs(binding)).digest(),
    Buffer.from([1]),
  ])
}

// Opens an envelope as core does: the DEK id in the header picks the key, among the slot owner's.
function open(envelope, context) {
  if (envelope.length < 2 + 1 + 16 + 12 + 16 || envelope.subarray(0, 2).toString() !== 'KV' || envelope[2] !== 2) return { outcome: 'malformed' }
  const owner = context.scope === 'tenant' ? context.tenantId : 'platform'
  const id = envelope.subarray(3, 19).toString('hex')
  const dek = deks.find((d) => d.owner === owner && d.id.replaceAll('-', '') === id)
  if (!dek) return { outcome: 'unknown-key' }
  const decipher = createDecipheriv('aes-256-gcm', dek.key, envelope.subarray(19, 31))
  decipher.setAAD(aadOf(dek.id, context))
  decipher.setAuthTag(envelope.subarray(envelope.length - 16))
  try {
    return { outcome: 'opened', plaintext: Buffer.concat([decipher.update(envelope.subarray(31, envelope.length - 16)), decipher.final()]).toString() }
  } catch {
    return { outcome: 'tag' }
  }
}

test('the DEKs are 32 bytes with distinct ids', () => {
  assert.equal(new Set(deks.map((d) => d.id)).size, deks.length)
  for (const d of deks) assert.equal(d.key.length, 32, d.name)
})

test('every positive vector seals and opens exactly', () => {
  assert.ok(vectors.vectors.length >= 5)
  const scopes = new Set(vectors.vectors.map((v) => v.scope))
  assert.deepEqual([...scopes].sort(), ['platform', 'tenant'])
  for (const v of vectors.vectors) {
    const dek = deks.find((d) => d.id === v.dekId)
    assert.ok(dek, v.name)
    assert.equal(dek.key.toString('hex'), v.key, v.name)
    assert.equal(jcs(v.binding), v.bindingJcs, v.name)
    assert.equal(createHash('sha256').update(v.bindingJcs).digest('hex'), v.bindingDigest, v.name)
    assert.equal(jcs(v.secret), v.plaintext, v.name)
    const aad = aadOf(v.dekId, v)
    assert.equal(aad.toString('hex'), v.aad, v.name)
    const cipher = createCipheriv('aes-256-gcm', dek.key, Buffer.from(v.nonce, 'hex'))
    cipher.setAAD(aad)
    const sealed = Buffer.concat([Buffer.from('KV'), Buffer.from([2]), uuid(v.dekId), Buffer.from(v.nonce, 'hex'), cipher.update(v.plaintext), cipher.final(), cipher.getAuthTag()])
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
