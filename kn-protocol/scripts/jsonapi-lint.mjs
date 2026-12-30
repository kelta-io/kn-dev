#!/usr/bin/env node
// The JSON:API lint (kn-dev spec p2/40 → The lint). For every OpenAPI operation under `/api/**`
// and every operation tagged `x-kn-jsonapi: true` (kn-identity's two JSON:API routes) it checks
// the rules below. An operation under `/api/**` tagged `x-kn-jsonapi: false` serves a document
// another standard mandates instead (`x-kn-standard` names it: the module JWKS, RFC 7517, kn-dev
// spec p4/02 C6) and is neither linted nor listed:
//
//   media-type      request and response content types are `application/vnd.api+json` only;
//   no-content      a `204` or `304` has no content;
//   document        each response schema `$ref`s or `allOf`s `schemas/jsonapi/document.schema.json`'s
//                   `resourceDocument`, `collectionDocument`, `metaDocument` (a `202` only) or `errorDocument`, and every `4xx`/`5xx`
//                   response is the error document;
//   method          the method is `GET`, `POST`, `PATCH` or `DELETE`;
//   query-parameter every query parameter is a JSON:API family (`include`, `fields[TYPE]`, `sort`,
//                   `page[number]`, `page[size]`, `page[after]` (cursor pages), `filter[…]`) or an implementation parameter whose
//                   name has a character outside `a-z`;
//   caller          `x-kn-caller` is `member`, `admin`, `platform` or `public` (no credential: kn-identity's
//                   headless routes, kn-dev spec p5/11);
//   location        a `201` declares a `Location` header unless `x-kn-no-location` says why;
//   agent           `x-kn-agent` states the operation's agent path (kn-dev spec p8/04 R1–R5, R11):
//                   it validates against schemas/agent/agent-exposure.v1.schema.json; a `GET` is
//                   tier `read`, any other method `write` or `plan`, or `read` with a `detail`
//                   when a `POST` only computes and stores nothing; `records` is only on
//                   openapi/core/records.yaml and `config` only on openapi/core/config*.yaml and
//                   collections.yaml; a write in a security area (schemas/agent/security-areas.json)
//                   is not tier `write`; a tier needs a `gate` (`none`, a system permission of
//                   core's or a module's catalog, or a collection action; spec p8/05 C4), a
//                   `toolset` is one of schemas/agent/toolsets.json (C7), and `destructive` is
//                   only on tier `write`. `about` (spec p8/41 R13) is what the operation's tool
//                   says in place of its summary and description: an operation with a toolset
//                   needs one when those two are over 500 characters together or name our own
//                   documents, and it names none itself. The rule also covers every openapi/modules/*.yaml
//                   operation, which the other rules do not lint. A `plan` operation (kn-dev spec
//                   p8/06 R16) has no request or success-response member that is `writeOnly`,
//                   `x-kn-secret` or named in schemas/agent/secret-members.json, and every
//                   `id`/`…Id` uuid attribute of its request (outside a resource linkage) has
//                   `x-kn-ref`, so `kelta approve` can show the person what it targets.
//
//   tree            `x-kn-tree` states how the org tree applies to the operation (kn-dev spec p9/04
//                   R1–R5): every operation of openapi/core/, identity/ (but identity/internal.yaml),
//                   notify/ and modules/, JSON:API or not, and the channel `realtime` of
//                   asyncapi/realtime.v1.yaml carries it; it validates against
//                   schemas/tree/tree-tag.v1.schema.json; `x-kn-caller` `public` or `anonymous` is
//                   scope `public` and `public` takes no other caller (an operation without
//                   `x-kn-caller` is `public` or `self`); a `platform` caller and an `x-kn-agent`
//                   reason `module-principal` are `root-only`; `until` is only on `root-only` and
//                   names one of schemas/tree/tree-state.json's `pendingSlices`; `reach` and
//                   `subtree-admin` are only on an owner of its `enforcingOwners`.
//
// Then it writes generated/jsonapi-operations.json, the conformance suite's list of operations
// (kn-dev `acceptance/api/conformance/operations.json` vendors it), and
// generated/agent-operations.json, every tagged operation with its `agent` (the module-route
// files' too), which scripts/agent-surface.mjs reads, and generated/tree-operations.json, every
// operation of the rule `tree` with its owner, base, tenant, pattern and tag (spec p9/04 R6),
// which kn-edge and kn-core embed and scripts/tree-parity.mjs reads:
//
//   node scripts/jsonapi-lint.mjs           # lints and writes the files
//   node scripts/jsonapi-lint.mjs --check   # lints and fails when a committed file is stale
//
// A failure names the file, the path, the method and the rule.

import { existsSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import Ajv2020 from 'ajv/dist/2020.js'
import YAML from 'yaml'

export const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const OUT = join(root, 'generated/jsonapi-operations.json')
export const AGENT_OUT = join(root, 'generated/agent-operations.json')
export const AGENT_SCHEMA = 'schemas/agent/agent-exposure.v1.schema.json'
export const SECURITY_AREAS = 'schemas/agent/security-areas.json'
export const TOOLSETS = 'schemas/agent/toolsets.json'
export const SECRET_MEMBERS = 'schemas/agent/secret-members.json'
export const TREE_OUT = join(root, 'generated/tree-operations.json')
export const TREE_SCHEMA = 'schemas/tree/tree-tag.v1.schema.json'
export const TREE_STATE = 'schemas/tree/tree-state.json'
export const REALTIME = 'asyncapi/realtime.v1.yaml'
const CORE_PACKAGE = 'schemas/metadata/package.v1.schema.json'

const MEDIA_TYPE = 'application/vnd.api+json'
const DOCUMENT_SCHEMA = 'schemas/jsonapi/document.schema.json'
const DOCUMENT_DEFS = new Set(['resourceDocument', 'collectionDocument', 'metaDocument', 'errorDocument'])
const ALLOWED_METHODS = ['get', 'post', 'patch', 'delete']
const ALL_METHODS = ['get', 'put', 'post', 'delete', 'options', 'head', 'patch', 'trace']
const CALLERS = new Set(['member', 'admin', 'platform', 'public'])
const RESERVED_BASES = ['include', 'fields', 'sort', 'page', 'filter']

/**
 * Classifies one query parameter name. A name in `{…}` is a template the client fills in
 * (`fields[{type}]`, `filter[{field}][{op}]`).
 * @returns {{family: string} | {implementation: true} | {error: string}}
 */
export function classifyParameter(name) {
  if (name === 'include' || name === 'sort') return { family: name }
  if (name === 'page[number]' || name === 'page[size]' || name === 'page[after]') return { family: 'page' }
  if (/^fields\[[^[\]]+\]$/.test(name)) return { family: 'fields' }
  if (/^filter(\[[^[\]]*\])+$/.test(name)) return { family: 'filter' }
  for (const base of RESERVED_BASES) {
    if (name === base || name.startsWith(`${base}[`)) {
      return { error: `'${name}' is in the reserved family '${base}' but is not one of its members (include, fields[TYPE], sort, page[number], page[size], page[after], filter[…])` }
    }
  }
  if (!/^[A-Za-z0-9](?:[A-Za-z0-9_-]*[A-Za-z0-9])?$/.test(name)) {
    return { error: `'${name}' is not a JSON:API member name` }
  }
  if (/^[a-z]+$/.test(name)) {
    return { error: `'${name}' is all lowercase: an implementation parameter needs a character outside a-z` }
  }
  return { implementation: true }
}

const readData = (file) => {
  const text = readFileSync(file, 'utf8')
  return file.endsWith('.json') ? JSON.parse(text) : YAML.parse(text)
}

const pointer = (doc, fragment) => {
  let node = doc
  for (const raw of fragment.replace(/^\//, '').split('/')) {
    if (raw === '') continue
    const part = raw.replace(/~1/g, '/').replace(/~0/g, '~')
    if (node === null || typeof node !== 'object' || !(part in node)) return undefined
    node = node[part]
  }
  return node
}

const validateAgentTag = new Ajv2020({ allErrors: true, strict: false }).compile(
  JSON.parse(readFileSync(join(root, AGENT_SCHEMA), 'utf8')),
)

/** The security areas (spec p8/04 R11). */
export const securityAreas = () => JSON.parse(readFileSync(join(root, SECURITY_AREAS), 'utf8')).areas

/** The security area an operation of `file` at `path` is in, or undefined. */
export function securityAreaOf(file, path, areas = securityAreas()) {
  return areas.find(
    (area) => area.files.includes(file) || area.paths.some((p) => path === p || path.startsWith(`${p}/`)),
  )
}

/** The addresses of kn-mcp a toolset is on (spec p8/41 R15). */
export const SERVERS = ['user', 'admin']

/** The problems of the toolsets document: each toolset is on one address of kn-mcp (spec p8/41 R15). */
export function toolsetProblems(sets) {
  return sets
    .filter((set) => !SERVERS.includes(set.server))
    .map((set) => `${TOOLSETS}: toolset ${set.name} needs a server, ${SERVERS.join(' or ')} (kn-dev spec p8/41 R15), got ${set.server}`)
}

const toolsetsDocument = () => JSON.parse(readFileSync(join(root, TOOLSETS), 'utf8')).toolsets

/** The toolset names (spec p8/05 C7), in order. */
export const toolsets = () => toolsetsDocument().map((t) => t.name)

/**
 * Every permission name a gate may name (spec p8/05 C4): core's permission catalog (the core
 * package's `permissions` records, `schemas/metadata/package.v1.schema.json`'s example) and each
 * module package's `records/permissions.json`.
 */
export function permissionNames() {
  const names = new Set()
  const core = JSON.parse(readFileSync(join(root, CORE_PACKAGE), 'utf8'))
  for (const example of core.examples ?? []) {
    if (example?.collection === 'permissions') for (const r of example.records ?? []) names.add(r.name)
  }
  const modules = join(root, 'modules')
  for (const id of existsSync(modules) ? readdirSync(modules).sort() : []) {
    const file = join(modules, id, 'package/records/permissions.json')
    if (!existsSync(file)) continue
    const doc = JSON.parse(readFileSync(file, 'utf8'))
    for (const r of Array.isArray(doc) ? doc : (doc.records ?? [])) names.add(r.name)
  }
  return names
}

/** What a tool says of its operation is at most this many characters (spec p8/41 R13). */
export const MAX_ABOUT = 500

/**
 * Words of our own documents, which say nothing to an agent: a kn-dev spec, a rule's id (`(C24)`,
 * `R9–R14`) and a Rust path.
 */
const OWN_DOCUMENTS = [
  /\bkn-dev\b/i,
  /\bspecs?\s+(?:p\d|ops\b)/i,
  /\bp\d+\/\d+/,
  /\b[A-Za-z_][A-Za-z0-9_]*::[A-Za-z_]/,
  /(?<![\w-])[RC]\d+[a-z]?(?![\w-])/,
]

/** The first word of our own documents in `text`, or undefined. */
export const ownDocument = (text) => OWN_DOCUMENTS.map((word) => word.exec(text)?.[0]).find((found) => found)

/** What an operation's summary and description say together, as its tool shows them. */
export const saysOf = (op) => [op.summary ?? '', String(op.description ?? '').trim()].filter((t) => t !== '').join('\n\n')

// Collection-specific documentation projects the generic records route; it adds no routed operation.
const COLLECTION_DOCS = /^openapi\/collections\/[a-z0-9-]+\.yaml$/
const RECORDS_FILES = /^openapi\/core\/records\.yaml$/
const CONFIG_FILES = /^openapi\/core\/(config[a-z-]*|collections)\.yaml$/

/**
 * The rule `agent` (spec p8/04 R1–R5, R11) for one operation: its failure messages.
 * @param {{file: string, method: string, path: string, op: object, areas?: object[]}} input
 */
export function agentProblems({ file, method, path, op, areas = securityAreas(), sets = toolsets(), permissions = permissionNames() }) {
  const tag = op['x-kn-agent']
  if (tag === undefined) return ['x-kn-agent is required: tool, records, config or never, with its tier or reason (kn-dev spec p8/04)']
  if (!validateAgentTag(tag)) {
    return validateAgentTag.errors
      .filter((e) => e.keyword !== 'if')
      .map((e) => `x-kn-agent ${e.instancePath || '/'} ${e.message}${e.params?.allowedValues ? ` (${e.params.allowedValues.join(', ')})` : ''}${e.params?.additionalProperty ? `: ${e.params.additionalProperty}` : ''}`)
  }
  const problems = []
  const verb = method.toUpperCase()
  if (tag.expose !== 'never') {
    if (verb === 'GET' && tag.tier !== 'read') problems.push(`x-kn-agent tier of a GET must be read, got ${tag.tier}`)
    if (verb !== 'GET' && tag.tier === 'read') {
      if (verb !== 'POST') problems.push(`x-kn-agent tier of a ${verb} must be write or plan, got read`)
      else if (!(typeof tag.detail === 'string' && tag.detail.trim() !== '')) {
        problems.push('x-kn-agent tier read on a POST needs a detail saying it only computes and stores nothing')
      }
    }
  }
  if (tag.expose === 'records' && !RECORDS_FILES.test(file) && !COLLECTION_DOCS.test(file)) problems.push('x-kn-agent expose records is only for openapi/core/records.yaml and its collection documentation')
  if (tag.expose === 'config' && !CONFIG_FILES.test(file)) problems.push('x-kn-agent expose config is only for openapi/core/config*.yaml and collections.yaml (the config tools)')
  if (tag.destructive !== undefined && tag.tier !== 'write') problems.push(`x-kn-agent destructive is only for tier write, got ${tag.tier}`)
  if (tag.toolset !== undefined && !sets.includes(tag.toolset)) problems.push(`x-kn-agent toolset ${tag.toolset} is not in ${TOOLSETS} (${sets.join(', ')})`)
  if (tag.gate && typeof tag.gate === 'object') {
    if (tag.gate.system !== undefined && !permissions.has(tag.gate.system)) problems.push(`x-kn-agent gate names the unknown permission ${tag.gate.system}`)
    if (tag.gate.collection === '{collection}' && !path.split('/').includes('{collection}')) problems.push('x-kn-agent gate collection {collection} needs the path parameter {collection}')
  }
  if (tag.about !== undefined) {
    const own = ownDocument(tag.about)
    if (own) problems.push(`x-kn-agent about names our own documents (${own}): it is read by an agent, which has none of them`)
    if (tag.toolset === undefined) problems.push('x-kn-agent about is only for an operation with a toolset: no tool shows it')
  } else if (tag.toolset !== undefined) {
    const says = saysOf(op)
    const length = [...says].length
    const own = ownDocument(says)
    if (length > MAX_ABOUT) problems.push(`x-kn-agent needs an about: the summary and description are ${length} characters, over ${MAX_ABOUT} (kn-dev spec p8/41 R13)`)
    else if (own) problems.push(`x-kn-agent needs an about: the summary or description names our own documents (${own}; kn-dev spec p8/41 R13)`)
  }
  const area = securityAreaOf(file, path, areas)
  if (area && verb !== 'GET' && tag.tier === 'write') {
    problems.push(`x-kn-agent tier write in the security area ${area.name}: an agent drafts a plan a person approves (tier plan), or never`)
  }
  return problems
}

/** The secret member names (spec p8/06 R16): `names` everywhere, `byFile` in one file only. */
export const secretMembers = () => JSON.parse(readFileSync(join(root, SECRET_MEMBERS), 'utf8'))

/**
 * Spec p8/06 R16 for one plan-tier operation: walks its request body and its success responses
 * through `deref` (`(from, node) => {file, node}`), and reports each secret member and each record
 * id without `x-kn-ref`.
 */
export function planSecretProblems({ file, op, deref, members = secretMembers() }) {
  const problems = []
  const names = new Set([...(members.names ?? []), ...(members.byFile?.[file] ?? [])])
  const visit = (from, raw, where, request, seen) => {
    if (!raw || typeof raw !== 'object') return
    let current = { file: from, node: raw }
    const ID_BASE = 'https://schemas.kelta.io/kn-protocol/'
    if (typeof raw.$ref === 'string' && raw.$ref.startsWith(ID_BASE)) {
      // A schema's absolute `$id` reference: the file at that path in kn-protocol.
      raw = { $ref: relative(dirname(join(root, from)), join(root, raw.$ref.slice(ID_BASE.length))) }
    }
    if (typeof raw.$ref === 'string') {
      const key = `${from}#${raw.$ref}`
      if (seen.has(key)) return
      seen = new Set(seen).add(key)
      current = deref(from, raw)
    }
    const { file: f, node } = current
    if (!node || typeof node !== 'object') return
    for (const k of ['allOf', 'anyOf', 'oneOf']) for (const part of node[k] ?? []) visit(f, part, where, request, seen)
    if (node.items) visit(f, node.items, `${where}/items`, request, seen)
    const props = node.properties ?? {}
    const linkage = Boolean(props.type && props.id)
    for (const [name, child] of Object.entries(props)) {
      const at = `${where}/${name}`
      const target = child && typeof child.$ref === 'string' && !child.$ref.startsWith('https://') ? deref(f, child).node : child
      if (names.has(name)) problems.push(`x-kn-agent tier plan: ${at} is a secret member (${SECRET_MEMBERS}); a secret never reaches an agent`)
      else if (target && (target.writeOnly === true || target['x-kn-secret'] !== undefined)) problems.push(`x-kn-agent tier plan: ${at} is writeOnly or x-kn-secret; a secret never reaches an agent`)
      if (request && !linkage && name !== 'tenantId' && (name === 'id' || /Id$/.test(name)) && target?.format === 'uuid' && target['x-kn-ref'] === undefined) {
        problems.push(`x-kn-agent tier plan: ${at} names a record without x-kn-ref, so kelta approve cannot show what it targets`)
      }
      visit(f, child, at, request, seen)
    }
  }
  if (op.requestBody) {
    const { file: rf, node: rb } = deref(file, op.requestBody)
    for (const media of Object.values(rb?.content ?? {})) visit(rf, media.schema, 'request', true, new Set())
  }
  for (const [status, raw] of Object.entries(op.responses ?? {})) {
    if (!/^2/.test(status)) continue
    const { file: rf, node: response } = deref(file, raw)
    for (const media of Object.values(response?.content ?? {})) visit(rf, media.schema, `response ${status}`, false, new Set())
  }
  return [...new Set(problems)]
}

const validateTreeTag = new Ajv2020({ allErrors: true, strict: false }).compile(
  JSON.parse(readFileSync(join(root, TREE_SCHEMA), 'utf8')),
)

/** schemas/tree/tree-state.json (spec p9/04 R5). */
export const treeState = () => JSON.parse(readFileSync(join(root, TREE_STATE), 'utf8'))

/** Whether the rule `tree` covers the operations of `file` (spec p9/04 R1). */
export const treeInScope = (file) =>
  /^openapi\/(core|identity|notify|modules|collections)\//.test(file) && file !== 'openapi/identity/internal.yaml'

/**
 * The owner of a file's operations, as the edge's route registry names it (spec p9/04 R6):
 * `core`, `kn-identity`, `kn-notify`, `kn-edge` (the protected-resource metadata, the edge's own
 * handler) or `module:<id>`.
 */
export function treeOwner(file) {
  if (file === REALTIME || file.startsWith('openapi/core/') || COLLECTION_DOCS.test(file)) return 'core'
  if (file.startsWith('openapi/identity/')) return 'kn-identity'
  if (file.startsWith('openapi/notify/')) return 'kn-notify'
  if (file === 'openapi/modules/oauth-protected-resource.yaml') return 'kn-edge'
  const module = /^openapi\/modules\/([a-z0-9-]+)\.yaml$/.exec(file)
  if (module) return `module:${module[1]}`
  throw new Error(`${file}: no owner for the rule tree`)
}

/**
 * Where an operation's path starts (spec p9/04 R6): `base` is `issuer` for the server `{issuer}`,
 * else `root`; `tenant` is whether the path starts at a tenant slug; `pattern` is the rest, the
 * server's path after the slug joined with the operation's, each `{name}` kept, no trailing `/`.
 */
export function treePlace(server, path) {
  const base = server === '{issuer}' ? 'issuer' : 'root'
  let full = base === 'issuer' ? path : `${server.replace(/\/$/, '')}${path}`
  const slug = /^\/\{(tenantSlug|slug)\}(?=\/|$)/.exec(full)
  if (slug) full = full.slice(slug[0].length)
  const pattern = full.length > 1 ? full.replace(/\/$/, '') : full || '/'
  return { base, tenant: slug !== null, pattern }
}

/**
 * The rule `tree` (spec p9/04 R1–R3, R5) for one operation: its failure messages.
 */
export function treeProblems({ owner, op, state = treeState() }) {
  const tag = op['x-kn-tree']
  if (tag === undefined) return ['x-kn-tree is required: reach, self, subtree-admin, root-only or public (kn-dev spec p9/04)']
  if (!validateTreeTag(tag)) {
    return validateTreeTag.errors.map(
      (e) =>
        `x-kn-tree ${e.instancePath || '/'} ${e.message}${e.params?.allowedValues ? ` (${e.params.allowedValues.join(', ')})` : ''}${e.params?.additionalProperty ? `: ${e.params.additionalProperty}` : ''}`,
    )
  }
  const problems = []
  const caller = op['x-kn-caller']
  const anonymous = caller === 'public' || caller === 'anonymous'
  if (anonymous && tag.scope !== 'public') problems.push(`x-kn-tree of an x-kn-caller ${caller} operation must be public, got ${tag.scope}`)
  if (tag.scope === 'public' && caller !== undefined && !anonymous) problems.push(`x-kn-tree public needs no caller credential, but x-kn-caller is ${caller}`)
  if (caller === undefined && tag.scope !== 'public' && tag.scope !== 'self') problems.push(`x-kn-tree of an operation without x-kn-caller is public or self, got ${tag.scope}`)
  if (caller === 'platform' && tag.scope !== 'root-only') problems.push(`x-kn-tree of a platform operation must be root-only (a platform admin acts with a root binding), got ${tag.scope}`)
  if (op['x-kn-agent']?.reason === 'module-principal' && tag.scope !== 'root-only') {
    problems.push(`x-kn-tree of a module-principal operation must be root-only (a module's principal holds a root assignment), got ${tag.scope}`)
  }
  if (tag.until !== undefined) {
    if (tag.scope !== 'root-only') problems.push(`x-kn-tree until is only on root-only, got ${tag.scope}`)
    else if (!state.pendingSlices.includes(tag.until)) problems.push(`x-kn-tree until ${tag.until} is not a pending slice of ${TREE_STATE} (${state.pendingSlices.join(', ')}): open the operation or retag it`)
  }
  if ((tag.scope === 'reach' || tag.scope === 'subtree-admin') && !state.enforcingOwners.includes(owner)) {
    problems.push(`x-kn-tree ${tag.scope} on ${owner}, which does not enforce the reach (${TREE_STATE} enforcingOwners: ${state.enforcingOwners.join(', ')})`)
  }
  return problems
}

/** The tree-operations.json entry of one operation (spec p9/04 R6). */
const treeEntry = ({ owner, server, path, method, operationId, file, tree }) => ({
  owner,
  ...treePlace(server, path),
  method,
  operationId,
  file,
  tree,
})

/**
 * The rule `tree` over the channel `realtime` (spec p9/04 R1, R6): the socket's one operation is
 * its `GET` handshake, so the entry is built from the channel.
 */
export function lintRealtime({ doc, state = treeState() }) {
  const channel = doc.channels?.realtime
  if (!channel) return { failures: [`${REALTIME}: no channel realtime`], treeOperations: [] }
  // The handshake takes a signed-in caller (route `realtime.socket`, auth `required`; spec p2/02),
  // which AsyncAPI has no `x-kn-caller` to say: it is checked as a member operation.
  const op = { ...channel, 'x-kn-caller': 'member' }
  const failures = treeProblems({ owner: 'core', op, state }).map((m) => `${REALTIME} channel realtime: [tree] ${m}`)
  const { tenant, pattern } = treePlace('{issuer}', channel.address)
  return {
    failures,
    treeOperations: [{ owner: 'core', base: 'root', tenant, pattern, method: 'GET', operationId: 'realtimeSocket', file: REALTIME, tree: channel['x-kn-tree'] }],
  }
}

/** The agent-operations.json entry of one operation. */
const agentEntry = ({ server, method, path, operationId, caller, file, agent }) => ({ server, method, path, operationId, caller, file, agent })

/**
 * Lints one OpenAPI document.
 * @param {{file: string, doc: object}} input `file` is the document's path relative to the repo
 *   root (relative `$ref`s resolve against it); `doc` its parsed content.
 * @returns {{failures: string[], operations: object[]}}
 */
export function lintDocument({ file, doc }) {
  const cache = new Map([[file, doc]])
  const load = (f) => {
    if (!cache.has(f)) cache.set(f, readData(join(root, f)))
    return cache.get(f)
  }
  // The target of a $ref met in `from`: [file, fragment].
  const targetOf = (from, ref) => {
    const [path, fragment = ''] = ref.split('#')
    return [path === '' ? from : relative(root, resolve(dirname(join(root, from)), path)), fragment]
  }
  // Follows $refs to the object they name: {file, node}.
  const deref = (from, node) => {
    const seen = new Set()
    let current = { file: from, node }
    while (current.node && typeof current.node === 'object' && typeof current.node.$ref === 'string') {
      const [f, fragment] = targetOf(current.file, current.node.$ref)
      const key = `${f}#${fragment}`
      if (seen.has(key)) throw new Error(`$ref cycle at ${key}`)
      seen.add(key)
      current = { file: f, node: pointer(load(f), fragment) }
      if (current.node === undefined) throw new Error(`$ref ${key} does not resolve`)
    }
    return current
  }
  // The document.schema.json def a schema $refs or allOfs (through local and file $refs), or null.
  const documentDef = (from, schema, depth = 0) => {
    if (!schema || typeof schema !== 'object' || depth > 20) return null
    if (typeof schema.$ref === 'string') {
      const [f, fragment] = targetOf(from, schema.$ref)
      const match = /^\/\$defs\/([A-Za-z]+)$/.exec(fragment)
      if (f === DOCUMENT_SCHEMA && match && DOCUMENT_DEFS.has(match[1])) return match[1]
      const target = pointer(load(f), fragment)
      return documentDef(f, target, depth + 1)
    }
    for (const part of schema.allOf ?? []) {
      const found = documentDef(from, part, depth + 1)
      if (found) return found
    }
    return null
  }

  const failures = []
  const operations = []
  const agentOperations = []
  const treeOperations = []
  const server = doc.servers?.[0]?.url ?? '{issuer}'
  const collectionDoc = COLLECTION_DOCS.test(file)
  const tree = treeInScope(file)
  const owner = tree ? treeOwner(file) : null
  const state = tree ? treeState() : null
  const moduleRoutes = file.startsWith('openapi/modules/')
  const areas = securityAreas()
  const sets = toolsets()
  const permissions = permissionNames()
  const members = secretMembers()
  for (const [path, rawItem] of Object.entries(doc.paths ?? {})) {
    const { file: itemFile, node: item } = deref(file, rawItem)
    for (const method of ALL_METHODS) {
      const op = item?.[method]
      if (!op) continue
      const where = `${file} ${method.toUpperCase()} ${path}`
      const fail = (rule, message) => failures.push(`${where}: [${rule}] ${message}`)
      if (tree) {
        // Every in-scope operation states how the org tree applies (spec p9/04 R1).
        for (const problem of treeProblems({ owner, op, state })) fail('tree', problem)
        if (!collectionDoc) treeOperations.push(
          treeEntry({ owner, server, path, method: method.toUpperCase(), operationId: op.operationId, file, tree: op['x-kn-tree'] }),
        )
      }
      if (moduleRoutes && !path.startsWith('/api/')) {
        // A module's own routes (kn-dev spec p4/06): not JSON:API-linted, but every one states its
        // agent path (spec p8/04 R1).
        for (const problem of agentProblems({ file, method, path, op, areas, sets, permissions })) fail('agent', problem)
        if (op['x-kn-agent']?.tier === 'plan') for (const problem of planSecretProblems({ file, op, deref, members })) fail('agent', problem)
        agentOperations.push(
          agentEntry({ server, method: method.toUpperCase(), path, operationId: op.operationId, caller: op['x-kn-caller'], file, agent: op['x-kn-agent'] }),
        )
        continue
      }
      if (!path.startsWith('/api/') && op['x-kn-jsonapi'] !== true) continue
      if (op['x-kn-jsonapi'] === false) {
        // A document another standard mandates (kn-dev CLAUDE.md rule 2), such as the module JWKS
        // (RFC 7517): it names the standard and is left out of the operations list.
        const standard = op['x-kn-standard']
        if (!(typeof standard === 'string' && standard.trim() !== '')) fail('document', 'x-kn-jsonapi: false needs x-kn-standard naming the standard the document follows')
        continue
      }
      if (!ALLOWED_METHODS.includes(method)) fail('method', `${method.toUpperCase()} is not a JSON:API method (GET, POST, PATCH, DELETE only)`)
      if (!CALLERS.has(op['x-kn-caller'])) fail('caller', `x-kn-caller must be member, admin, platform or public, got ${JSON.stringify(op['x-kn-caller'])}`)
      if (typeof op.operationId !== 'string' || op.operationId === '') fail('caller', 'operationId is required: the operations list names each operation by it')

      // Query parameters, path-level then operation-level (an operation's entry wins by name).
      const params = new Map()
      for (const raw of [...(item.parameters ?? []), ...(op.parameters ?? [])]) {
        const { node: p } = deref(itemFile, raw)
        params.set(`${p.in}:${p.name}`, p)
      }
      const families = new Set()
      const familyParameters = []
      const implementation = []
      for (const p of params.values()) {
        if (p.in !== 'query') continue
        const kind = classifyParameter(p.name)
        if (kind.error) fail('query-parameter', kind.error)
        else if (kind.family) {
          families.add(kind.family)
          familyParameters.push(p.name)
        } else implementation.push({ name: p.name, required: p.required === true })
      }

      // Request body.
      let body = false
      if (op.requestBody) {
        body = true
        const { node: rb } = deref(itemFile, op.requestBody)
        const types = Object.keys(rb?.content ?? {})
        if (types.length !== 1 || types[0] !== MEDIA_TYPE) fail('media-type', `request content must be ${MEDIA_TYPE} only, got ${types.join(', ') || 'none'}`)
      }

      // Responses.
      const statuses = Object.keys(op.responses ?? {})
      for (const status of statuses) {
        const { file: rFile, node: response } = deref(itemFile, op.responses[status])
        const content = response?.content ?? {}
        const types = Object.keys(content)
        if (status === '204' || status === '304') {
          if (types.length > 0) fail('no-content', `${status} must not declare content`)
          continue
        }
        if (types.length !== 1 || types[0] !== MEDIA_TYPE) {
          fail('media-type', `${status} content must be ${MEDIA_TYPE} only, got ${types.join(', ') || 'none'}`)
          continue
        }
        const def = documentDef(rFile, content[MEDIA_TYPE].schema)
        if (/^[45]/.test(status)) {
          if (def !== 'errorDocument') fail('document', `${status} must be the error document (document.schema.json#/$defs/errorDocument), got ${def ?? 'no document schema'}`)
        } else if (def === 'metaDocument' ? status !== '202' : def !== 'resourceDocument' && def !== 'collectionDocument') {
          fail('document', `${status} must $ref or allOf document.schema.json's resourceDocument or collectionDocument (a 202 may be its metaDocument), got ${def ?? 'no document schema'}`)
        }
        if (status === '201') {
          const noLocation = op['x-kn-no-location']
          if (!response.headers?.Location && !(typeof noLocation === 'string' && noLocation.trim() !== '')) {
            fail('location', '201 must declare a Location header, or the operation x-kn-no-location with the reason')
          }
        }
      }

      const success = statuses.filter((s) => /^2/.test(s)).sort()[0]
      const entry = {
        server,
        method: method.toUpperCase(),
        path,
        operationId: op.operationId,
        caller: op['x-kn-caller'],
        body,
        families: [...families].sort(),
        familyParameters: familyParameters.sort(),
        parameters: implementation.sort((a, b) => (a.name < b.name ? -1 : 1)),
        success: success === undefined ? null : Number(success),
        file,
      }
      if (op['x-kn-no-location'] !== undefined) entry.noLocation = op['x-kn-no-location']
      for (const problem of agentProblems({ file, method, path, op, areas, sets, permissions })) fail('agent', problem)
      if (op['x-kn-agent']?.tier === 'plan') for (const problem of planSecretProblems({ file, op, deref, members })) fail('agent', problem)
      entry.agent = op['x-kn-agent']
      if (collectionDoc) {
        // The concrete paths are documentation projections of the generic record entry.
        // Only the generic route appears in routing, agent and conformance catalogs.
        const match = /^\/api\/([a-z0-9-]+)(?:\/\{id\})?$/.exec(path)
        if (!match || !['get', 'post', 'patch', 'delete'].includes(method)) fail('collection', 'expected a concrete generic CRUD path')
        if (!['records', 'never'].includes(entry.agent?.expose)) fail('collection', 'collection docs must use the generic record agent surface')
        if (entry.agent?.expose === 'records' && entry.agent.gate?.collection !== match?.[1]) fail('collection', 'the agent gate must name the documented collection')
      } else {
        operations.push(entry)
        agentOperations.push(agentEntry(entry))
      }
    }
  }
  return { failures, operations, agentOperations, treeOperations }
}

function walk(dir, out = []) {
  if (!existsSync(dir)) return out
  for (const name of readdirSync(dir).sort()) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) walk(p, out)
    else if (p.endsWith('.yaml')) out.push(p)
  }
  return out
}

