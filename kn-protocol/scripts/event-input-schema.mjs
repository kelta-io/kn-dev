#!/usr/bin/env node
// The `inputSchema` of a triggerable event-types entry (kn-dev spec p3/09 C2): the JSON Schema of
// `$.input` for the event runs it starts, which is the entry's payload schema with `details`
// replaced by its `detailsSchema`, in the JSON Schema subset kn-core validates (spec p1/04 →
// Definition contract): a nullable `oneOf` becomes a type list, and `$schema`, `$id`, `title`,
// `examples` and the payload's own `description` go. validate.mjs fails when an entry's `inputSchema` differs from this; `--write` rewrites the
// `inputSchema:` line of every triggerable entry in event-types.v1.yaml.

import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import YAML from 'yaml'

/** The keywords kn-core's JSON Schema subset takes (core-catalogs `json_schema::ALLOWED_KEYWORDS`). */
export const SUBSET_KEYWORDS = new Set([
  'type', 'enum', 'const', 'minimum', 'maximum', 'exclusiveMinimum', 'exclusiveMaximum', 'multipleOf',
  'minLength', 'maxLength', 'pattern', 'format', 'items', 'minItems', 'maxItems', 'uniqueItems',
  'properties', 'required', 'additionalProperties', 'title', 'description', 'examples',
  // Every `x-kn-*` annotation passes; this is the one the payload schemas use.
  'x-kn-internal-id',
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

/** The input schema of an entry whose payload schema is `payload`. */
export function inputSchemaOf(payload, detailsSchema) {
  const { description, ...schema } = subset(payload)
  schema.properties = { ...schema.properties, details: detailsSchema }
  return schema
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
