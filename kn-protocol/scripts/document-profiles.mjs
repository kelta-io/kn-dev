// The profiles of the block tree (kn-dev spec p8/45 R25): writes each profile of
// schemas/documents/profiles.json as closed definitions into its target schema, from
// document-template.v1's own. A definition that holds blocks or inlines, directly or through
// another, is copied under the profile's prefix; any other is shared by `$ref`, or copied too where
// the profile says `selfContained` (a mail's schema is read where no document's is). A copy carries
// `x-kn-profile`, which is how the next run finds and replaces it.
//
//   node scripts/document-profiles.mjs [--check]
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

const root = join(import.meta.dirname, '..')
const read = (path) => JSON.parse(readFileSync(join(root, path), 'utf8'))
const LOCAL = '#/$defs/'

const refsOf = (node) => {
  if (Array.isArray(node)) return node.flatMap(refsOf)
  if (node === null || typeof node !== 'object') return []
  const own = typeof node.$ref === 'string' && node.$ref.startsWith(LOCAL) ? [node.$ref.slice(LOCAL.length)] : []
  return [...own, ...Object.values(node).flatMap(refsOf)]
}

/** The names of `defs` that hold a block or an inline, directly or through another. */
function treeDefinitions(defs) {
  const tree = new Set(['block', 'inline'])
  for (let grew = true; grew; ) {
    grew = false
    for (const [name, def] of Object.entries(defs)) {
      if (!tree.has(name) && refsOf(def).some((ref) => tree.has(ref))) {
        tree.add(name)
        grew = true
      }
    }
  }
  return tree
}

/** One profile's closed definitions, in the order they are written. */
export function definitionsOf(name, profile, source) {
  const defs = source.$defs
  const tree = treeDefinitions(defs)
  const own = { ...profile.ownBlocks, ...profile.ownInlines }
  const named = (def) => (profile.prefix ? profile.prefix + def[0].toUpperCase() + def.slice(1) : def)
  const dropped = new Map(Object.entries(profile.drop ?? {}))
  const narrowed = new Map(Object.entries(profile.narrow ?? {}))
  // What is copied: every definition of the tree, a leaf the profile changes, or all of them.
  const copied = (def) => profile.selfContained || tree.has(def) || dropped.has(def) || narrowed.has(def)
  const rewrite = (node) => {
    if (Array.isArray(node)) return node.map(rewrite)
    if (node === null || typeof node !== 'object') return node
    return Object.fromEntries(
      Object.entries(node).map(([key, value]) => {
        if (key !== '$ref' || !value.startsWith(LOCAL)) return [key, rewrite(value)]
        const def = value.slice(LOCAL.length)
        return [key, copied(def) ? LOCAL + named(def) : `${source.$id}${LOCAL}${def}`]
      }),
    )
  }
  for (const def of [...profile.blocks, ...profile.inlines, ...dropped.keys(), ...narrowed.keys()]) {
    if (!defs[def]) throw new Error(`profile ${name}: document-template.v1 has no ${def}`)
  }
  const choice = (names, owned) => ({
    oneOf: [
      ...names.map((def) => ({ $ref: copied(def) ? LOCAL + named(def) : `${source.$id}${LOCAL}${def}` })),
      ...Object.keys(owned).map((def) => ({ $ref: LOCAL + named(def) })),
    ],
  })
  const out = {}
  const add = (def) => {
    const to = named(def)
    if (out[to]) return
    if (own[def]) {
      out[to] = { ...own[def] }
      return
    }
    if (def === 'block') out[to] = choice(profile.blocks, profile.ownBlocks)
    else if (def === 'inline') out[to] = choice(profile.inlines, profile.ownInlines)
    else {
      const copy = structuredClone(defs[def])
      for (const member of dropped.get(def) ?? []) {
        if (!copy.properties?.[member]) throw new Error(`profile ${name}: ${def} has no ${member}`)
        if (copy.required?.includes(member)) throw new Error(`profile ${name}: ${def} requires ${member}`)
        delete copy.properties[member]
      }
      for (const [member, limits] of Object.entries(narrowed.get(def) ?? {})) Object.assign(copy.properties[member], limits)
      out[to] = rewrite(copy)
    }
    // The two choices hold the profile's own list: what they name is added below.
    if (def !== 'block' && def !== 'inline') for (const ref of refsOf(defs[def])) if (copied(ref)) add(ref)
  }
  for (const def of ['blocks', 'block', ...profile.blocks, 'inlines', 'inline', ...profile.inlines]) if (copied(def)) add(def)
  for (const def of Object.keys(own)) add(def)
  return Object.fromEntries(Object.entries(out).map(([key, def]) => [key, { 'x-kn-profile': name, ...def }]))
}

/** Each target with its profile's definitions in place. */
export function outputs() {
  const { source, profiles } = read('schemas/documents/profiles.json')
  const template = read(source)
  return Object.entries(profiles).map(([name, profile]) => {
    const target = read(profile.target)
    const written = Object.entries(target.$defs).filter(([, def]) => !('x-kn-profile' in def))
    const made = definitionsOf(name, profile, template)
    for (const [def] of written) if (def in made) throw new Error(`${profile.target}: ${def} is written by hand and by the profile`)
    target.$defs = { ...Object.fromEntries(written), ...made }
    return { path: profile.target, text: `${JSON.stringify(target, null, 2)}\n` }
  })
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const check = process.argv.includes('--check')
  let stale = false
  for (const { path, text } of outputs()) {
    if (readFileSync(join(root, path), 'utf8') === text) continue
    if (check) {
      console.error(`${path} is not the output of scripts/document-profiles.mjs: run npm run generate`)
      stale = true
    } else writeFileSync(join(root, path), text)
  }
  if (stale) process.exit(1)
}
