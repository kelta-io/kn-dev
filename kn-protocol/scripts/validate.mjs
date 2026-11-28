#!/usr/bin/env node
// Validates every JSON Schema contract in this repo:
//
//   1. every *.schema.json compiles (JSON Schema 2020-12, ajv strict mode) and has an $id;
//   2. every `examples` entry inside a schema validates against that schema;
//   3. schemas/events/event-types.v1.yaml validates against its schema, names payload schemas
//      that exist, and each example file it names validates against the envelope and its
//      payload schema, with the envelope's keys in the contract's order and the eventType
//      the catalog entry names; an `audit` entry's examples' `payload.details` validate against its
//      `detailsSchema`, and its subject and scope agree (`kn.audit.<tenantId>.` for tenant,
//      `kn.audit.platform.` for platform); a `triggerable` entry's `inputSchema` is the one
//      scripts/event-input-schema.mjs derives, uses only kn-core's JSON Schema subset, and takes
//      each of its examples' payload (kn-dev spec p3/09 C2);
//   4. every relative file $ref in asyncapi/*.yaml and openapi/**/*.yaml points at a file that
//      exists, and a `#/…` fragment after it at a member of that file; every OpenAPI document
//      is version 3.1 and every local `#/…` $ref in it resolves;
//   5. errors.yaml validates against schemas/errors/error-catalog.v1.schema.json and lists each
//      code once, a `notServed` or `findings` code never also in `codes`, nor in each other, and a
//      `protocolCodes` code (kn-dev spec p4/14) in none of them;
//   6. the distribution modules' packages (below), and the seeded `edge.response-headers` values against
//      their pattern, with the seeded `shell` CSP's `script-src 'self' 'wasm-unsafe-eval' {scriptHashes}` (spec p2/09a)
//      and `img-src 'self' data: {imageOrigins}` (spec p2/05 D11);
//   7. public-api/api-prefixes.yaml validates against its schema, is sorted by segment, names each
//      segment once, and holds no first segment of a kn-core static `/api/` route;
//   8. schemas/config/canonical-vectors.json: each vector's `pretty` is its `compact` re-indented,
//      `compact` has no whitespace outside strings and sorts every object's keys by code point,
//      and it parses to the same value as `input` (kn-dev spec p2/08 → Canonical serialization);
//   9. config type schemas (spec p2/08): the meta-schema's examples and every
//      schemas/config/types/*.schema.json validate against the meta-schema, compile alone (the
//      x-kn- vocabulary is registered with ajv; a types/ file embeds the schemas it names) and
//      are written in canonical pretty form, their file name matching their $id.
//  10. collection type schemas (spec p2/10): every config type schema of step 9 is also a
//      collection type schema, and the collection meta-schema's examples compile alone;
//  11. module manifests (kn-dev spec p4/01): every schemas/module/examples/valid/* passes the
//      manifest schema, its code checks and its source's rules, and every invalid/* fails with
//      the code, constraint and pointer its expectations.json names; every modules/<id>/ holds
//      the canonical kn-package.json of its package/ and a seed-valid kn-module.json pinning
//      its digest, modules/index.json lists exactly the directories (but a self-seeded native
//      platform module, kn-dev spec p5/17 C9), and a module whose files differ from origin/main's
//      has a new version (scripts/module-packages.mjs);
//  12. module routes files (kn-dev spec p4/06 C1–C3): every
//      schemas/module/examples/module-routes/valid/* passes the schema and the checks of
//      scripts/module-routes.mjs, and compiles to the derived routes its expectations.json
//      names, each a valid edge route; every invalid/* fails with exactly the constraint and
//      pointer named there; no distribution module's package holds a module-routes.json, but a
//      native platform module's, whose routes are all `auth: required` and `kind: http` (kn-dev
//      spec p5/17 C20).
//  13. the module surface (kn-dev spec p4/08 C12): ui/module-surface.json validates against
//      module-surface.v1, its keys and names are sorted, and against origin/main's copy an
//      added name has a higher minor and a removed one a higher major (scripts/module-surface.mjs);
//  14. schemas/ui/component-{contract,compat}-vectors.json: every descriptor is a component.v1 and
//      every compiled contract the UI manifest's componentContract (kn-dev spec p4/08 C7, C17).
//  15. schemas/ui/ui-bridge-vectors.json (kn-dev spec p4/14 C16, Annex B): every valid message is
//      ui-bridge.v1 and the `$defs` entry it names, every invalid one fails ui-bridge.v1;
//      schemas/ui/isolated-frame-vectors.json (C5, Annex A): every stored manifest is a
//      ui-bundle-manifest.v1 whose digest is its uiSha256, and every frame document is
//      scripts/isolated-frame.mjs's output.

