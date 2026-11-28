// Rich text as a portable document (kn-dev spec ops/ui-portability R25, R26, R28, R30): every
// document in rich-text-vectors.json that kn-core and @kn/blocks accept validates against
// rich-text.v1, and every invalid one fails it. The code checks run in kn-rich-text and the TS mirror.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import Ajv from 'ajv/dist/2020.js'

const root = join(import.meta.dirname, '..')
const read = (path) => JSON.parse(readFileSync(join(root, path), 'utf8'))
const schema = read('schemas/ui/rich-text.v1.schema.json')
const vectors = read('schemas/ui/rich-text-vectors.json')
const validate = new Ajv({ strict: true, allErrors: true }).compile(schema)

test('every valid document and every output document is rich-text.v1', () => {
  const documents = [
    ...vectors.valid.map((c) => [c.name, c.doc]),
    ...vectors.canonical.flatMap((c) => [[`${c.name} (input)`, c.input], [`${c.name} (output)`, c.output]]),
    ...vectors.import.map((c) => [c.name, c.doc]),
    ...vectors.text.map((c) => [c.name, c.doc]),
    ...vectors.roundTrip.map((c) => [c.name, c.doc]),
    ...schema.examples.map((doc, i) => [`example ${i}`, doc]),
  ]
  for (const [name, doc] of documents) {
    assert.equal(validate(doc), true, `${name}: ${JSON.stringify(validate.errors)}`)
  }
})

test('every invalid document fails rich-text.v1', () => {
  for (const { name, doc } of vectors.invalid) {
    assert.equal(validate(doc), false, name)
  }
})

test('every vector has a unique name in its section', () => {
  for (const [section, cases] of Object.entries(vectors)) {
    if (!Array.isArray(cases)) continue
    const names = cases.map((c) => c.name)
    assert.equal(new Set(names).size, names.length, section)
  }
})
