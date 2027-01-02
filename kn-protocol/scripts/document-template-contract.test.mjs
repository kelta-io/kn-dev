// The document template's block tree (kn-dev spec p6/12 C4): every valid vector passes
// schemas/documents/document-template.v1, every invalid one fails with an error at or under the
// pointer its expectations.json names, the schema is closed at every level, and its colour tokens
// are @kn/ui's COLOR_TOKENS.
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

const root = join(import.meta.dirname, '..')
const read = (path) => JSON.parse(readFileSync(join(root, path), 'utf8'))
const ajv = new Ajv({ strict: false, allErrors: true })
addFormats(ajv)
ajv.addSchema(read('schemas/ui/value-format.v1.schema.json'))
const schema = read('schemas/documents/document-template.v1.schema.json')
const validate = ajv.compile(schema)
const dir = 'schemas/documents/examples'
// The form template (kn-dev spec p6/17 -> Contract A), whose path, format and condition shapes are
// the document template's.
const formSchema = read('schemas/documents/form-template.v1.schema.json')
const formDir = `${dir}/form-template`
const validateForm = ajv.compile(formSchema)
const jsonFiles = (sub) => readdirSync(join(root, dir, sub)).filter((f) => f.endsWith('.json') && f !== 'expectations.json')

test('every valid template vector passes', () => {
  const files = jsonFiles('valid')
  assert.ok(files.length >= 2)
  for (const file of files) {
    assert.equal(validate(read(`${dir}/valid/${file}`)), true, `${file}: ${JSON.stringify(validate.errors)}`)
  }
})

test('every invalid template vector fails at its pointer', () => {
  const expectations = read(`${dir}/invalid/expectations.json`)
  const files = jsonFiles('invalid')
  assert.deepEqual(files.map((f) => f.replace(/\.json$/, '')).sort(), Object.keys(expectations).sort())
  for (const file of files) {
    const { pointer } = expectations[file.replace(/\.json$/, '')]
    assert.equal(validate(read(`${dir}/invalid/${file}`)), false, `${file} must fail`)
    const at = validate.errors.map((e) => e.instancePath)
    assert.ok(
      at.some((p) => p === pointer || p.startsWith(`${pointer}/`)),
      `${file}: no error at ${pointer} (${at.join(', ')})`,
    )
  }
})

test('every object of the schema is closed', () => {
  const open = []
  const visit = (node, where) => {
    if (Array.isArray(node)) return node.forEach((n, i) => visit(n, `${where}/${i}`))
    if (node === null || typeof node !== 'object') return
    if (node.type === 'object' && node.additionalProperties !== false) open.push(where)
    for (const [key, value] of Object.entries(node)) visit(value, `${where}/${key}`)
  }
  visit(schema, '')
  assert.deepEqual(open, [])
})

test("the colour tokens are @kn/ui's COLOR_TOKENS", () => {
  const source = readFileSync(join(root, '../kn-sdk-web/packages/ui/src/tokens.ts'), 'utf8')
  const list = source.match(/export const COLOR_TOKENS = \[([^\]]*)\]/)[1]
  const tokens = [...list.matchAll(/'([^']+)'/g)].map((m) => m[1])
  assert.deepEqual(schema.$defs.color.anyOf[0].enum, tokens)
})

test('every valid form template vector passes', () => {
  const files = jsonFiles('form-template/valid')
  assert.ok(files.length >= 2)
  for (const file of files) {
    assert.equal(validateForm(read(`${formDir}/valid/${file}`)), true, `${file}: ${JSON.stringify(validateForm.errors)}`)
  }
})

test('every invalid form template vector fails at its pointer', () => {
  const expectations = read(`${formDir}/invalid/expectations.json`)
  const files = jsonFiles('form-template/invalid')
  assert.deepEqual(files.map((f) => f.replace(/\.json$/, '')).sort(), Object.keys(expectations).sort())
  for (const file of files) {
    const { pointer } = expectations[file.replace(/\.json$/, '')]
    assert.equal(validateForm(read(`${formDir}/invalid/${file}`)), false, `${file} must fail`)
    const at = validateForm.errors.map((e) => e.instancePath)
    assert.ok(
      at.some((p) => p === pointer || p.startsWith(`${pointer}/`)),
      `${file}: no error at ${pointer} (${at.join(', ')})`,
    )
  }
})