import { catalogProblems } from './component-catalog.mjs'
import { manifestProblems } from './module-manifest.mjs'
import { FILE as MODULE_SURFACE_FILE, surfaceProblems } from './module-surface.mjs'
import { FILE as MODULE_ROUTES_FILE, compile as compileModuleRoutes, moduleRoutesProblems } from './module-routes.mjs'
import { DOCUMENT, MANIFEST, MODULES, expected as expectedModules, moduleIds, sha256 as sha256Hex } from './module-packages.mjs'
import { execFileSync } from 'node:child_process'
import { compileStandalone } from './standalone-schema.mjs'
import { VECTORS_FILE as BRIDGE_VECTORS_FILE, hydrate } from './ui-bridge.mjs'
import { frameDocument } from './isolated-frame.mjs'
import { inputSchemaOf, subsetProblems } from './event-input-schema.mjs'
import { readFileSync, readdirSync, statSync, existsSync } from 'node:fs'
import { join, relative, dirname, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const failures = []
const counts = { schemas: 0, examples: 0, catalogEntries: 0, asyncapiRefs: 0, openapiRefs: 0, errorCodes: 0, apiPrefixes: 0 }
const fail = (where, message) => failures.push(`${where}: ${message}`)
const rel = (p) => relative(root, p)
const readData = (p) => (p.endsWith('.json') ? JSON.parse(readFileSync(p, 'utf8')) : YAML.parse(readFileSync(p, 'utf8')))

function walk(dir, predicate, out = []) {
  if (!existsSync(dir)) return out
  for (const name of readdirSync(dir)) {
    if (name === 'node_modules' || name.startsWith('.')) continue
    const p = join(dir, name)
    if (statSync(p).isDirectory()) walk(p, predicate, out)
    else if (predicate(p)) out.push(p)
  }
  return out
}

const ajv = new Ajv2020({ allErrors: true, strict: true, strictTypes: false, strictRequired: false })
addFormats(ajv)
// The x-kn- annotation vocabulary of config type schemas (schemas/config/README.md). Annotations
// only: registering them lets strict mode compile a schema that uses them.
const KN_VOCABULARY = [
  'x-kn-type',
  'x-kn-package',
  'x-kn-natural-key',
  'x-kn-natural-key-separator',
  'x-kn-display-field',
  'x-kn-personal',
  'x-kn-order',
  'x-kn-field-type',
  'x-kn-ref',
  'x-kn-principal-email',
  'x-kn-schema-from',
  'x-kn-immutable',
  'x-kn-unique',
  'x-kn-derived',
  'x-kn-env',
  'x-kn-widget',
  'x-kn-check',
  'x-kn-placeholder',
  'x-kn-picklist',
  'x-kn-operators',
  'x-kn-sidecar',
  'x-kn-replace-on-change',
  'x-kn-filled',
  'x-kn-access',
  'x-kn-grants',
  'x-kn-contrast-pairs',
  'x-kn-chart-contrast',
  // A port call id's UUIDv5 namespace (kn-dev spec p4/07 C11, schemas/modules/port-call.v1).
  'x-kn-call-id-namespace',
]
ajv.addVocabulary(KN_VOCABULARY)
const formatErrors = (errors) => (errors ?? []).map((e) => `${e.instancePath || '/'} ${e.keyword}: ${e.message}`).join('; ')

// 1 + 2. A published config type schema (schemas/config/types/) is a compound document: it embeds
// each kn-protocol schema it names in `$defs`, `$id` included, so it is compiled alone in step 9.
const schemaFiles = walk(join(root, 'schemas'), (p) => p.endsWith('.schema.json'))
const typesDir = join(root, 'schemas/config/types')
const isPublishedType = (file) => file.startsWith(`${typesDir}/`)
const byFile = new Map()
for (const file of schemaFiles) {
  const schema = readData(file)
  if (!schema.$id) {
    fail(rel(file), 'a schema needs an $id')
    continue
  }
  if (!isPublishedType(file)) ajv.addSchema(schema)
  byFile.set(file, schema)
}
for (const [file, schema] of byFile) {
  if (isPublishedType(file)) continue
  let validate
  try {
    validate = ajv.getSchema(schema.$id)
    counts.schemas++
  } catch (e) {
    fail(rel(file), `does not compile: ${e.message}`)
    continue
  }
  for (const [i, example] of (schema.examples ?? []).entries()) {
    counts.examples++
    if (!validate(example)) fail(`${rel(file)} examples[${i}]`, formatErrors(validate.errors))
  }
}

// 3.
const eventsDir = join(root, 'schemas/events')
const envelopeFile = join(eventsDir, 'platform-event.v1.schema.json')
const envelope = byFile.get(envelopeFile)
const envelopeKeys = ['eventId', 'eventType', 'tenantId', 'correlationId', 'userId', 'timestamp', 'payload']
const catalogFile = join(eventsDir, 'event-types.v1.yaml')
const catalog = readData(catalogFile)
const catalogSchema = byFile.get(join(eventsDir, 'event-types.v1.schema.json'))
const checkCatalog = ajv.getSchema(catalogSchema.$id)
if (!checkCatalog(catalog)) fail(rel(catalogFile), formatErrors(checkCatalog.errors))
const validateEnvelope = ajv.getSchema(envelope.$id)
const seen = new Set()
// The semantic rules JSON Schema cannot state (spec p2/11 → Audit event, Coalescing).
const COALESCED = new Set(['sign-in.failed', 'claim-link.redeem-failed', 'access.denied', 'vault-credential.read', 'platform-credential.read', 'service-token.issued', 'delegated-token.issued', 'connected-app.token-issued', 'connected-app.token-refused', 'password-reset.refused', 'portal-signup.refused', 'bot-challenge.failed', 'consent.denied'])
// kn-dev spec p5/03, p5/11: a forgot-password or signup refusal names the typed address as `actor.login`, as a failed sign-in does.
const LOGIN_EVENTS = new Set(['sign-in.failed', 'password-reset.refused', 'portal-signup.refused'])
function auditEventProblems(event, entry) {
  const { actor, user, target, client, details } = event.payload ?? {}
  const problems = []
  if (actor?.login !== null && !LOGIN_EVENTS.has(event.eventType)) problems.push('actor.login is set only on sign-in.failed, password-reset.refused and portal-signup.refused')
  if (actor?.type === 'user' && !actor.userId) problems.push('actor.type user has a userId')
  if (actor?.via != null && actor?.type !== 'user') problems.push('actor.via is set only on a user actor (kn-dev spec p5/01 C18)')
  if (actor?.via != null && actor.via.userId === actor.userId) problems.push('actor.via names another user than the actor')
  if (actor?.type === 'user' && event.userId !== actor.userId) problems.push('the envelope userId is the user actor')
  if (actor?.type !== 'user' && event.userId !== null) problems.push('the envelope userId is null unless a user of the tenant acted')
  if (entry.scope === 'tenant' && (actor?.userId !== null || actor?.tenantId !== null) && actor?.type !== 'user') {
    problems.push('a tenant event names no foreign actor ids')
  }
  const window = details?.coalescing
  const wrongPassword = details?.reason === 'wrong-password'
  // kn-dev spec p5/09 C13: an approval that adds a scope is individual; one that adds none is
  // coalesced per (app, user).
  const repeatApproval = event.eventType === 'consent.granted' && (details?.added ?? []).length === 0
  const coalesced = (COALESCED.has(event.eventType) && !wrongPassword) || repeatApproval
  if (coalesced && !window) problems.push('a coalesced entry has details.coalescing')
  if (!coalesced && window) problems.push('this outcome is individual, never coalesced')
  if (window?.phase === 'first' && ('repeats' in details || 'firstEventId' in window)) {
    problems.push('a first event has no repeats and no firstEventId')
  }
  if (window?.phase === 'closed') {
    if (!Number.isInteger(details.repeats) || !window.firstEventId) problems.push('a closed event has repeats and firstEventId')
    if (client && client.userAgent !== null) problems.push('a closed event has no userAgent')
  }
  if (window?.aggregate && (actor?.login !== null || user !== null || target !== null || client !== null)) {
    problems.push('an aggregate window holds no identity')
  }
  return problems
}

for (const entry of catalog.eventTypes ?? []) {
  const where = `${rel(catalogFile)} ${entry.eventType}`
  counts.catalogEntries++
  if (seen.has(entry.eventType)) fail(where, 'listed twice')
  seen.add(entry.eventType)
  const payloadSchema = byFile.get(join(eventsDir, entry.payload))
  if (!payloadSchema) {
    fail(where, `payload schema ${entry.payload} does not exist`)
    continue
  }
  const validatePayload = ajv.getSchema(payloadSchema.$id)
  let validateDetails = null
  if (entry.audit) {
    try {
      validateDetails = ajv.compile(entry.detailsSchema)
    } catch (e) {
      fail(where, `detailsSchema: ${e.message}`)
    }
    const prefix = entry.scope === 'platform' ? 'kn.audit.platform.' : 'kn.audit.<tenantId>.'
    if (entry.subject !== `${prefix}${entry.eventType}`) fail(where, `subject ${entry.subject}, expected ${prefix}${entry.eventType}`)
    if (!(entry.examples ?? []).length) fail(where, 'an audit entry has at least one example')
    if (entry.scope !== 'tenant' && entry.lane) fail(where, 'only a tenant entry has a lane')
  }
  let validateInput = null
  if (entry.triggerable) {
    const expected = inputSchemaOf(payloadSchema, entry.detailsSchema)
    if (JSON.stringify(entry.inputSchema) !== JSON.stringify(expected)) {
      fail(where, 'inputSchema differs from the payload with its details: run node scripts/event-input-schema.mjs --write')
    }
    for (const problem of subsetProblems(entry.inputSchema)) fail(where, `inputSchema outside kn-core's subset at ${problem}`)
    try {
      validateInput = ajv.compile(entry.inputSchema)
    } catch (e) {
      fail(where, `inputSchema: ${e.message}`)
    }
  }
  for (const name of entry.examples ?? []) {
    const file = join(eventsDir, name)
    if (!existsSync(file)) {
      fail(where, `example ${name} does not exist`)
      continue
    }
    const text = readFileSync(file, 'utf8')
    const event = JSON.parse(text)
    counts.examples++
    if (!validateEnvelope(event)) fail(rel(file), `envelope: ${formatErrors(validateEnvelope.errors)}`)
    if (!validatePayload(event.payload)) fail(rel(file), `payload: ${formatErrors(validatePayload.errors)}`)
    if (validateDetails && !validateDetails(event.payload?.details)) {
      fail(rel(file), `details: ${formatErrors(validateDetails.errors)}`)
    }
    if (validateInput && !validateInput(event.payload)) fail(rel(file), `input: ${formatErrors(validateInput.errors)}`)
    if (entry.audit && entry.scope === 'platform' && event.tenantId !== null) fail(rel(file), 'a platform audit event has tenantId null')
    if (entry.audit && entry.scope === 'tenant' && event.tenantId === null) fail(rel(file), 'a tenant audit event has a tenantId')
    if (entry.audit) for (const problem of auditEventProblems(event, entry)) fail(rel(file), problem)
    if (event.eventType !== entry.eventType) fail(rel(file), `eventType ${event.eventType}, catalog says ${entry.eventType}`)
    if (JSON.stringify(Object.keys(event)) !== JSON.stringify(envelopeKeys)) {
      fail(rel(file), `envelope keys out of order: ${Object.keys(event).join(', ')}`)
    }
    if (text !== `${JSON.stringify(event)}\n`) fail(rel(file), 'a golden example is one line of compact JSON, as producers write it')
  }
}

// 4.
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
const collectRefs = (node, refs = []) => {
  if (Array.isArray(node)) node.forEach((n) => collectRefs(n, refs))
  else if (node && typeof node === 'object') {
    for (const [k, v] of Object.entries(node)) {
      if (k === '$ref' && typeof v === 'string') refs.push(v)
      else collectRefs(v, refs)
    }
  }
  return refs
}
const checkRefs = (file, doc, counter) => {
  for (const ref of collectRefs(doc)) {
    counts[counter]++
    const [path, fragment] = ref.split('#')
    if (path === '') {
      if (pointer(doc, fragment ?? '') === undefined) fail(rel(file), `$ref ${ref} does not resolve`)
      continue
    }
    const target = resolve(dirname(file), path)
    if (!existsSync(target)) {
      fail(rel(file), `$ref ${ref} does not exist`)
      continue
    }
    if (fragment && pointer(readData(target), fragment) === undefined) fail(rel(file), `$ref ${ref} does not resolve`)
  }
}
for (const file of walk(join(root, 'asyncapi'), (p) => p.endsWith('.yaml'))) {
  const doc = readData(file)
  for (const ref of collectRefs(doc).filter((r) => !r.startsWith('#'))) {
    counts.asyncapiRefs++
    const target = resolve(dirname(file), ref.split('#')[0])
    if (!existsSync(target)) fail(rel(file), `$ref ${ref} does not exist`)
  }
}
for (const file of walk(join(root, 'openapi'), (p) => p.endsWith('.yaml'))) {
  const doc = readData(file)
  if (!/^3\.1\.\d+$/.test(String(doc.openapi))) fail(rel(file), `openapi ${doc.openapi}: every document is OpenAPI 3.1`)
  checkRefs(file, doc, 'openapiRefs')
}

// 5.
const errorsFile = join(root, 'errors.yaml')
if (existsSync(errorsFile)) {
  const errors = readData(errorsFile)
  const checkErrors = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/errors/error-catalog.v1.schema.json')
  if (!checkErrors(errors)) fail(rel(errorsFile), formatErrors(checkErrors.errors))
  for (const list of ['codes', 'constraints', 'meta', 'findings', 'notServed', 'protocolCodes']) {
    const names = new Set()
    for (const entry of errors[list] ?? []) {
      counts.errorCodes++
      const name = entry.code ?? entry.key
      if (names.has(name)) fail(rel(errorsFile), `${list}: ${name} is listed twice`)
      names.add(name)
    }
  }
  const served = new Set((errors.codes ?? []).map((entry) => entry.code))
  const findings = new Set((errors.findings ?? []).map((entry) => entry.code))
  for (const entry of errors.notServed ?? []) {
    if (served.has(entry.code)) fail(rel(errorsFile), `${entry.code} is in codes and in notServed`)
    if (findings.has(entry.code)) fail(rel(errorsFile), `${entry.code} is in findings and in notServed`)
  }
  for (const code of findings) {
    if (served.has(code)) fail(rel(errorsFile), `${code} is in codes and in findings`)
  }
  // kn-dev spec p4/14: a protocol code (`ui-bridge.v1`'s reply codes) is never an HTTP code too.
  const notServed = new Set((errors.notServed ?? []).map((entry) => entry.code))
  for (const entry of errors.protocolCodes ?? []) {
    if (served.has(entry.code) || findings.has(entry.code) || notServed.has(entry.code)) fail(rel(errorsFile), `${entry.code} is a protocol code and also in codes, findings or notServed`)
  }
}

// 6. The distribution modules' packages (spec p1/10, spec p1/04 Q5; kn-dev spec p4/01 C21): each
// `routes.json` validates against the edge route schema's `routesFile`, with route ids unique
// across every file; each `platform/setting-definitions.json` record (core's and the modules')
// against the setting definition schema, with its key in the package's `settingNamespaces`.
const modulesDir = join(root, 'modules')
const packageOf = (id) => join(modulesDir, id, 'package')
/** A distribution module of `tier` whose every capability is `runtime: native` (kn-dev spec p5/17 C20; `tenant`: kn-dev spec p5/14 C1). */
function nativeOf(id, tier) {
  const manifest = JSON.parse(readFileSync(join(modulesDir, id, 'kn-module.json'), 'utf8'))
  if (manifest.tier !== tier) return false
  const entries = [
    ...(manifest.actions ?? []),
    ...(manifest.jobs ?? []),
    ...(manifest.subscriptions ?? []),
    ...(manifest.provides ?? []).flatMap((port) => port.operations ?? []),
  ]
  return manifest.baseUrl === undefined && entries.every((entry) => entry.runtime === 'native')
}
const nativePlatform = (id) => nativeOf(id, 'platform')
/** A tenant-tier distribution module that tenants install (kn-dev spec p5/14 C1). */
const nativeTenant = (id) => nativeOf(id, 'tenant')
/** A module that registers its own version from its migrate step and is not in `index.json` (kn-dev spec p5/17 C9, p5/14 C6): a native platform or tenant module with routes. */
const selfSeeded = (id) => (nativePlatform(id) || nativeTenant(id)) && existsSync(join(packageOf(id), 'module-routes.json'))
const routeIds = new Set()
counts.packageFiles = 0
for (const file of walk(modulesDir, (p) => p.endsWith('/package/routes.json'))) {
  counts.packageFiles++
  const doc = readData(file)
  const check = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/internal/edge-route.v1.schema.json#/$defs/routesFile')
  if (!check(doc)) fail(rel(file), formatErrors(check.errors))
  for (const route of doc.routes ?? []) {
    if (routeIds.has(route.id)) fail(rel(file), `route id ${route.id} is declared twice`)
    routeIds.add(route.id)
  }
}
// Core-owned and module-owned package examples use the same definition/namespace contract.
const definitionFiles = [join(root, 'packages'), modulesDir].flatMap((dir) => walk(dir, (p) => p.endsWith('/platform/setting-definitions.json')))
for (const file of definitionFiles) {
  counts.packageFiles++
  const doc = readData(file)
  const manifest = readData(join(dirname(dirname(file)), 'package.json'))
  const namespaces = new Set(manifest.settingNamespaces ?? [])
  const check = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/settings/setting-definition.v1.schema.json')
  const checkSchema = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/settings/definition-schema.v1.schema.json')
  for (const [i, record] of (doc.records ?? []).entries()) {
    if (!check(record)) fail(`${rel(file)} records[${i}]`, formatErrors(check.errors))
    if (!checkSchema(record.schema)) fail(`${rel(file)} records[${i}].schema`, formatErrors(checkSchema.errors))
    if (!namespaces.has(String(record.key).split('.')[0])) fail(`${rel(file)} records[${i}]`, `${record.key} is outside the package's settingNamespaces`)
  }
}
// The seeded `shell` profile allows the shell's inline import map by its hash, which the edge fills
// into {scriptHashes} from the shell's Kn-Script-Hashes response header (spec p2/09a C4, D3).
{
  const file = join(packageOf('kn-edge'), 'platform/setting-definitions.json')
  const record = (readData(file).records ?? []).find((r) => r.key === 'edge.response-headers')
  const csp = record?.default?.shell?.['Content-Security-Policy'] ?? ''
  if (!/(?:^|;\s*)script-src 'self' 'wasm-unsafe-eval' \{scriptHashes\};/.test(csp)) fail(rel(file), "the seeded shell CSP's script-src is not 'self' 'wasm-unsafe-eval' {scriptHashes}")
  // The images the shell may load come from edge.image-origins (spec p2/05 D11); its default []
  // keeps img-src 'self' data:.
  if (!/(?:^|;\s*)img-src 'self' data: \{imageOrigins\};/.test(csp)) fail(rel(file), "the seeded shell CSP's img-src is not 'self' data: {imageOrigins}")
  const pattern = new RegExp(record?.schema?.additionalProperties?.additionalProperties?.pattern ?? '^$')
  for (const [profile, headers] of Object.entries(record?.default ?? {})) {
    for (const [name, value] of Object.entries(headers)) {
      if (!pattern.test(value)) fail(rel(file), `edge.response-headers default ${profile}.${name} breaks the value pattern`)
    }
  }
}

// 7. The API prefix list (spec p1/08 Routing contract, finding 22). kn-core reserves each segment as
// a collection name and serves its own static segments itself, so a listed segment that is the first
// segment of a static `/api/<segment>/…` path in openapi/core/*.yaml (under the tenant server
// `/{tenantSlug}`) is a mistake.
const prefixesFile = join(root, 'public-api/api-prefixes.yaml')
if (existsSync(prefixesFile)) {
  const doc = readData(prefixesFile)
  const check = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/public-api/api-prefixes.v1.schema.json')
  if (!check(doc)) fail(rel(prefixesFile), formatErrors(check.errors))
  const coreStatic = new Set()
  for (const file of walk(join(root, 'openapi/core'), (p) => p.endsWith('.yaml'))) {
    const api = readData(file)
    // A root route (server `/`, such as the module JWKS of kn-dev spec p4/02 C6) is not under a
    // tenant's `/{slug}/api/`, so it reserves no tenant segment.
    if ((api.servers ?? []).every((server) => server.url === '/')) continue
    for (const path of Object.keys(api.paths ?? {})) {
      const segment = path.split('/')[2]
      if (path.startsWith('/api/') && segment && !segment.startsWith('{')) coreStatic.add(segment)
    }
  }
  const segments = (doc.prefixes ?? []).map((p) => p.segment)
  counts.apiPrefixes = segments.length
  segments.forEach((segment, i) => {
    if (segments.indexOf(segment) !== i) fail(rel(prefixesFile), `${segment} is listed twice`)
    if (i > 0 && segments[i - 1] > segment) fail(rel(prefixesFile), `${segment} is out of order: the list is sorted by segment`)
    if (coreStatic.has(segment)) fail(rel(prefixesFile), `${segment} is a kn-core static segment (openapi/core), not a prefix of another owner`)
  })
} else {
  fail('public-api/api-prefixes.yaml', 'missing')
}

// 8. Canonical serialization vectors. kn-core's unit test reproduces compact and pretty from input
// (numbers need Java's Double.toString, which JSON.parse cannot see); this checks what JavaScript
// can: the layout, the key order and the value.
const codePointCompare = (a, b) => {
  const x = Array.from(a)
  const y = Array.from(b)
  for (let i = 0; i < Math.min(x.length, y.length); i++) {
    const d = x[i].codePointAt(0) - y[i].codePointAt(0)
    if (d !== 0) return d
  }
  return x.length - y.length
}
// Re-indents compact canonical JSON; returns null when it finds whitespace outside a string or
// an object whose keys are not in code-point order.
const canonicalPretty = (text) => {
  let out = ''
  let depth = 0
  let inString = false
  let escaped = false
  let token = ''
  const keys = []
  const pad = () => '  '.repeat(depth)
  for (let i = 0; i < text.length; i++) {
    const c = text[i]
    if (inString) {
      out += c
      if (escaped) escaped = false
      else if (c === '\\') escaped = true
      else if (c === '"') inString = false
      else token += c
      if (!inString) {
        const frame = keys[keys.length - 1]
        if (frame && frame.expectKey) {
          const key = JSON.parse(`"${text.slice(frame.start, i)}"`)
          if (frame.last !== null && codePointCompare(frame.last, key) >= 0) return null
          frame.last = key
          frame.expectKey = false
        }
      }
      continue
    }
    if (/\s/.test(c)) return null
    if (c === '"') {
      inString = true
      out += c
      const frame = keys[keys.length - 1]
      if (frame && frame.expectKey) frame.start = i + 1
    } else if (c === '{' || c === '[') {
      const close = c === '{' ? '}' : ']'
      if (text[i + 1] === close) {
        out += c + close
        i++
        continue
      }
      keys.push(c === '{' ? { expectKey: true, last: null, start: 0 } : { expectKey: false, array: true })
      depth++
      out += `${c}\n${pad()}`
    } else if (c === '}' || c === ']') {
      keys.pop()
      depth--
      out += `\n${pad()}${c}`
    } else if (c === ',') {
      const frame = keys[keys.length - 1]
      if (frame && !frame.array) frame.expectKey = true
      out += `,\n${pad()}`
    } else if (c === ':') {
      out += ': '
    } else {
      out += c
    }
  }
  return `${out}\n`
}
const sortedValue = (v) =>
  Array.isArray(v)
    ? v.map(sortedValue)
    : v !== null && typeof v === 'object'
      ? Object.fromEntries(Object.keys(v).sort(codePointCompare).map((k) => [k, sortedValue(v[k])]))
      : v
const vectorsFile = join(root, 'schemas/config/canonical-vectors.json')
counts.canonicalVectors = 0
if (existsSync(vectorsFile)) {
  const doc = readData(vectorsFile)
  for (const [i, v] of (doc.vectors ?? []).entries()) {
    const where = `${rel(vectorsFile)} vectors[${i}] (${v.name})`
    counts.canonicalVectors++
    if (typeof v.input !== 'string' || typeof v.compact !== 'string' || typeof v.pretty !== 'string') {
      fail(where, 'input, compact and pretty must be strings')
      continue
    }
    const pretty = canonicalPretty(v.compact)
    if (pretty === null) fail(where, 'compact has whitespace outside a string or keys out of code-point order')
    else if (pretty !== v.pretty) fail(where, `pretty is not compact re-indented:\n${pretty}`)
    let input
    let compact
    try {
      input = JSON.parse(v.input)
      compact = JSON.parse(v.compact)
    } catch (e) {
      fail(where, `does not parse: ${e.message}`)
      continue
    }
    if (JSON.stringify(sortedValue(input)) !== JSON.stringify(sortedValue(compact))) fail(where, 'compact is not the same value as input')
  }
} else {
  fail('schemas/config/canonical-vectors.json', 'missing')
}

// 9. Config type schemas: the meta-schema's examples and the published types/ files.
const metaId = 'https://schemas.kelta.io/kn-protocol/schemas/config/config-type-schema.v1.schema.json'
const checkConfigType = ajv.getSchema(metaId)
counts.configTypes = 0
const configTypeSchemas = [
  ...(byFile.get(join(root, 'schemas/config/config-type-schema.v1.schema.json'))?.examples ?? []).map((schema, i) => [
    `schemas/config/config-type-schema.v1.schema.json examples[${i}]`,
    schema,
    null,
  ]),
  ...walk(join(root, 'schemas/config/types'), (p) => p.endsWith('.schema.json')).map((file) => [rel(file), byFile.get(file), file]),
]
for (const [where, schema, file] of configTypeSchemas) {
  if (!schema) continue
  counts.configTypes++
  // An example was validated against the meta-schema in step 2.
  if (file !== null && !checkConfigType(schema)) fail(where, `not a config type schema: ${formatErrors(checkConfigType.errors)}`)
  {
    // Compiled alone: an example's $id is the one its types/ file will have, and a types/ file
    // embeds the schemas it names.
    try {
      const alone = new Ajv2020({ strict: true, strictTypes: false, strictRequired: false })
      addFormats(alone)
      alone.addVocabulary(KN_VOCABULARY)
      compileStandalone(alone, schema)
    } catch (e) {
      fail(where, `does not compile: ${e.message}`)
    }
  }
  if (file !== null) {
    const text = readFileSync(file, 'utf8')
    const pretty = canonicalPretty(JSON.stringify(sortedValue(schema)))
    if (text !== pretty) fail(where, 'not in canonical pretty form (schemas/config/README.md → Canonical serialization)')
    const name = `${schema['x-kn-type']}.v`
    if (!file.endsWith(`/types/${schema.$id?.split('/').pop()}`) || !schema.$id?.split('/').pop()?.startsWith(name)) {
      fail(where, `file name must be the $id's last segment, <x-kn-type>.v<N>.schema.json`)
    }
  }
}

// 10. Collection type schemas (spec p2/10): a config type schema is a collection schema too, and
// the meta-schema's examples compile alone. (Its examples were validated against it in step 2.)
const collectionMetaId = 'https://schemas.kelta.io/kn-protocol/schemas/metadata/collection-type-schema.v1.schema.json'
const checkCollectionType = ajv.getSchema(collectionMetaId)
for (const [where, schema] of configTypeSchemas) {
  if (!schema) continue
  if (!checkCollectionType(schema)) fail(where, `not a collection type schema: ${formatErrors(checkCollectionType.errors)}`)
}
for (const [i, schema] of (byFile.get(join(root, 'schemas/metadata/collection-type-schema.v1.schema.json'))?.examples ?? []).entries()) {
  try {
    const alone = new Ajv2020({ strict: true, strictTypes: false, strictRequired: false })
    addFormats(alone)
    alone.addVocabulary(KN_VOCABULARY)
    alone.compile(schema)
  } catch (e) {
    fail(`schemas/metadata/collection-type-schema.v1.schema.json examples[${i}]`, `does not compile: ${e.message}`)
  }
}

// P2.09: the exact generated shell catalog, validated as descriptors and canonical data.
{
  const file = join(root, 'packages/core/records/components.json')
  if (!existsSync(file)) fail(rel(file), 'missing component catalog')
  else {
    const doc = readData(file)
    const validate = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/ui/component.v1.schema.json')
    for (const problem of catalogProblems(doc, validate)) fail(rel(file), problem)
    if (readFileSync(file, 'utf8') !== canonicalPretty(JSON.stringify(sortedValue(doc)))) fail(rel(file), 'not in canonical pretty form')
    counts.packageFiles++
  }
}

// kn-dev spec ops/ui-portability R13: each renderer manifest is a renderer-manifest.v1, its lists
// sorted (canonical); scripts/ui_portability.py checks it against the catalog.
{
  const validate = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/ui/renderer-manifest.v1.schema.json')
  for (const file of [join(root, '../kn-shell/catalog/renderer-web.json')]) {
    if (!existsSync(file)) {
      fail(rel(file), 'missing renderer manifest')
      continue
    }
    const doc = readData(file)
    if (!validate(doc)) fail(rel(file), formatErrors(validate.errors))
    const lists = [...Object.values(doc.components ?? {}), doc.menuActions ?? []]
    if (lists.some((list) => JSON.stringify(list) !== JSON.stringify([...list].sort()))) fail(rel(file), 'lists are not sorted')
  }
}

// 11. Module manifests and the distribution's modules (kn-dev spec p4/01 C1–C7, C21, Annex D).
counts.moduleManifests = 0
{
  const validateManifest = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/module/manifest.v2.schema.json')
  const validateDocument = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/module/package-document.v1.schema.json')
  const examples = join(root, 'schemas/module/examples')
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b)
  for (const kind of ['valid', 'invalid']) {
    const dir = join(examples, kind)
    const expectations = readData(join(dir, 'expectations.json'))
    const files = readdirSync(dir).filter((name) => name.endsWith('.json') && name !== 'expectations.json')
    for (const name of files) {
      const fixture = name.replace(/\.json$/, '')
      const where = `schemas/module/examples/${kind}/${name}`
      const expectation = expectations[fixture]
      counts.moduleManifests++
      if (!expectation) {
        fail(where, 'has no entry in expectations.json')
        continue
      }
      const problems = manifestProblems(readData(join(dir, name)), expectation.source, validateManifest)
      if (kind === 'valid') {
        if (problems.length > 0) fail(where, `a valid manifest fails: ${JSON.stringify(problems)}`)
        continue
      }
      const wanted = { code: expectation.code, ...(expectation.constraint ? { constraint: expectation.constraint } : {}), pointer: expectation.pointer }
      if (!problems.some((p) => same(p, wanted))) fail(where, `expected ${JSON.stringify(wanted)}, got ${JSON.stringify(problems)}`)
      if (problems.some((p) => p.code !== wanted.code)) fail(where, `every problem is ${wanted.code}: ${JSON.stringify(problems)}`)
    }
    for (const fixture of Object.keys(expectations)) {
      if (!files.includes(`${fixture}.json`)) fail(`schemas/module/examples/${kind}/expectations.json`, `${fixture} has no file`)
    }
  }

  // The distribution's modules: canonical documents, pinned digests, seed-valid manifests, the index.
  const ids = moduleIds()
  const index = readData(join(modulesDir, 'index.json'))
  if (!same(index, { formatVersion: 1, modules: index.modules }) || !Array.isArray(index.modules)) fail('modules/index.json', 'is {"formatVersion": 1, "modules": [<id>…]}')
  else if (!same([...index.modules].sort(), ids.filter((id) => index.modules.includes(id) || !selfSeeded(id)))) fail('modules/index.json', `lists ${index.modules.join(', ')}; the directories are ${ids.join(', ')} (an unlisted one must be a self-seeded platform module, kn-dev spec p5/17 C9)`)
  else if (readFileSync(join(modulesDir, 'index.json'), 'utf8') !== `${JSON.stringify(index, null, 2)}\n`) fail('modules/index.json', 'is two-space JSON with a final newline')
  for (const { id, document, manifest } of expectedModules()) {
    const where = `modules/${id}`
    counts.moduleManifests++
    const documentText = readFileSync(join(modulesDir, id, DOCUMENT), 'utf8')
    const manifestText = readFileSync(join(modulesDir, id, MANIFEST), 'utf8')
    if (documentText !== document) fail(`${where}/${DOCUMENT}`, 'is not the canonical build of package/: run node scripts/module-packages.mjs')
    if (manifestText !== manifest) fail(`${where}/${MANIFEST}`, 'does not pin kn-package.json\'s digest or is not two-space JSON: run node scripts/module-packages.mjs')
    const parsed = JSON.parse(manifestText)
    if (parsed.id !== id) fail(`${where}/${MANIFEST}`, `id ${parsed.id} is not its directory`)
    if (parsed.package?.sha256 !== sha256Hex(documentText)) fail(`${where}/${MANIFEST}`, 'package.sha256 is not the digest of kn-package.json')
    for (const problem of manifestProblems(parsed, 'seed', validateManifest)) fail(`${where}/${MANIFEST}`, JSON.stringify(problem))
    const doc = JSON.parse(documentText)
    if (!validateDocument(doc)) fail(`${where}/${DOCUMENT}`, formatErrors(validateDocument.errors))
    const packageJson = doc.files?.find((f) => f.path === 'package.json')
    if (!packageJson || JSON.parse(packageJson.content).id !== id) fail(`${where}/package/package.json`, `its id is not ${id}`)
  }

  // A changed module bumps its version against main (C21). CI fetches origin/main (the root ci.yml
  // protocol job); `./` keeps each path relative to kn-protocol/, not the repository root. Without
  // it the check is skipped and says so.
  const git = (...args) => execFileSync('git', ['-C', root, ...args], { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] })
  let main = null
  try {
    main = git('rev-parse', '--verify', '--quiet', 'origin/main^{commit}').trim()
  } catch {
    console.log('note: origin/main is not available; the module version-bump check is skipped')
  }
  if (main) {
    for (const id of ids) {
      let before
      try {
        before = { manifest: git('show', `${main}:./modules/${id}/${MANIFEST}`), document: git('show', `${main}:./modules/${id}/${DOCUMENT}`) }
      } catch {
        continue
      }
      const manifestNow = readFileSync(join(modulesDir, id, MANIFEST), 'utf8')
      const documentNow = readFileSync(join(modulesDir, id, DOCUMENT), 'utf8')
      if (manifestNow === before.manifest && documentNow === before.document) continue
      const was = JSON.parse(before.manifest).version
      if (JSON.parse(manifestNow).version === was) fail(`modules/${id}/${MANIFEST}`, `its files changed against main while its version stayed ${was}: bump it`)
    }
  }
}