const METHOD_ORDER = ['GET', 'POST', 'PATCH', 'DELETE', 'PUT', 'HEAD', 'OPTIONS', 'TRACE']

const byTreeOperation = (a, b) =>
  (a.owner < b.owner ? -1 : a.owner > b.owner ? 1 : 0) ||
  (a.base < b.base ? -1 : a.base > b.base ? 1 : 0) ||
  (a.pattern < b.pattern ? -1 : a.pattern > b.pattern ? 1 : 0) ||
  METHOD_ORDER.indexOf(a.method) - METHOD_ORDER.indexOf(b.method)

const byOperation = (a, b) =>
  (a.server < b.server ? -1 : a.server > b.server ? 1 : 0) ||
  (a.path < b.path ? -1 : a.path > b.path ? 1 : 0) ||
  METHOD_ORDER.indexOf(a.method) - METHOD_ORDER.indexOf(b.method)

/** Lints every OpenAPI document of the repo; returns the failures and the two operations lists. */
export function lintRepo() {
  const failures = []
  const operations = []
  const agentOperations = []
  const treeOperations = []
  for (const path of walk(join(root, 'openapi'))) {
    const file = relative(root, path)
    try {
      const result = lintDocument({ file, doc: readData(path) })
      failures.push(...result.failures)
      operations.push(...result.operations)
      agentOperations.push(...result.agentOperations)
      treeOperations.push(...result.treeOperations)
    } catch (e) {
      failures.push(`${file}: ${e.message}`)
    }
  }
  failures.push(...toolsetProblems(toolsetsDocument()))
  const realtime = lintRealtime({ doc: readData(join(root, REALTIME)) })
  failures.push(...realtime.failures)
  treeOperations.push(...realtime.treeOperations)
  operations.sort(byOperation)
  agentOperations.sort(byOperation)
  treeOperations.sort(byTreeOperation)
  return { failures, operations, agentOperations, treeOperations }
}

