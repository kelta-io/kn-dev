#!/usr/bin/env node
// Validates every JSON Schema contract in this repo:
//
//   1. every *.schema.json compiles (JSON Schema 2020-12, ajv strict mode) and has an $id;
//   2. every `examples` entry inside a schema validates against that schema;
//   3. schemas/events/event-types.v1.yaml validates against its schema, names payload schemas
//      that exist, and each example file it names validates against the envelope and its
//      payload schema, with the envelope's keys in the contract's order and the eventType
//      the catalog entry names;
//   4. every relative file $ref in asyncapi/*.yaml and openapi/**/*.yaml points at a file that
//      exists, and a `#/…` fragment after it at a member of that file; every OpenAPI document
//      is version 3.1 and every local `#/…` $ref in it resolves;
//   5. errors.yaml validates against schemas/errors/error-catalog.v1.schema.json and lists each
//      code once, a `notServed` code never also in `codes`;
//   6. the system-module packages (below);
//   7. public-api/api-prefixes.yaml validates against its schema, is sorted by segment, names each
//      segment once, and holds no first segment of a kn-core static `/api/` route.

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
const formatErrors = (errors) => (errors ?? []).map((e) => `${e.instancePath || '/'} ${e.keyword}: ${e.message}`).join('; ')

// 1 + 2.
const schemaFiles = walk(join(root, 'schemas'), (p) => p.endsWith('.schema.json'))
const byFile = new Map()
for (const file of schemaFiles) {
  const schema = readData(file)
  if (!schema.$id) {
    fail(rel(file), 'a schema needs an $id')
    continue
  }
  ajv.addSchema(schema)
  byFile.set(file, schema)
}
for (const [file, schema] of byFile) {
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
  for (const list of ['codes', 'constraints', 'meta', 'notServed']) {
    const names = new Set()
    for (const entry of errors[list] ?? []) {
      counts.errorCodes++
      const name = entry.code ?? entry.key
      if (names.has(name)) fail(rel(errorsFile), `${list}: ${name} is listed twice`)
      names.add(name)
    }
  }
  const served = new Set((errors.codes ?? []).map((entry) => entry.code))
  for (const entry of errors.notServed ?? []) {
    if (served.has(entry.code)) fail(rel(errorsFile), `${entry.code} is in codes and in notServed`)
  }
}

// 6. System-module packages (spec p1/10, spec p1/04 Q5): each `routes.json` validates against the
// edge route schema's `routesFile`, with route ids unique across every file; each
// `platform/setting-definitions.json` record against the setting definition schema, with its
// key in the package's `settingNamespaces`.
const packagesDir = join(root, 'packages/system-modules')
const routeIds = new Set()
counts.packageFiles = 0
for (const file of walk(packagesDir, (p) => p.endsWith('/routes.json'))) {
  counts.packageFiles++
  const doc = readData(file)
  const check = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/internal/edge-route.v1.schema.json#/$defs/routesFile')
  if (!check(doc)) fail(rel(file), formatErrors(check.errors))
  for (const route of doc.routes ?? []) {
    if (routeIds.has(route.id)) fail(rel(file), `route id ${route.id} is declared twice`)
    routeIds.add(route.id)
  }
}
for (const file of walk(packagesDir, (p) => p.endsWith('/platform/setting-definitions.json'))) {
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

// 7. The API prefix list (spec p1/08 Routing contract, finding 22). kn-core reserves each segment as
// a collection name and serves its own static segments itself, so a listed segment that is the first
// segment of a static `/api/<segment>/…` path in openapi/core/*.yaml is a mistake.
const prefixesFile = join(root, 'public-api/api-prefixes.yaml')
if (existsSync(prefixesFile)) {
  const doc = readData(prefixesFile)
  const check = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/public-api/api-prefixes.v1.schema.json')
  if (!check(doc)) fail(rel(prefixesFile), formatErrors(check.errors))
  const coreStatic = new Set()
  for (const file of walk(join(root, 'openapi/core'), (p) => p.endsWith('.yaml'))) {
    for (const path of Object.keys(readData(file).paths ?? {})) {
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

if (failures.length > 0) {
  for (const f of failures) console.error(`FAIL ${f}`)
  process.exit(1)
}
console.log(
  `ok: ${counts.schemas} schemas, ${counts.examples} examples, ${counts.catalogEntries} event types, ${counts.asyncapiRefs} asyncapi refs, ${counts.openapiRefs} openapi refs, ${counts.errorCodes} error codes, ${counts.packageFiles} package files, ${counts.apiPrefixes} api prefixes`,
)