// 12. Module routes files (kn-dev spec p4/06 C1–C3).
counts.moduleRoutes = 0
{
  const validateFile = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/module/module-routes.v1.schema.json')
  const validateRoute = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/internal/edge-route.v1.schema.json#/$defs/route')
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b)
  const examples = join(root, 'schemas/module/examples/module-routes')
  for (const kind of ['valid', 'invalid']) {
    const dir = join(examples, kind)
    const expectations = readData(join(dir, 'expectations.json'))
    const files = readdirSync(dir).filter((name) => name.endsWith('.json') && name !== 'expectations.json')
    for (const name of files) {
      const fixture = name.replace(/\.json$/, '')
      const where = `schemas/module/examples/module-routes/${kind}/${name}`
      const expectation = expectations[fixture]
      counts.moduleRoutes++
      if (!expectation) {
        fail(where, 'has no entry in expectations.json')
        continue
      }
      const file = readData(join(dir, name))
      const problems = moduleRoutesProblems(file, validateFile)
      if (kind === 'invalid') {
        if (!same(problems, [expectation])) fail(where, `expected ${JSON.stringify([expectation])}, got ${JSON.stringify(problems)}`)
        continue
      }
      if (problems.length > 0) {
        fail(where, `a valid file fails: ${JSON.stringify(problems)}`)
        continue
      }
      const derived = compileModuleRoutes(expectation.moduleId, file)
      if (!same(derived, expectation.derived)) fail(where, `its derived routes are not expectations.json's: ${JSON.stringify(derived)}`)
      for (const route of derived) {
        if (!validateRoute(route)) fail(where, `derived route ${route.id}: ${formatErrors(validateRoute.errors)}`)
      }
    }
    for (const fixture of Object.keys(expectations)) {
      if (!files.includes(`${fixture}.json`)) fail(`schemas/module/examples/module-routes/${kind}/expectations.json`, `${fixture} has no file`)
    }
  }
  // C2: a distribution module's routes are the edge's `routes.json`; it holds no module routes file,
  // but for a platform module whose capabilities are all native (kn-dev spec p5/17 C20): then every
  // route is `auth: required` and `kind: http`, and the file passes the module routes checks.
  for (const id of moduleIds()) {
    const file = join(packageOf(id), MODULE_ROUTES_FILE)
    if (!existsSync(file)) continue
    const where = `modules/${id}/package/${MODULE_ROUTES_FILE}`
    const tenant = nativeTenant(id)
    if (!nativePlatform(id) && !tenant) {
      fail(where, 'a distribution module holds no module-routes.json but a native platform or tenant module (kn-dev spec p5/17 C20, p5/14 C1): its routes are routes.json')
      continue
    }
    const routes = readData(file)
    const problems = moduleRoutesProblems(routes, validateFile)
    if (problems.length > 0) fail(where, JSON.stringify(problems))
    for (const [i, route] of (routes.routes ?? []).entries()) {
      // Kn-dev spec p5/14 C1: an installed native version's routes are http or sse.
      if (tenant) {
        if ((route.kind ?? 'http') === 'ws') fail(where, `routes[${i}]: an installed native module's route is http or sse (kn-dev spec p5/14 C1)`)
        continue
      }
      if (route.auth !== 'required' || (route.kind ?? 'http') !== 'http') fail(where, `routes[${i}]: a platform module's route is auth required and kind http (kn-dev spec p5/17 C20)`)
    }
  }
}

