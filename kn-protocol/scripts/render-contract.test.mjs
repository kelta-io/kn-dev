// The document renderer's contract (kn-dev spec p6/12 C17, C18; spec p6/17 R27): the WIT package
// `kn:render@1.2.0` parses, its world `renderer` imports nothing (no WASI, no host function, not
// even a types interface) and exports exactly `render`, `render-form` and `inspect`; the values of
// a request and the items of a form request validate.
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import { componentEmbed, componentNew } from '@bytecodealliance/jco'
import Ajv from 'ajv/dist/2020.js'
import { witOf } from './wit-vectors.mjs'

const root = join(import.meta.dirname, '..')
const WIT_DIR = join(root, 'wit/kn-render')
const read = (path) => JSON.parse(readFileSync(join(root, path), 'utf8'))
const lines = (wit, keyword) => wit.split('\n').map((l) => l.trim()).filter((l) => l.startsWith(`${keyword} `))

test('the world `renderer` imports nothing and exports its three functions', async () => {
  const wit = await witOf(await componentNew(await componentEmbed({ dummy: true, witPath: WIT_DIR, world: 'renderer' })))
  assert.deepEqual(lines(wit, 'import'), [])
  assert.deepEqual(lines(wit, 'export').sort(), [
    'export inspect: func(pdf: list<u8>) -> result<inspection, render-error>;',
    'export render-form: func(request: form-request) -> result<form-output, render-error>;',
    'export render: func(request: request) -> result<output, render-error>;',
  ])
})

test('every WIT file is in the package kn:render@1.2.0', () => {
  const files = readdirSync(WIT_DIR).sort()
  assert.deepEqual(files, ['render.wit'])
  for (const file of files) assert.match(readFileSync(join(WIT_DIR, file), 'utf8'), /^package kn:render@1\.2\.0;\n/, file)
})

test('the error kinds are closed and carry no text', () => {
  const wit = readFileSync(join(WIT_DIR, 'render.wit'), 'utf8')
  const kinds = wit
    .match(/enum error-kind \{([^}]*)\}/)[1]
    .replace(/\/\/\/.*$/gm, '')
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean)
  assert.deepEqual(kinds, ['layout', 'font', 'image', 'trap', 'source', 'active'])
  const error = wit.match(/record render-error \{([^}]*)\}/)[1]
  assert.deepEqual(
    error.split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith('///')),
    ['kind: error-kind,', 'pointer: option<string>,'],
  )
})

test('the values vectors validate, and a float or an unknown type does not', () => {
  const ajv = new Ajv({ strict: false, allErrors: true })
  const validate = ajv.compile(read('schemas/documents/render-values.v1.schema.json'))
  const dir = 'schemas/documents/examples/values'
  for (const file of readdirSync(join(root, dir))) {
    assert.equal(validate(read(`${dir}/${file}`)), true, `${file}: ${JSON.stringify(validate.errors)}`)
  }
  const one = (value) => ({ root: { type: 'record', fields: { x: value } } })
  assert.equal(validate(one({ type: 'decimal', value: 1.5 })), false)
  assert.equal(validate(one({ type: 'markup', value: '#panic()' })), false)
  assert.equal(validate(one({ type: 'datetime', value: '2026-11-24T10:15:00Z' })), false, 'a datetime carries its local offset')
  assert.equal(validate(one({ type: 'richText', value: [{ type: 'paragraph', content: [{ type: 'link', href: 'javascript:x', content: [] }] }] })), false)
})

test('the form item vectors validate, and an item of another shape does not', () => {
  const ajv = new Ajv({ strict: false, allErrors: true })
  for (const name of ['document-template', 'form-template', 'render-values']) {
    ajv.addSchema(read(`schemas/documents/${name}.v1.schema.json`))
  }
  const validate = ajv.compile(read('schemas/documents/form-render.v1.schema.json'))
  const dir = 'schemas/documents/examples/form-render'
  const files = readdirSync(join(root, dir))
  assert.notEqual(files.length, 0)
  for (const file of files) {
    assert.equal(validate(read(`${dir}/${file}`)), true, `${file}: ${JSON.stringify(validate.errors)}`)
  }

  const [item] = read(`${dir}/certificate.json`).items
  const one = (change) => validate({ items: [{ ...item, ...change }] })
  assert.equal(one({}), true)
  assert.equal(one({ content: { type: 'typst', source: '#panic()' } }), false, 'no item carries source')
  assert.equal(one({ content: { ...item.content, value: 'Ada' } }), false, 'a value is typed')
  assert.equal(one({ content: { ...item.content, value: { type: 'record', fields: {} } } }), false)
  assert.equal(one({ place: { ...item.place, border: 'dotted' } }), false)
  assert.equal(one({ place: { ...item.place, page: 0 } }), false)
  assert.equal(one({ cells: 0 }), false)
  assert.equal(one({ align: 'left' }), false)
  assert.equal(one({ note: 'x' }), false)
})
