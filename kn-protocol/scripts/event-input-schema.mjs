#!/usr/bin/env node
// The `inputSchema` of a triggerable event-types entry (kn-dev spec p3/09 C2): the JSON Schema of
// `$.input` for the event runs it starts, which is the entry's payload schema with `details`
// replaced by its `detailsSchema`, in the JSON Schema subset kn-core validates (spec p1/04 →
// Definition contract): a nullable `oneOf` becomes a type list, and `$schema`, `$id`, `title`,
// `examples` and the payload's own `description` go. A run's input holds wire ids (kn-dev spec p10/09 R37):
// a stored `format: uuid` whose schema names its prefix (`x-kn-id-prefix`, or `x-kn-id-prefix-from` a sibling)
// becomes the wire id pattern, and kn-core converts the payload by the same annotations. validate.mjs fails when an entry's `inputSchema` differs from this; `--write` rewrites the
// `inputSchema:` line of every triggerable entry in event-types.v1.yaml.

import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import YAML from 'yaml'

/** A wire id (schemas/wire-id.v1.schema.json). */
const WIRE_ID = '^[a-z]{3}_[0-9A-Za-z]{22}$'

/** The keywords kn-core's JSON Schema subset takes (core-catalogs `json_schema::ALLOWED_KEYWORDS`). */
export const SUBSET_KEYWORDS = new Set([
  'type', 'enum', 'const', 'minimum', 'maximum', 'exclusiveMinimum', 'exclusiveMaximum', 'multipleOf',
  'minLength', 'maxLength', 'pattern', 'format', 'items', 'minItems', 'maxItems', 'uniqueItems',
  'properties', 'required', 'additionalProperties', 'title', 'description', 'examples',
  // Every `x-kn-*` annotation passes; this is the one the payload schemas use.
  'x-kn-internal-id', 'x-kn-id-prefix', 'x-kn-id-prefix-from',
])

/** The formats kn-core validates a value against. */
export const SUBSET_FORMATS = new Set(['uri', 'email', 'hostname', 'ipv4', 'ipv6', 'cidr', 'date-time', 'uuid'])

const DROPPED = new Set(['$schema', '$id', 'title', 'examples'])

function subset(node) {
  if (Array.isArray(node)) return node.map(subset)
  if (!node || typeof node !== 'object') return node
  const nullable = Array.isArray(node.oneOf) && node.oneOf.length === 2 && node.oneOf.find((s) => s.type === 'null')
  if (nullable) {
    const { oneOf, ...rest } = node
    const other = subset(oneOf.find((s) => s !== nullable))
    const types = Array.isArray(other.type) ? other.type : [other.type]
    return { ...other, ...subset(rest), type: [...types, 'null'] }
  }
  const out = {}
  for (const [key, value] of Object.entries(node)) {
    if (DROPPED.has(key)) continue
    if (key === 'properties') out.properties = Object.fromEntries(Object.entries(value).map(([k, v]) => [k, subset(v)]))
    else out[key] = subset(value)
  }
  return out
}

/** `schema` with every stored id that names its prefix as a wire id. */
function wireForm(schema) {
  if (Array.isArray(schema)) return schema.map(wireForm)
  if (!schema || typeof schema !== 'object') return schema
  const annotated = schema.format === 'uuid' && ('x-kn-id-prefix' in schema || 'x-kn-id-prefix-from' in schema)
  const out = {}
  for (const [key, value] of Object.entries(schema)) {
    if (annotated && key === 'x-kn-internal-id') continue
    if (annotated && key === 'format') out.pattern = WIRE_ID
    else out[key] = wireForm(value)
  }
  return out
}

/** Each place `schema` still holds a stored UUID: a triggerable entry's input has none. */
export function storedIds(schema, path = '') {
  if (!schema || typeof schema !== 'object') return []
  const here = schema.format === 'uuid' ? [path || '/'] : []
  return [...here, ...Object.entries(schema).flatMap(([key, value]) => storedIds(value, `${path}/${key}`))]
}

const ALPHABET = '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz'

/** The wire id of `uuid` (kn-dev spec p10/09 R2); text that is no UUID stays. */
export function wireId(prefix, uuid) {
  if (!/^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/i.test(uuid)) return uuid
  let value = BigInt(`0x${uuid.replaceAll('-', '')}`)
  let body = ''
  for (let i = 0; i < 22; i++) {
    body = ALPHABET[Number(value % 62n)] + body
    value /= 62n
  }
  return `${prefix}_${body}`
}

/**
 * `payload` as a run's input: what kn-core's `core_flow_runs::wire_input` makes of it, with
 * `collections` the prefix of each collection by name.
 */
export function wireInput(schema, payload, collections, siblings = {}) {
  if (Array.isArray(payload)) return payload.map((item) => wireInput(schema?.items, item, collections))
  if (payload && typeof payload === 'object') {
    return Object.fromEntries(Object.entries(payload).map(([key, value]) => [key, wireInput(schema?.properties?.[key], value, collections, payload)]))
  }
  if (typeof payload !== 'string' || !schema) return payload
  const from = schema['x-kn-id-prefix-from']
  const prefix = schema['x-kn-id-prefix'] ?? (from && (from.prefixes ?? collections)[siblings[from.member]])
  return prefix ? wireId(prefix, payload) : payload
}

/** The input schema of an entry whose payload schema is `payload`. */
export function inputSchemaOf(payload, detailsSchema) {
  const { description, ...schema } = subset(payload)
  schema.properties = { ...schema.properties, details: detailsSchema }
  return wireForm(schema)
}

/** Each place `schema` steps outside the subset, as `<path>: <keyword>`. */
export function subsetProblems(schema, path = '') {
  if (!schema || typeof schema !== 'object' || Array.isArray(schema)) return []
  const problems = []
  for (const [key, value] of Object.entries(schema)) {
    if (!SUBSET_KEYWORDS.has(key)) problems.push(`${path || '/'}: ${key}`)
    if (key === 'format' && !SUBSET_FORMATS.has(value)) problems.push(`${path || '/'}: format ${value}`)
    if (key === 'properties') {
      for (const [name, member] of Object.entries(value)) problems.push(...subsetProblems(member, `${path}/properties/${name}`))
    }
    if (key === 'items') problems.push(...subsetProblems(value, `${path}/items`))
  }
  return problems
}

if (process.argv[1] === fileURLToPath(import.meta.url) && process.argv.includes('--write')) {
  const eventsDir = join(dirname(fileURLToPath(import.meta.url)), '../schemas/events')
  const file = join(eventsDir, 'event-types.v1.yaml')
  const catalog = YAML.parse(readFileSync(file, 'utf8'))
  const lines = readFileSync(file, 'utf8').split('\n')
  let current = null
  for (let i = 0; i < lines.length; i++) {
    const name = lines[i].match(/^ {2}- eventType: (\S+)$/)?.[1]
    if (name) current = catalog.eventTypes.find((entry) => entry.eventType === name)
    if (current?.triggerable && /^ {4}inputSchema: /.test(lines[i])) {
      const payload = JSON.parse(readFileSync(join(eventsDir, current.payload), 'utf8'))
      lines[i] = `    inputSchema: ${JSON.stringify(inputSchemaOf(payload, current.detailsSchema))}`
    }
  }
  writeFileSync(file, lines.join('\n'))
}