// 13. The module surface (kn-dev spec p4/08 C12, Annex A).
{
  const file = join(root, MODULE_SURFACE_FILE)
  const validateSurface = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/ui/module-surface.v1.schema.json')
  const doc = readData(file)
  if (!validateSurface(doc)) fail(MODULE_SURFACE_FILE, formatErrors(validateSurface.errors))
  else {
    let base = null
    try {
      base = JSON.parse(execFileSync('git', ['show', `origin/main:./${MODULE_SURFACE_FILE}`], { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }))
    } catch {
      base = null // not on main yet, or no origin/main in this checkout
    }
    for (const problem of surfaceProblems(doc, base)) fail(MODULE_SURFACE_FILE, problem)
    if (readFileSync(file, 'utf8') !== `${JSON.stringify(doc, null, 2)}\n`) fail(MODULE_SURFACE_FILE, 'not in two-space pretty form')
  }
}

// 14. The component vectors (kn-dev spec p4/08 C7, C17): every descriptor is a `component.v1`,
// every compiled contract is the UI manifest's `componentContract`.
{
  const validateDescriptor = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/ui/component.v1.schema.json')
  const validateContract = ajv.compile({ $ref: 'https://schemas.kelta.io/kn-protocol/schemas/ui/ui-manifest.v1.schema.json#/$defs/componentContract' })
  const contracts = readData(join(root, 'schemas/ui/component-contract-vectors.json'))
  for (const vector of contracts.vectors) {
    if (!validateDescriptor(vector.descriptor)) fail(`component-contract-vectors.json ${vector.name}`, formatErrors(validateDescriptor.errors))
    if (!validateContract(vector.contract)) fail(`component-contract-vectors.json ${vector.name}`, formatErrors(validateContract.errors))
  }
  const compat = readData(join(root, 'schemas/ui/component-compat-vectors.json'))
  for (const vector of compat.vectors) {
    for (const side of ['before', 'after']) {
      if (!validateDescriptor(vector[side])) fail(`component-compat-vectors.json ${vector.name} ${side}`, formatErrors(validateDescriptor.errors))
    }
  }
}

