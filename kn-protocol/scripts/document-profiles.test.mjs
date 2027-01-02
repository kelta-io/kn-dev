// The block tree's profiles (kn-dev spec p8/45 R25, R28; spec p6/18 R13): the definitions in
// form-template.v1 and message-body.v1 are the output of document-profiles.mjs, they are closed,
// a profile's source does not change, and each block a profile refuses has an invalid example.
import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import { definitionsOf, outputs } from './document-profiles.mjs'

const root = join(import.meta.dirname, '..')
const read = (path) => JSON.parse(readFileSync(join(root, path), 'utf8'))
const { profiles, source } = read('schemas/documents/profiles.json')
const template = read(source)

test('the generated definitions are up to date', () => {
  for (const { path, text } of outputs()) assert.equal(readFileSync(join(root, path), 'utf8'), text, `${path}: run npm run generate`)
})

test('every generated definition is closed and names no block its profile leaves out', () => {
  const types = (def) => template.$defs[def]?.properties?.type?.const
  for (const [name, profile] of Object.entries(profiles)) {
    const made = definitionsOf(name, profile, template)
    const visit = (node) => {
      if (Array.isArray(node)) return node.forEach(visit)
      if (node === null || typeof node !== 'object') return
      if (node.type === 'object') assert.equal(node.additionalProperties, false, `${name}: ${JSON.stringify(node).slice(0, 120)}`)
      Object.values(node).forEach(visit)
    }
    visit(made)
    const consts = JSON.stringify(made)
    const taken = new Set([...profile.blocks, ...profile.inlines])
    const all = [...template.$defs.block.oneOf, ...template.$defs.inline.oneOf].map((ref) => ref.$ref.split('/').pop())
    const own = new Set(Object.keys({ ...profile.ownBlocks, ...profile.ownInlines }))
    for (const def of all) {
      if (taken.has(def)) continue
      assert.ok(!consts.includes(`/$defs/${def}"`) || own.has(def), `${name} reaches ${def} (${types(def)})`)
    }
  }
})

test('the source is not changed by a profile', () => {
  const before = JSON.stringify(template)
  for (const [name, profile] of Object.entries(profiles)) definitionsOf(name, profile, template)
  assert.equal(JSON.stringify(template), before)
})

test('the mail body vectors', () => {
  const ajv = new Ajv({ strict: false, allErrors: true })
  addFormats(ajv)
  const validate = ajv.compile(read('schemas/notify/message-body.v1.schema.json'))
  const dir = 'schemas/notify/examples/message-body'
  const names = (sub) => readdirSync(join(root, dir, sub)).filter((f) => f !== 'expectations.json')
  for (const file of names('valid')) assert.equal(validate(read(`${dir}/valid/${file}`)), true, `${file}: ${ajv.errorsText(validate.errors)}`)
  const expectations = read(`${dir}/invalid/expectations.json`)
  assert.deepEqual(names('invalid').map((f) => f.replace(/\.json$/, '')).sort(), Object.keys(expectations).sort())
  for (const [name, { pointer }] of Object.entries(expectations)) {
    assert.equal(validate(read(`${dir}/invalid/${name}.json`)), false, `${name} must fail`)
    const at = validate.errors.map((e) => e.instancePath)
    assert.ok(at.some((p) => p === pointer || p.startsWith(`${pointer}/`)), `${name}: no error at ${pointer} (${at.join(', ')})`)
  }
})
