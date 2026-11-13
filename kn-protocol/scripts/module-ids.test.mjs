// kn-dev spec p4/08 C24: the ids kn, core, shell, tenant and label are reserved for every source.
import assert from 'node:assert/strict'
import { test } from 'node:test'
import { RESERVED_IDS, SOURCES, sourceProblems } from './module-manifest.mjs'

test('every reserved id is refused for every source', () => {
  assert.deepEqual(RESERVED_IDS, ['core', 'kn', 'label', 'shell', 'tenant'])
  for (const id of RESERVED_IDS) {
    for (const source of SOURCES) {
      assert.deepEqual(sourceProblems({ id, tier: 'tenant' }, source), [{ code: 'MODULE_ID_RESERVED', pointer: '/id' }], `${id} ${source}`)
    }
  }
})

test('an id that only starts with a reserved one is not refused', () => {
  for (const id of ['kernel', 'cores', 'shells', 'tenants', 'labels']) {
    assert.deepEqual(sourceProblems({ id, tier: 'tenant' }, 'registered'), [], id)
  }
})
