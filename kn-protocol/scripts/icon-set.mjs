#!/usr/bin/env node
// The icon set (spec p8/14 R1–R3): `ui/icons/icon-set.json` is the one list of icon names every
// renderer draws and kn-core checks on write. It is generated from the pinned `lucide-static`
// (the same version as `@kn/ui`'s `lucide-react`) and `flag-icons`.
//
//   node scripts/icon-set.mjs          write ui/icons/icon-set.json
//   node scripts/icon-set.mjs --check  fail when the committed file drifts from the packages
//
// The set only grows (R2): a name or alias of the committed file that a Lucide upgrade drops stays
// as an alias, of the committed alias's target when that still exists, else of `square`. Edit that
// alias in the committed file to point at the successor; the next run keeps the edit.
import { readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..')
export const ICON_SET_PATH = join(ROOT, 'ui/icons/icon-set.json')
/** The names alone (every name, alias and `flag:<code>`), for the checks that need no tags. */
export const ICON_NAMES_PATH = join(ROOT, 'ui/icons/icon-names.json')
export const DEFAULT_ICON = 'square'
/** R3's grammar and p2/22's length limit. */
export const ICON_NAME = /^(?:[a-z0-9]+(?:-[a-z0-9]+)*|flag:[a-z]{2})$/
export const ICON_NAME_MAX = 50

const require = createRequire(import.meta.url)

/** The directory of an installed package. */
export function packageDir(name) {
  return dirname(require.resolve(`${name}/package.json`))
}

/** Lucide's own kebab → Pascal rule (`arrow-down-0-1` → `ArrowDown01`). */
export function pascal(name) {
  return name
    .split('-')
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join('')
}

/** Read lucide-static: its version, each icon's tags, and each alias's target. */
export function readLucide(dir) {
  const version = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8')).version
  const tags = JSON.parse(readFileSync(join(dir, 'tags.json'), 'utf8'))
  const names = new Set(Object.keys(tags))
  // `export { default as Home, default as House } from './icons/house.mjs';`
  const index = readFileSync(join(dir, 'dist/esm/lucide-static.mjs'), 'utf8')
  const targetOfPascal = new Map()
  for (const match of index.matchAll(/export \{([^}]*)\} from '\.\/icons\/([a-z0-9-]+)\.mjs'/g)) {
    for (const binding of match[1].matchAll(/default as (\w+)/g)) targetOfPascal.set(binding[1], match[2])
  }
  const aliases = {}
  for (const file of readdirSync(join(dir, 'icons'))) {
    if (!file.endsWith('.svg')) continue
    const name = file.slice(0, -'.svg'.length)
    if (names.has(name)) continue
    const target = targetOfPascal.get(pascal(name))
    if (target === undefined || !names.has(target)) throw new Error(`lucide-static: no target for the alias ${name}`)
    aliases[name] = target
  }
  return { version, tags, aliases }
}

/** Read flag-icons: the ISO 3166-1 alpha-2 codes that have a 4:3 SVG. */
export function readFlags(dir) {
  const version = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8')).version
  const countries = JSON.parse(readFileSync(join(dir, 'country.json'), 'utf8'))
  const drawn = new Set(readdirSync(join(dir, 'flags/4x3')).map((file) => file.replace(/\.svg$/, '')))
  const flags = countries
    .filter((country) => country.iso === true && /^[a-z]{2}$/.test(country.code) && drawn.has(country.code))
    .map((country) => country.code)
    .sort()
  return { version, flags }
}

/** Every name and alias a set resolves. */
export function resolvable(set) {
  return new Set([...set.icons.map((icon) => icon.name), ...Object.keys(set.aliases)])
}

/** R2: the committed names and aliases the next set no longer resolves (empty when the set only grew). */
export function droppedNames(committed, next) {
  const kept = resolvable(next)
  const missing = [...resolvable(committed)].filter((name) => !kept.has(name))
  for (const code of committed.flags) if (!next.flags.includes(code)) missing.push(`flag:${code}`)
  return missing.sort()
}

