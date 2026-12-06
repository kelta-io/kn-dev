// Spec p8/14 R1–R3: the icon set is generated from the pinned packages and only grows.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import {
  buildIconSet,
  droppedNames,
  ICON_NAMES_PATH,
  ICON_SET_PATH,
  isValidIcon,
  packageDir,
  readCommitted,
  readFlags,
  readLucide,
  serialize,
  serializeNames,
} from './icon-set.mjs'

const lucide = readLucide(packageDir('lucide-static'))
const flags = readFlags(packageDir('flag-icons'))
const committed = readCommitted()

test('committed set matches the pinned packages', () => {
  assert.notEqual(committed, null)
  assert.equal(readFileSync(ICON_SET_PATH, 'utf8'), serialize(buildIconSet(lucide, flags, committed)))
  const valid = JSON.parse(readFileSync(ICON_NAMES_PATH, 'utf8')).names
  assert.equal(readFileSync(ICON_NAMES_PATH, 'utf8'), serializeNames(committed))
  for (const name of ['house', 'home', 'flag:de']) assert.ok(valid.includes(name), name)
  assert.ok(valid.every((name) => isValidIcon(committed, name)))
  // R1: the same Lucide version as @kn/ui's lucide-react.
  const ui = JSON.parse(readFileSync(new URL('../../kn-sdk-web/packages/ui/package.json', import.meta.url), 'utf8'))
  assert.equal(committed.lucide, ui.dependencies['lucide-react'])
  const names = committed.icons.map((icon) => icon.name)
  assert.deepEqual(names, names.toSorted())
  for (const [alias, target] of Object.entries(committed.aliases)) {
    assert.ok(names.includes(target), `${alias} → ${target}`)
    assert.ok(!names.includes(alias), `${alias} is both a name and an alias`)
  }
  for (const code of committed.flags) assert.match(code, /^[a-z]{2}$/)
})

test('a dropped name fails unless aliased', () => {
  const fresh = buildIconSet(lucide, flags, null)
  const { house: _house, ...tags } = lucide.tags
  const { home: _home, ...aliases } = lucide.aliases
  const upgraded = buildIconSet({ ...lucide, tags, aliases }, flags, null)
  assert.deepEqual(droppedNames(fresh, upgraded), ['home', 'house'])
  // Generated against the committed set, the dropped names stay as aliases (R2).
  const carried = buildIconSet({ ...lucide, tags, aliases }, flags, fresh)
  assert.deepEqual(droppedNames(fresh, carried), [])
  assert.equal(carried.aliases.house, 'square')
  // A committed alias whose target survives keeps its target.
  const edited = { ...fresh, aliases: { ...fresh.aliases, home: 'building' } }
  assert.equal(buildIconSet({ ...lucide, tags, aliases }, flags, edited).aliases.home, 'building')
})

test('a name is valid in icons, aliases or flags (R3)', () => {
  assert.equal(isValidIcon(committed, 'house'), true)
  assert.equal(isValidIcon(committed, 'home'), true)
  assert.equal(isValidIcon(committed, 'flag:de'), true)
  assert.equal(isValidIcon(committed, 'flag:zz'), false)
  assert.equal(isValidIcon(committed, 'flag:DE'), false)
  assert.equal(isValidIcon(committed, 'not-an-icon'), false)
  assert.equal(isValidIcon(committed, 'House'), false)
  assert.equal(isValidIcon(committed, 'a'.repeat(51)), false)
})
