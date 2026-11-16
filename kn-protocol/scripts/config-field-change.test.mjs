import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'

const schema = JSON.parse(readFileSync(new URL('../schemas/config/config-field-change.v1.schema.json', import.meta.url), 'utf8'))
const validate = new Ajv2020({ strict: true }).compile(schema)
const difference = (before, after, pointer = '/value') => ({ pointer, before, after })

test('absence and explicit null remain different in either direction', () => {
  for (const [before, after] of [[{present: false}, {present: true, value: null}], [{present: true, value: null}, {present: false}]]) {
    const wire = difference(before, after)
    assert.equal(validate(wire), true)
    assert.deepEqual(JSON.parse(JSON.stringify(wire)), wire)
    assert.notDeepEqual(before, after)
  }
})
test('false, zero, empty text, arrays and nested nulls are present values', () => {
  for (const value of [false, 0, '', [], {}, [null, false, 0], {nested: {value: null}, list: [2, 1]}]) {
    const wire = difference({present: false}, {present: true, value})
    assert.equal(validate(wire), true, JSON.stringify(validate.errors))
    assert.deepEqual(JSON.parse(JSON.stringify(wire)).after.value, value)
  }
})
test('presence envelopes reject ambiguous or additional members', () => {
  for (const invalid of [{}, {present: false, value: null}, {present: true}, {present: 0}, {present: 'false'}, {present: null}, {present: true, value: null, hidden: 'extra'}, {present: false, hidden: 'extra'}]) {
    assert.equal(validate(difference(invalid, {present: false})), false)
    assert.equal(validate(difference({present: false}, invalid)), false)
  }
})
test('RFC 6901 escaping remains exact; URI fragments and malformed tilde escapes are refused', () => {
  for (const pointer of ['', '/', '/a~0b/c~1d', '/日本語/0', '/a b']) assert.equal(validate(difference({present: false}, {present: true, value: 0}, pointer)), true)
  for (const pointer of ['value', '#/value', '/~', '/~2', '/a~01~3']) assert.equal(validate(difference({present: false}, {present: false}, pointer)), false)
})
test('the field-change boundary is closed and requires both sides and its pointer', () => {
  const good = difference({present: false}, {present: true, value: null})
  for (const key of ['before', 'after', 'pointer']) {
    const invalid = structuredClone(good)
    delete invalid[key]
    assert.equal(validate(invalid), false)
  }
  assert.equal(validate({...good, rawSnapshot: {hidden: 'extra'}}), false)
  for (const value of [NaN, Infinity, -Infinity]) assert.equal(validate(difference({present: false}, {present: true, value})), false)
})