/** Build the set; `committed` (the current file, or null) carries dropped names forward (R2). */
export function buildIconSet(lucide, flagIcons, committed) {
  const icons = Object.keys(lucide.tags)
    .sort()
    .map((name) => ({ name, tags: [...lucide.tags[name]] }))
  const names = new Set(icons.map((icon) => icon.name))
  const aliases = { ...lucide.aliases }
  if (committed !== null) {
    for (const old of resolvable(committed)) {
      if (names.has(old) || Object.hasOwn(aliases, old)) continue
      const previous = committed.aliases[old]
      aliases[old] = previous !== undefined && names.has(previous) ? previous : DEFAULT_ICON
    }
  }
  const flags = [...new Set([...flagIcons.flags, ...(committed?.flags ?? [])])].sort()
  return {
    lucide: lucide.version,
    flagIcons: flagIcons.version,
    icons,
    aliases: Object.fromEntries(Object.entries(aliases).sort(([a], [b]) => (a < b ? -1 : 1))),
    flags,
  }
}

/** R3: a name the set accepts. */
export function isValidIcon(set, name) {
  if (typeof name !== 'string' || name.length > ICON_NAME_MAX || !ICON_NAME.test(name)) return false
  if (name.startsWith('flag:')) return set.flags.includes(name.slice('flag:'.length))
  return set.icons.some((icon) => icon.name === name) || Object.hasOwn(set.aliases, name)
}

/** One icon or alias per line, so an upgrade's diff reads as the names it adds. */
export function serialize(set) {
  const lines = ['{']
  lines.push(`  "$comment": "Generated by kn-protocol/scripts/icon-set.mjs from lucide-static and flag-icons (spec p8/14 R1). Do not edit by hand, except an alias's target (R2).",`)
  lines.push(`  "lucide": ${JSON.stringify(set.lucide)},`)
  lines.push(`  "flagIcons": ${JSON.stringify(set.flagIcons)},`)
  lines.push('  "icons": [')
  set.icons.forEach((icon, i) => {
    lines.push(`    ${JSON.stringify(icon)}${i < set.icons.length - 1 ? ',' : ''}`)
  })
  lines.push('  ],')
  lines.push('  "aliases": {')
  const aliases = Object.entries(set.aliases)
  aliases.forEach(([alias, target], i) => {
    lines.push(`    ${JSON.stringify(alias)}: ${JSON.stringify(target)}${i < aliases.length - 1 ? ',' : ''}`)
  })
  lines.push('  },')
  lines.push(`  "flags": ${JSON.stringify(set.flags)}`)
  lines.push('}')
  return `${lines.join('\n')}\n`
}

/** `icon-names.json`: every valid name, sorted, one per line (the write checks and the view checks read it). */
export function serializeNames(set) {
  const names = [...resolvable(set), ...set.flags.map((code) => `flag:${code}`)].sort()
  const lines = ['{']
  lines.push(`  "$comment": "Generated by kn-protocol/scripts/icon-set.mjs: every valid icon name of icon-set.json (spec p8/14 R3). Do not edit.",`)
  lines.push('  "names": [')
  names.forEach((name, i) => lines.push(`    ${JSON.stringify(name)}${i < names.length - 1 ? ',' : ''}`))
  lines.push('  ]')
  lines.push('}')
  return `${lines.join('\n')}\n`
}

export function readCommitted(path = ICON_SET_PATH) {
  try {
    return JSON.parse(readFileSync(path, 'utf8'))
  } catch (error) {
    if (error.code === 'ENOENT') return null
    throw error
  }
}

function main() {
  const check = process.argv.includes('--check')
  const committed = readCommitted()
  const next = buildIconSet(readLucide(packageDir('lucide-static')), readFlags(packageDir('flag-icons')), committed)
  if (committed !== null) {
    const dropped = droppedNames(committed, next)
    if (dropped.length > 0) {
      console.error(`icon-set: the set only grows (spec p8/14 R2); missing: ${dropped.join(', ')}`)
      process.exit(1)
    }
  }
  const text = serialize(next)
  const names = serializeNames(next)
  if (check) {
    const namesNow = (() => {
      try {
        return readFileSync(ICON_NAMES_PATH, 'utf8')
      } catch {
        return null
      }
    })()
    if (committed === null || readFileSync(ICON_SET_PATH, 'utf8') !== text || namesNow !== names) {
      console.error('icon-set: ui/icons/icon-set.json or icon-names.json is stale; run `node scripts/icon-set.mjs`')
      process.exit(1)
    }
    console.log(`icon-set: ${next.icons.length} icons, ${Object.keys(next.aliases).length} aliases, ${next.flags.length} flags`)
    return
  }
  writeFileSync(ICON_SET_PATH, text)
  writeFileSync(ICON_NAMES_PATH, names)
  console.log(`icon-set: wrote ${next.icons.length} icons, ${Object.keys(next.aliases).length} aliases, ${next.flags.length} flags`)
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main()
