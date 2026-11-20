// kn-dev spec p4/03 C13: the module plan digest vectors follow their framing. Each plan digest is
// the SHA-256 of the domain `kn-module-plan\0v1\0` and the RFC 8785 canonical compact JSON of its
// input; a step's itemHash and an install's grantsDigest are the SHA-256 of canonical compact JSON
// with no domain. Every input is a `digestInput` of tenant-module-plan.v1, without the caller-bound
// blocker, warnings or record counts.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

const read = (path) => JSON.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const vectors = read('schemas/modules/module-plan-vectors.json')

const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
for (const file of [
  'schemas/module/manifest.v2.schema.json',
  'schemas/config/bundle.v1.schema.json',
  'schemas/config/sandbox.v1.schema.json',
  'schemas/config/config-plan.v1.schema.json',
  'schemas/modules/tenant-module.v1.schema.json',
  'schemas/modules/tenant-module-plan.v1.schema.json',
]) {
  ajv.addSchema(read(file))
}
const PLAN = 'https://schemas.kelta.io/kn-protocol/schemas/modules/tenant-module-plan.v1.schema.json'
const MODULE = 'https://schemas.kelta.io/kn-protocol/schemas/modules/tenant-module.v1.schema.json'
const digestInput = ajv.getSchema(`${PLAN}#/$defs/digestInput`)
const grantsSchema = ajv.getSchema(`${MODULE}#/$defs/grants`)

// RFC 8785: object keys sorted by UTF-16 code units, ECMAScript number and string serialization.
const canonical = (value) => {
  if (Array.isArray(value)) return `[${value.map(canonical).join(',')}]`
  if (value !== null && typeof value === 'object') {
    return `{${Object.keys(value).sort().map((k) => `${JSON.stringify(k)}:${canonical(value[k])}`).join(',')}}`
  }
  return JSON.stringify(value)
}
const sha256 = (text) => createHash('sha256').update(text).digest('hex')
const planDigest = (input) => createHash('sha256').update(Buffer.from(vectors.domain, 'latin1')).update(canonical(input)).digest('hex')

test('the domain is kn-module-plan, version 1, NUL-terminated', () => {
  assert.equal(vectors.domain, 'kn-module-plan\0v1\0')
})

test('every item hash and grants digest recomputes', () => {
  assert.ok(vectors.items.length >= 3)
  for (const v of vectors.items) assert.equal(sha256(canonical(v.item)), v.itemHash, v.name)
  assert.ok(vectors.grants.length >= 1)
  for (const v of vectors.grants) {
    assert.equal(grantsSchema(v.grants), true, `${v.name}: ${JSON.stringify(grantsSchema.errors)}`)
    assert.equal(sha256(canonical(v.grants)), v.digest, v.name)
  }
})

test('every plan digest recomputes from its input', () => {
  for (const v of vectors.plans) {
    assert.equal(digestInput(v.input), true, `${v.name}: ${JSON.stringify(digestInput.errors)}`)
    assert.match(v.digest, /^[0-9a-f]{64}$/)
    assert.equal(planDigest(v.input), v.digest, v.name)
  }
  assert.equal(new Set(vectors.plans.map((v) => v.digest)).size, vectors.plans.length, 'no two vectors share a digest')
})

test('the vectors cover an install, an upgrade and an uninstall with removeData', () => {
  const operations = new Set(vectors.plans.map((v) => v.input.operation))
  assert.deepEqual([...operations].sort(), ['install', 'uninstall', 'upgrade'])
  assert.ok(vectors.plans.some((v) => v.input.operation === 'uninstall' && v.input.removeData === true))
  for (const v of vectors.plans) {
    const { operation, version, install, consent } = v.input
    assert.equal(version === null, operation === 'uninstall', `${v.name}: version is null exactly for an uninstall`)
    assert.equal(install === null, operation === 'install', `${v.name}: install is null exactly for an install`)
    assert.equal(consent === null, operation === 'uninstall', `${v.name}: consent is null exactly for an uninstall`)
    if (operation !== 'uninstall') assert.equal(v.input.removeData, false, `${v.name}: removeData is an uninstall's`)
  }
})

test('the pairs that must differ do, and a step change is one of them', () => {
  const byName = new Map(vectors.plans.map((v) => [v.name, v]))
  for (const [a, b] of vectors.differ) {
    assert.ok(byName.has(a) && byName.has(b), `${a} / ${b} are vectors`)
    assert.notEqual(byName.get(a).digest, byName.get(b).digest, `${a} / ${b}`)
  }
  const stepChanged = vectors.differ.some(([a, b]) => {
    const left = byName.get(a).input
    const right = byName.get(b).input
    return canonical({ ...left, steps: [] }) === canonical({ ...right, steps: [] }) && canonical(left.steps) !== canonical(right.steps)
  })
  assert.ok(stepChanged, 'one pair differs in its steps alone')
})

test('inputs hold no caller-bound blocker, warning or record count', () => {
  for (const v of vectors.plans) {
    assert.equal(Object.hasOwn(v.input, 'warnings'), false, v.name)
    assert.ok(v.input.blockers.every((b) => b.code !== 'CONSENT_EXCEEDS_CALLER'), v.name)
    for (const step of v.input.steps) {
      assert.equal(Object.hasOwn(step, 'records'), false, v.name)
      const removal = step.decision === 'delete' || step.decision === 'orphan'
      assert.equal(step.itemHash === '', removal, `${v.name} ${step.type} ${step.key}: itemHash is empty exactly for a removal`)
    }
  }
})

test("an install's grantsDigest is the digest of its grants", () => {
  const digests = new Set(vectors.grants.map((v) => v.digest))
  for (const v of vectors.plans) {
    if (v.input.install !== null) assert.ok(digests.has(v.input.install.grantsDigest), v.name)
  }
})