// 15. The ui-bridge.v1 vectors and the isolated frame vectors (kn-dev spec p4/14 Annex A, B).
{
  const id = 'https://schemas.kelta.io/kn-protocol/schemas/ui/ui-bridge.v1.schema.json'
  const whole = ajv.getSchema(id)
  const doc = readData(join(root, BRIDGE_VECTORS_FILE))
  for (const vector of doc.valid ?? []) {
    const message = hydrate(vector.message)
    const check = ajv.getSchema(`${id}#/$defs/${vector.def}`)
    if (!check) fail(`${BRIDGE_VECTORS_FILE} ${vector.name}`, `no $defs/${vector.def}`)
    else if (!check(message)) fail(`${BRIDGE_VECTORS_FILE} ${vector.name}`, formatErrors(check.errors))
    if (!whole(message)) fail(`${BRIDGE_VECTORS_FILE} ${vector.name}`, formatErrors(whole.errors))
  }
  for (const vector of doc.invalid ?? []) {
    if (whole(hydrate(vector.message))) fail(`${BRIDGE_VECTORS_FILE} ${vector.name}`, `an invalid message passes ui-bridge.v1 (${vector.why})`)
  }
  const framesFile = 'schemas/ui/isolated-frame-vectors.json'
  const validateBundle = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/ui/ui-bundle-manifest.v1.schema.json')
  for (const vector of readData(join(root, framesFile)).vectors ?? []) {
    const where = `${framesFile} ${vector.name}`
    if (sha256Hex(vector.manifestText) !== vector.uiSha256) fail(where, 'uiSha256 is not the digest of manifestText')
    const manifest = JSON.parse(vector.manifestText)
    if (!validateBundle(manifest)) fail(where, formatErrors(validateBundle.errors))
    for (const frame of vector.frames ?? []) {
      try {
        const got = frameDocument({ slug: vector.slug, moduleId: vector.moduleId, uiSha256: vector.uiSha256, key: frame.key, manifest })
        for (const member of ['path', 'document', 'importMap', 'scriptHashes', 'etag']) {
          if (got[member] !== frame[member]) fail(`${where} ${frame.key}`, `${member} is not scripts/isolated-frame.mjs's`)
        }
      } catch (error) {
        fail(`${where} ${frame.key}`, error.message)
      }
    }
  }
}

if (failures.length > 0) {
  for (const f of failures) console.error(`FAIL ${f}`)
  process.exit(1)
}
console.log(
  `ok: ${counts.schemas} schemas, ${counts.examples} examples, ${counts.catalogEntries} event types, ${counts.asyncapiRefs} asyncapi refs, ${counts.openapiRefs} openapi refs, ${counts.errorCodes} error codes, ${counts.packageFiles} package files, ${counts.apiPrefixes} api prefixes, ${counts.canonicalVectors} canonical vectors, ${counts.configTypes} config type schemas, ${counts.moduleManifests} module manifests, ${counts.moduleRoutes} module routes files`,
)
