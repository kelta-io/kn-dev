#!/usr/bin/env node
// The tree surface report (kn-dev spec p9/04 R7): what a credential bound below the tenant's
// root may call. It reads
//
//   generated/tree-operations.json          every tagged operation (scripts/jsonapi-lint.mjs, R6)
//   generated/system-collection-trees.json  every system collection's treeScope (core-model's
//                                           test `package::tests::system_collection_agents_are_generated`, R8)
//   schemas/tree/tree-state.json            enforcingOwners, selfVerifying, pendingSlices (R5)
//
// and writes kn-dev's reports/tree-parity.md. `--check` fails when the report is stale and runs
// R3a's registry check: every operation that is not `public` must sit behind a registry route
// of its owner that the edge verifies (not `auth: public`), unless `selfVerifying` lists it. The
// registry is kn-core's metadata/system/routes.json, each modules/*/package/routes.json and each
// in-tree module's module-routes.json as core derives it (scripts/module-routes.mjs `compile`).
//
//   node scripts/tree-parity.mjs           # writes the report
//   node scripts/tree-parity.mjs --check   # fails on a stale report or an R3a problem

import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { compile } from './module-routes.mjs'

export const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const OPERATIONS = join(root, 'generated/tree-operations.json')
export const COLLECTIONS = join(root, 'generated/system-collection-trees.json')
export const STATE = join(root, 'schemas/tree/tree-state.json')
export const REPORT = join(root, '../reports/tree-parity.md')
export const CORE_ROUTES = join(root, '../kn-core/metadata/system/routes.json')
export const MODULES = join(root, 'modules')

const SCOPES = ['reach', 'self', 'subtree-admin', 'root-only', 'public']
const METHOD_ORDER = ['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE']
const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0)
const cell = (text) => String(text ?? '').replace(/\|/g, '\\|').replace(/\n/g, ' ')
const read = (path) => JSON.parse(readFileSync(path, 'utf8'))

/** A placeholder segment for an entry's `{name}`: only a registry `*` or `**` matches it. */
const PARAM = Symbol('param')

/** An entry pattern's segments, `{name}` as PARAM (`/` is no segment). */
export const entrySegments = (pattern) =>
  pattern === '/' ? [] : pattern.slice(1).split('/').map((s) => (/^\{[^}]+\}$/.test(s) ? PARAM : s))

/** A registry path as `{segments: (string|null)[], rest}`, `null` for `*` (kn-routes `Pattern`). */
export function registryPattern(path) {
  if (path === '/') return { segments: [], rest: false }
  const parts = path.slice(1).split('/')
  const rest = parts.at(-1) === '**'
  return { segments: (rest ? parts.slice(0, -1) : parts).map((p) => (p === '*' ? null : p)), rest }
}

/** kn-routes `Pattern::matches` over an entry's segments. */
function matches(pattern, segments) {
  if (segments.length < pattern.segments.length) return false
  if (!pattern.rest && segments.length !== pattern.segments.length) return false
  return pattern.segments.every((s, i) => (s === null ? true : s === segments[i]))
}

const literalCount = (pattern) => pattern.segments.filter((s) => s !== null).length

/** kn-routes `Pattern::specificity`: more literal segments, then no `**` over `**`. */
const moreSpecific = (a, b) => literalCount(a) - literalCount(b) || (a.rest ? 0 : 1) - (b.rest ? 0 : 1)

/**
 * The registry route of `owner` an entry lands on (spec p1/10 → Matching 5), or undefined. A
 * route without `methods` takes every method; `HEAD` is allowed where the route lists it.
 */
export function routeOf(routes, entry) {
  const segments = entrySegments(entry.pattern)
  let best
  for (const route of routes) {
    if (route.owner !== entry.owner || route.base !== entry.base || route.tenant !== entry.tenant) continue
    if (route.methods && !route.methods.includes(entry.method)) continue
    const pattern = registryPattern(route.path)
    if (!matches(pattern, segments)) continue
    if (!best || moreSpecific(pattern, best.pattern) > 0) best = { route, pattern }
  }
  return best?.route
}

