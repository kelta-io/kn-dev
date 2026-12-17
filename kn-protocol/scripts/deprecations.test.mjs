// Kn-dev spec p10/15 R26-R29: the deprecation lint and the app-profile docs' links.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { deprecations, removalsBeforeSunset, sunsetOk, surface } from './app-surface.mjs'

const here = dirname(fileURLToPath(import.meta.url))
const read = (path) => readFileSync(join(here, '..', path), 'utf8')

test('sunset is 180 days after, removal waits for sunset (R27)', () => {
  assert.equal(sunsetOk('2027-01-01', '2027-06-30'), true) // 180 days
  assert.equal(sunsetOk('2027-01-01', '2027-06-29'), false) // 179 days
  const previous = { operations: [{ operationId: 'oldCall', sunset: '2027-06-30' }] }
  assert.deepEqual(removalsBeforeSunset(previous, { operations: [] }, '2027-03-01'), ['oldCall'])
  assert.deepEqual(removalsBeforeSunset(previous, { operations: [] }, '2027-07-01'), [])
  assert.deepEqual(removalsBeforeSunset(previous, previous, '2027-03-01'), [])
})

test('a deprecated operation needs a sunset date and a real replacement (R27)', () => {
  const op = (extra) => ({ file: 'f.yaml', method: 'GET', path: '/api/old', op: { operationId: 'oldCall', deprecated: true, ...extra } })
  assert.throws(() => deprecations([op({})]), /x-kn-sunset/)
  assert.throws(() => deprecations([op({ 'x-kn-sunset': '2027-06-30', 'x-kn-replaced-by': 'nope' })]), /no operation/)
  const next = { file: 'f.yaml', method: 'GET', path: '/api/new', op: { operationId: 'newCall' } }
  const [entry] = deprecations([op({ 'x-kn-sunset': '2027-06-30', 'x-kn-replaced-by': 'newCall' }), next]).operations
  assert.deepEqual(entry, {
    method: 'GET',
    path: '/api/old',
    operationId: 'oldCall',
    sunset: '2027-06-30',
    replacedBy: { operationId: 'newCall', path: '/api/new' },
  })
})

test('the app surface lists the tagged operations, the codes and the major (R20 c, R29)', () => {
  const ops = [
    { file: 'a.yaml', method: 'GET', path: '/api/me', op: { operationId: 'getMe', summary: 'Me. More.', 'x-kn-app-surface': true } },
    { file: 'a.yaml', method: 'GET', path: '/api/x', op: { operationId: 'getX' } },
  ]
  const out = surface(ops, 2, ['NOT_FOUND'])
  assert.deepEqual(out.operations.map((o) => o.operationId), ['getMe'])
  assert.equal(out.contractMajor, 2)
  assert.deepEqual(out.errorCodes, ['NOT_FOUND'])
})

test('app_profile_policy_is_linked_from_readme (R26)', () => {
  const readme = read('README.md')
  assert.match(readme, /docs\/app-profile\.md/)
  const profile = read('docs/app-profile.md')
  for (const rule of ['R26', 'R27', 'R28', 'R29']) assert.match(profile, new RegExp(rule))
})

test('every app-profile section names its test (R31)', () => {
  const sections = read('docs/app-profile.md').split(/^## /m).slice(1)
  assert.ok(sections.length >= 9)
  for (const section of sections) assert.match(section, /Test:/, section.split('\n')[0])
})
