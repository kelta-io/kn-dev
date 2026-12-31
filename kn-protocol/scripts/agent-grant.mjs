#!/usr/bin/env node
// kn-mcp's generated delegated grant (kn-dev spec p8/06 R2). It reads:
//
//   generated/agent-surface.json            every operation's tag (scripts/agent-surface.mjs)
//   generated/system-collection-agents.json every system collection's `agent` and `readPermission`
//   the permission catalog                  core's (the examples of schemas/metadata/package.v1)
//                                           then each modules/*/package/records/permissions.json
//
// and writes into modules/kn-mcp/kn-module.json:
//
//   permissions.delegated.objects         `read` on each system collection with `agent.read: true`
//                                         whose readPermission the grant can meet, by name
//   permissions.delegated.system          the hand-written tools' grants (HAND_GRANTS) plus each
//                                         delegationGrantable permission a read or a gate needs
//   permissions.delegated.readOnlySystem  each delegationReadable permission a read or a gate needs
//   permissions.delegated.moduleRoutes    the delegatedCallers routes the module-route reads use
//
// Meeting an any-of list (a collection's readPermission, or an operation's one-name gate):
//   1. empty, or a member already in system (or readOnlySystem), or API_ACCESS, which always holds
//      and which no manifest may list (spec p4/02 C15a): nothing is added;
//   2. else the first delegationGrantable member, in catalog order, joins system;
//   3. else the first delegationReadable member, in catalog order, joins readOnlySystem;
//   4. else nothing: the collection or operation is reported "not reachable by delegation".
// Collections come first, by name; then the `toolset: admin` operations of tier read or plan, in
// surface order; then the operations behind a module route (`/{tenantSlug}/modules/<id>`, spec
// p8/05 C9 and p8/06 R7, Craig 2026-12-08): each one of tier read in any toolset must be the `GET`
// of a route of that module's package (modules/<id>/package/module-routes.json, its path with each
// `{param}` read as `*`) that declares `delegatedCallers: true`. Its route key joins
//
//   permissions.delegated.moduleRoutes    `{module, routes}`, by module, its keys sorted
//
// and its gate permission is met as above, so the delegation side holds it (core decides the
// route's permission two-sided). One without such a route is reported "not reachable by
// delegation". `userCollections`, `directActions` and every other member of the manifest stay as
// they are.
//
//   node scripts/agent-grant.mjs           # writes the manifest, prints the unreachable list
//   node scripts/agent-grant.mjs --check   # fails when the committed manifest is stale

import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

export const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const SURFACE = join(root, 'generated/agent-surface.json')
export const COLLECTIONS = join(root, 'generated/system-collection-agents.json')
export const MANIFEST = join(root, 'modules/kn-mcp/kn-module.json')
const CORE_PACKAGE = join(root, 'schemas/metadata/package.v1.schema.json')

/**
 * The system grants kn-mcp's hand-written tools need, which no tag names: the config tools
 * (spec p5/15 C1), the flow tools (p5/16) and document generation (p8/05 C10), and the report tools'
 * gates (p11/01 R45, p11/02 R44). A new one is named in its spec first.
 */
export const HAND_GRANTS = [
  'VIEW_SETUP',
  'CUSTOMIZE_APPLICATION',
  'MANAGE_WORKFLOWS',
  'GENERATE_DOCUMENTS',
  'CREATE_REPORTS',
  'SHARE_REPORTS',
]

/** The toolset whose operations the grant covers (spec p8/06 §1). */
export const TOOLSET = 'admin'

const read = (path) => JSON.parse(readFileSync(path, 'utf8'))
const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0)

/**
 * The permission catalog in catalog order: core's rows, then each module's (by module id), each
 * `{name, grantable, readable}` (`delegationGrantable` defaults to true, `delegationReadable` to
 * false, as the catalog's fields do).
 */
export function catalog() {
  const rows = []
  const core = read(CORE_PACKAGE)
  for (const example of core.examples ?? []) {
    if (example?.collection === 'permissions') rows.push(...(example.records ?? []))
  }
  const modules = join(root, 'modules')
  for (const id of existsSync(modules) ? readdirSync(modules).sort() : []) {
    const file = join(modules, id, 'package/records/permissions.json')
    if (!existsSync(file)) continue
    const doc = read(file)
    rows.push(...(Array.isArray(doc) ? doc : (doc.records ?? [])))
  }
  return rows.map((r) => ({ name: r.name, grantable: r.delegationGrantable !== false, readable: r.delegationReadable === true }))
}

/** Whether an operation is served behind a module route (`/{tenantSlug}/modules/<id>`). */
const moduleRoute = (op) => /\/modules\//.test(op.server ?? '') || /^\/modules\//.test(op.path ?? '')

/** The module id of an operation behind a module route, from its server. */
const moduleOf = (op) => /\/modules\/([a-z][a-z0-9-]*)$/.exec(op.server ?? '')?.[1]

/** Each module package's `module-routes.json` routes, by module id (absent: none). */
export function moduleRoutesFiles() {
  const out = {}
  const modules = join(root, 'modules')
  for (const id of existsSync(modules) ? readdirSync(modules).sort() : []) {
    const file = join(modules, id, 'package/module-routes.json')
    if (existsSync(file)) out[id] = read(file).routes ?? []
  }
  return out
}

/**
 * The route key that serves `op` and admits a delegated caller: the route of its module whose
 * path is the operation's with each `{param}` as `*`, whose methods hold the operation's, which
 * declares `delegatedCallers`, and the operation is a `GET`. `undefined` otherwise.
 */