const isSelfVerifying = (state, entry) =>
  state.selfVerifying.some((s) => s.owner === entry.owner && s.method === entry.method && s.pattern === entry.pattern)

/**
 * R3a: each entry that is not `public` against its owner's registry routes. A problem for no
 * route at all, and for a most specific route that is `auth: public` unless `selfVerifying`
 * lists the entry. A listed entry that is not on a public route is a problem too: the list
 * holds exceptions only.
 */
export function registryProblems({ operations, routes, state }) {
  const out = []
  for (const entry of operations) {
    if (entry.tree.scope === 'public') continue
    const at = `${entry.owner} ${entry.method} ${entry.base === 'issuer' ? '{issuer}' : ''}${entry.tenant ? '/{slug}' : ''}${entry.pattern} (${entry.operationId})`
    const route = routeOf(routes, entry)
    const listed = isSelfVerifying(state, entry)
    if (!route) out.push(`${at}: no registry route of ${entry.owner} serves it`)
    else if (route.auth === 'public' && !listed)
      out.push(`${at}: lands on ${route.id}, auth public: the edge verifies no binding there (tag it public or add a route that is not public)`)
    else if (route.auth !== 'public' && listed)
      out.push(`${at}: listed in selfVerifying but ${route.id} is auth ${route.auth}: remove it from the list`)
  }
  for (const s of state.selfVerifying) {
    if (!operations.some((e) => e.owner === s.owner && e.method === s.method && e.pattern === s.pattern))
      out.push(`selfVerifying ${s.owner} ${s.method} ${s.pattern} names no operation`)
  }
  return out
}

/** Every registry route with its owner: core's, the packages' and the in-tree modules' derived ones. */
export function registry({ coreRoutes = CORE_ROUTES, modules = MODULES } = {}) {
  const withOwner = (file) => file.routes.map((r) => ({ ...r, owner: r.owner ?? file.owner }))
  const routes = [...withOwner(read(coreRoutes))]
  for (const id of readdirSync(modules).sort()) {
    const pkg = join(modules, id, 'package')
    if (existsSync(join(pkg, 'routes.json'))) routes.push(...withOwner(read(join(pkg, 'routes.json'))))
    if (existsSync(join(pkg, 'module-routes.json'))) routes.push(...compile(id, read(join(pkg, 'module-routes.json'))))
  }
  return routes
}

const fileOrder = (a, b) =>
  cmp(a.owner, b.owner) ||
  cmp(a.file, b.file) ||
  cmp(a.pattern, b.pattern) ||
  METHOD_ORDER.indexOf(a.method) - METHOD_ORDER.indexOf(b.method)

const where = (e) => `${e.base === 'issuer' ? '{issuer}' : ''}${e.tenant ? '/{slug}' : ''}${e.pattern}`

