// kn-dev spec p4/08 C12: the module surface's sort and version rules (scripts/module-surface.mjs).
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import { FILE, surfaceProblems } from './module-surface.mjs'

const base = { formatVersion: 1, specifiers: { react: { version: '1.0.0', exports: ['useMemo', 'useState'] } } }
const withEntry = (entry) => ({ formatVersion: 1, specifiers: { react: entry } })

test('the committed surface follows its rules', () => {
  const doc = JSON.parse(readFileSync(new URL(`../${FILE}`, import.meta.url), 'utf8'))
  assert.deepEqual(surfaceProblems(doc), [])
})

test('an unchanged surface passes', () => {
  assert.deepEqual(surfaceProblems(base, base), [])
})

test('an added name needs a higher minor', () => {
  assert.equal(surfaceProblems(withEntry({ version: '1.0.0', exports: ['useId', 'useMemo', 'useState'] }), base).length, 1)
  assert.equal(surfaceProblems(withEntry({ version: '1.0.1', exports: ['useId', 'useMemo', 'useState'] }), base).length, 1)
  assert.deepEqual(surfaceProblems(withEntry({ version: '1.1.0', exports: ['useId', 'useMemo', 'useState'] }), base), [])
  assert.deepEqual(surfaceProblems(withEntry({ version: '2.0.0', exports: ['useId', 'useMemo', 'useState'] }), base), [])
})

test('a removed name needs a higher major', () => {
  assert.equal(surfaceProblems(withEntry({ version: '1.1.0', exports: ['useState'] }), base).length, 1)
  assert.deepEqual(surfaceProblems(withEntry({ version: '2.0.0', exports: ['useState'] }), base), [])
})

test('a version never goes down, a removed specifier fails, a new one starts at 1.0.0', () => {
  assert.equal(surfaceProblems(withEntry({ version: '0.9.0', exports: ['useMemo', 'useState'] }), base).length, 1)
  assert.equal(surfaceProblems({ formatVersion: 1, specifiers: { zod: { version: '1.0.0', exports: ['z'] } } }, base).length, 1)
  const added = { formatVersion: 1, specifiers: { ...base.specifiers, zod: { version: '1.2.0', exports: ['z'] } } }
  assert.equal(surfaceProblems(added, base).length, 1)
})

test('keys and names are sorted by code point', () => {
  assert.equal(surfaceProblems(withEntry({ version: '1.0.0', exports: ['useState', 'useMemo'] })).length, 1)
  const unsorted = { formatVersion: 1, specifiers: { zod: base.specifiers.react, react: base.specifiers.react } }
  assert.equal(surfaceProblems(unsorted).length, 1)
})