export function delegatedRouteKey(op, routesByModule) {
  const module = moduleOf(op)
  if (!module || op.method !== 'GET') return undefined
  const path = (op.path ?? '').replace(/\{[^}]+\}/g, '*')
  const route = (routesByModule[module] ?? []).find(
    (r) => r.path === path && (r.methods ?? []).includes('GET') && r.delegatedCallers === true,
  )
  return route?.key
}

/**
 * The grant from the inputs: `{system, readOnlySystem, objects, unreachable}`. `objects` keeps an
 * existing entry's other actions (`current` is the manifest's current `objects`).
 */
export function grant({ operations, collections, permissions, current = [], routes = {} }) {
  const order = new Map(permissions.map((p, i) => [p.name, i]))
  const byName = new Map(permissions.map((p) => [p.name, p]))
  const system = [...HAND_GRANTS]
  const readOnlySystem = []
  const unreachable = []
  /** Meets an any-of list: true when the grant reaches it, adding what it needs. */
  const meet = (names) => {
    if (!names || names.length === 0) return true
    if (names.some((n) => n === 'API_ACCESS' || system.includes(n) || readOnlySystem.includes(n))) return true
    const sorted = [...names].filter((n) => byName.has(n)).sort((a, b) => order.get(a) - order.get(b))
    const grantable = sorted.find((n) => byName.get(n).grantable)
    if (grantable) {
      system.push(grantable)
      return true
    }
    const readable = sorted.find((n) => byName.get(n).readable)
    if (readable) {
      readOnlySystem.push(readable)
      return true
    }
    return false
  }
  const reads = []
  for (const c of [...collections].sort((a, b) => cmp(a.name, b.name))) {
    if (c.agent?.read !== true) continue
    if (meet(c.readPermission)) reads.push(c.name)
    else unreachable.push({ kind: 'collection', name: c.name, needs: c.readPermission })
  }
  for (const op of operations) {
    if (op.toolset !== TOOLSET || !['read', 'plan'].includes(op.tier) || moduleRoute(op)) continue
    const needed = op.gate && typeof op.gate === 'object' ? op.gate.system : undefined
    if (needed === undefined) continue
    if (!meet([needed])) unreachable.push({ kind: 'operation', name: op.operationId, needs: [needed] })
  }
  const keys = new Map()
  for (const op of operations) {
    if (!moduleRoute(op) || op.tier !== 'read' || !op.toolset) continue
    const needed = op.gate && typeof op.gate === 'object' ? op.gate.system : undefined
    const key = delegatedRouteKey(op, routes)
    if (key === undefined) {
      unreachable.push({ kind: 'operation', name: op.operationId, needs: ['a delegatedCallers GET route'] })
      continue
    }
    if (needed !== undefined && !meet([needed])) {
      unreachable.push({ kind: 'operation', name: op.operationId, needs: [needed] })
      continue
    }
    const module = moduleOf(op)
    if (!keys.has(module)) keys.set(module, new Set())
    keys.get(module).add(key)
  }
  const moduleRoutes = [...keys.keys()]
    .sort(cmp)
    .map((module) => ({ module, routes: [...keys.get(module)].sort(cmp) }))
  const kept = new Map(current.map((o) => [o.collection, o.actions ?? []]))
  const objects = reads.map((name) => {
    const others = (kept.get(name) ?? []).filter((a) => a !== 'read')
    return { collection: name, actions: ['read', ...others] }
  })
  return { system, readOnlySystem, objects, moduleRoutes, unreachable }
}

/** The manifest with the grant written into it; every other member as it was. */
export function manifestWith(manifest, g) {
  const next = structuredClone(manifest)
  const delegated = (next.permissions ??= {}).delegated ?? {}
  const { system: _s, readOnlySystem: _r, objects: _o, moduleRoutes: _m, ...rest } = delegated
  const out = { system: g.system }
  if (g.readOnlySystem.length > 0) out.readOnlySystem = g.readOnlySystem
  if ((g.moduleRoutes ?? []).length > 0) out.moduleRoutes = g.moduleRoutes
  out.objects = g.objects
  next.permissions.delegated = { ...out, ...rest }
  return next
}

const defaults = () => {
  const manifest = read(MANIFEST)
  return {
    operations: read(SURFACE).operations,
    collections: read(COLLECTIONS).collections,
    permissions: catalog(),
    routes: moduleRoutesFiles(),
    manifest,
  }
}

/** `{text, grant}`: the manifest's new text and the grant it holds. */
export function output(input = defaults()) {
  const g = grant({ ...input, current: input.manifest.permissions?.delegated?.objects ?? [] })
  return { text: `${JSON.stringify(manifestWith(input.manifest, g), null, 2)}\n`, grant: g }
}

/** Whether `text` differs from the committed manifest. */
export const stale = (text, current = () => readFileSync(MANIFEST, 'utf8')) => current() !== text

function main() {
  const { text, grant: g } = output()
  for (const u of g.unreachable) console.log(`not reachable by delegation: ${u.kind} ${u.name} (needs ${u.needs.join(' or ')})`)
  if (process.argv.includes('--check')) {
    if (stale(text)) {
      console.error(`FAIL ${relative(root, MANIFEST)} is stale: run node scripts/agent-grant.mjs`)
      process.exit(1)
    }
    console.log(`ok: ${relative(root, MANIFEST)}'s delegated grant is current`)
  } else {
    writeFileSync(MANIFEST, text)
    console.log(`wrote ${relative(root, MANIFEST)}`)
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) main()