/** The report's Markdown. */
export function report({ operations, collections, state }) {
  const ops = [...operations].sort(fileOrder)
  const owners = [...new Set(ops.map((o) => o.owner))].sort()
  const count = (list, scope) => list.filter((o) => o.tree.scope === scope).length
  const lines = [
    '# Tree surface',
    '',
    'Generated by `kn-protocol/scripts/tree-parity.mjs` from `generated/tree-operations.json`,',
    '`generated/system-collection-trees.json` and `schemas/tree/tree-state.json` (kn-dev spec p9/04 R7).',
    'Do not edit.',
    '',
    'A credential bound at the tenant root reaches every operation. One bound below it reaches only',
    'the `reach`, `self` and `subtree-admin` operations: the edge and core refuse the rest with',
    '`403 ORG_NODE_NOT_ENFORCED` before the owner sees the request.',
    '',
    `Owners that enforce the reach themselves: ${state.enforcingOwners.map((o) => `\`${o}\``).join(', ')}.`,
    '',
    '## Counts',
    '',
    `| Owner | ${SCOPES.join(' | ')} | Total |`,
    `|---|${SCOPES.map(() => '---:').join('|')}|---:|`,
    ...owners.map((owner) => {
      const own = ops.filter((o) => o.owner === owner)
      return `| ${owner} | ${SCOPES.map((s) => count(own, s)).join(' | ')} | ${own.length} |`
    }),
    `| **All** | ${SCOPES.map((s) => `**${count(ops, s)}**`).join(' | ')} | **${ops.length}** |`,
    '',
    '## What a non-root binding reaches today',
    '',
    `${count(ops, 'reach')} \`reach\` operations (on collections whose \`treeScope\` is not \`root\`: ` +
      `${collections.filter((c) => c.treeScope !== 'root').length} of ${collections.length} system collections, and every user collection), ` +
      `${count(ops, 'self')} \`self\` operations and ${count(ops, 'subtree-admin')} \`subtree-admin\` operations.`,
    '',
    '## Pending, by slice',
    '',
    'The operations each slice is to open. A slice that opens none of them retags each with its reason.',
    '',
  ]
  for (const slice of state.pendingSlices) {
    const due = ops.filter((o) => o.tree.until === slice)
    lines.push(`### ${slice} (${due.length})`, '')
    if (due.length === 0) lines.push('None.', '')
    else lines.push('| Owner | Method | Path | Operation |', '|---|---|---|---|', ...due.map((o) => `| ${o.owner} | ${o.method} | \`${cell(where(o))}\` | ${o.operationId} |`), '')
  }
  lines.push('## Operations, by owner and file', '')
  for (const owner of owners) {
    lines.push(`### ${owner}`, '')
    const own = ops.filter((o) => o.owner === owner)
    for (const file of [...new Set(own.map((o) => o.file))]) {
      lines.push(`#### \`${file}\``, '', '| Method | Path | Operation | Scope | Until |', '|---|---|---|---|---|')
      for (const o of own.filter((x) => x.file === file)) {
        lines.push(`| ${o.method} | \`${cell(where(o))}\` | ${o.operationId} | ${o.tree.scope} | ${o.tree.until ?? ''} |`)
      }
      lines.push('')
    }
  }
  lines.push(
    '## System collections',
    '',
    'A `reach` records operation reaches a collection only when its `treeScope` is not `root` (kn-dev spec p9/03 R13).',
    '',
    '| Collection | treeScope | treeReads |',
    '|---|---|---|',
    ...[...collections].sort((a, b) => cmp(a.name, b.name)).map((c) => `| ${c.name} | ${c.treeScope} | ${c.treeReads ?? ''} |`),
    '',
  )
  return lines.join('\n')
}

const defaults = () => ({ operations: read(OPERATIONS).operations, collections: read(COLLECTIONS).collections, state: read(STATE) })

/** The report's text, by path. */
export function outputs(input = defaults()) {
  return new Map([[REPORT, report(input)]])
}

/** The outputs that differ from their committed text, as paths relative to kn-protocol. */
export function stale(files = outputs(), current = (p) => (existsSync(p) ? readFileSync(p, 'utf8') : '')) {
  return [...files].filter(([p, text]) => current(p) !== text).map(([p]) => relative(root, p))
}

function main() {
  const input = defaults()
  const files = outputs(input)
  if (process.argv.includes('--check')) {
    const problems = registryProblems({ ...input, routes: registry() })
    for (const p of problems) console.error(`FAIL R3a ${p}`)
    const paths = stale(files)
    for (const p of paths) console.error(`FAIL ${p} is stale: run node scripts/tree-parity.mjs`)
    if (problems.length > 0 || paths.length > 0) process.exit(1)
    console.log(`ok: reports/tree-parity.md is current; ${input.operations.filter((o) => o.tree.scope !== 'public').length} non-public operations sit behind verified routes`)
  } else {
    for (const [p, text] of files) {
      mkdirSync(dirname(p), { recursive: true })
      writeFileSync(p, text)
      console.log(`wrote ${relative(root, p)}`)
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) main()