/** The text of the three generated files, by path. */
export function outputs({ operations, agentOperations, treeOperations = [] }) {
  const text = (value) => `${JSON.stringify(value, null, 2)}\n`
  return new Map([
    [
      OUT,
      text({
        description:
          'Every JSON:API operation of kn-protocol (kn-dev spec p2/40 → Conformance suite). Generated by scripts/jsonapi-lint.mjs; do not edit.',
        operations,
      }),
    ],
    [
      AGENT_OUT,
      text({
        description:
          "Every operation's agent path (kn-dev spec p8/04 R6): each JSON:API operation and each module route of openapi/modules/, with its x-kn-agent. Generated by scripts/jsonapi-lint.mjs; do not edit.",
        operations: agentOperations,
      }),
    ],
    [
      TREE_OUT,
      text({
        description:
          "Every operation's org-tree scope (kn-dev spec p9/04 R6): each operation of openapi/core/, identity/ (but internal.yaml), notify/ and modules/, and the realtime channel's handshake, with its registry owner, base, tenant, pattern and x-kn-tree. kn-edge and kn-core embed it (kn_routes::tree::TreeTable). Generated by scripts/jsonapi-lint.mjs; do not edit.",
        operations: treeOperations,
      }),
    ],
  ])
}

/** The generated files that differ from their committed text. */
export function staleOutputs(result, read = (p) => (existsSync(p) ? readFileSync(p, 'utf8') : '')) {
  return [...outputs(result)].filter(([path, text]) => read(path) !== text).map(([path]) => relative(root, path))
}

function main() {
  const result = lintRepo()
  const { failures, operations, agentOperations, treeOperations } = result
  if (failures.length > 0) {
    for (const f of failures) console.error(`FAIL ${f}`)
    process.exit(1)
  }
  if (process.argv.includes('--check')) {
    const stale = staleOutputs(result)
    if (stale.length > 0) {
      for (const path of stale) console.error(`FAIL ${path} is stale: run npm run generate`)
      process.exit(1)
    }
    console.log(`ok: ${operations.length} JSON:API operations pass the lint; ${agentOperations.length} operations state their agent path; ${treeOperations.length} operations state their org-tree scope; the generated files are current`)
  } else {
    for (const [path, text] of outputs(result)) {
      mkdirSync(dirname(path), { recursive: true })
      writeFileSync(path, text)
      console.log(`wrote ${relative(root, path)}`)
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) main()
