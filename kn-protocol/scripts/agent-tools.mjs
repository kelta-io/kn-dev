// The generator's input for kn-mcp's operation tools (kn-dev spec p8/05 C1): every operation
// tagged `expose` `tool`, `records` or `config` with its parameters, its request body and its
// success answer, and every schema those reach. Every `$ref` stays a `$ref`, rewritten to the
// key of its target under `components`: the target's file (relative to kn-protocol) and its JSON
// pointer, `<file>#<pointer>`. So the file is the only input kn-mcp needs: it embeds
// generated/agent-tools.json and dereferences it once per process (kn-mcp `schema_deref.rs`).
//
// scripts/agent-surface.mjs writes the file in the same walk as the surface; this module only
// builds its content.

import { readFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import YAML from 'yaml'
import { classifyParameter, root } from './jsonapi-lint.mjs'

/** The exposures kn-mcp generates a tool from (spec p8/04 R2). */
export const GENERATED_EXPOSURES = new Set(['tool', 'records', 'config'])
/** A description is cut to this many characters (C1). */
export const MAX_DESCRIPTION = 1000
/** The base of a schema's absolute `$id`: the rest is its path in kn-protocol. */
const ID_BASE = 'https://schemas.kelta.io/kn-protocol/'

/** `listRecordVersions` → `list_record_versions` (C2: MCP's snake_case tool names). */
export function snakeCase(operationId) {
  return operationId
    .replace(/([a-z0-9])([A-Z])/g, '$1_$2')
    .replace(/([A-Z])([A-Z][a-z])/g, '$1_$2')
    .replace(/-/g, '_')
    .toLowerCase()
}

/** The operations whose snake_case names are equal, as `name: a, b` lines (C2). */
export function collisions(operations) {
  const byName = new Map()
  for (const o of operations) {
    const name = snakeCase(o.operationId)
    byName.set(name, [...(byName.get(name) ?? []), o.operationId])
  }
  return [...byName].filter(([, ids]) => ids.length > 1).map(([name, ids]) => `${name}: ${ids.join(', ')}`)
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

/**
 * The builder of one agent-tools document: `load(file)` reads a kn-protocol file (YAML or JSON).
 */
export function builder(load = defaultLoad()) {
  const components = new Map()

  /** The `components` key of `$ref` `ref` met in `from`: `<file>#<pointer>`. */
  const keyOf = (from, ref) => {
    const [base, fragment = ''] = ref.split('#')
    let file
    if (base === '') file = from
    else if (base.startsWith(ID_BASE)) file = base.slice(ID_BASE.length)
    else if (/^[a-z]+:/.test(base)) throw new Error(`${from}: $ref ${ref} is outside kn-protocol`)
    else file = relative(root, resolve(dirname(join(root, from)), base))
    return { key: `${file}#${fragment}`, file, fragment }
  }

  /** `node` of `file` with every `$ref` rewritten to its key, each target copied once. */
  const rewrite = (file, node) => {
    if (Array.isArray(node)) return node.map((item) => rewrite(file, item))
    if (node === null || typeof node !== 'object') return node
    const out = {}
    for (const [k, v] of Object.entries(node)) {
      if (k === '$ref' && typeof v === 'string') {
        const { key, file: target, fragment } = keyOf(file, v)
        if (!components.has(key)) {
          const value = pointer(load(target), fragment)
          if (value === undefined) throw new Error(`${file}: $ref ${v} does not resolve`)
          components.set(key, null)
          components.set(key, rewrite(target, value))
        }
        out.$ref = key
      } else out[k] = rewrite(file, v)
    }
    return out
  }

  /** Follows `$ref`s to the object they name: {file, node} (parameters, bodies, responses). */
  const deref = (file, node) => {
    let current = { file, node }
    for (let i = 0; i < 20 && current.node && typeof current.node.$ref === 'string'; i++) {
      const { file: f, fragment } = keyOf(current.file, current.node.$ref)
      current = { file: f, node: pointer(load(f), fragment) }
      if (current.node === undefined) throw new Error(`${file}: $ref does not resolve`)
    }
    return current
  }

  /** The agent-tools entry of one agent-operations entry. */
  const entry = (o) => {
    const doc = load(o.file)
    const { file: itemFile, node: item } = deref(o.file, doc.paths[o.path])
    const method = o.method.toLowerCase()
    const op = item[method]
    const params = new Map()
    for (const raw of [...(item.parameters ?? []), ...(op.parameters ?? [])]) {
      const { file: pFile, node: p } = deref(itemFile, raw)
      params.set(`${p.in}:${p.name}`, { file: pFile, p })
    }
    const parameters = [...params.values()].map(({ file: pFile, p }) => {
      const kind = p.in === 'query' ? classifyParameter(p.name) : {}
      return {
        name: p.name,
        in: p.in,
        required: p.required === true,
        ...(kind.family ? { family: kind.family } : {}),
        ...(p.description ? { description: String(p.description).slice(0, MAX_DESCRIPTION) } : {}),
        schema: rewrite(pFile, p.schema ?? {}),
      }
    })
    let body = null
    if (op.requestBody) {
      const { file: bFile, node: rb } = deref(itemFile, op.requestBody)
      const [mediaType, content] = Object.entries(rb.content ?? {})[0] ?? []
      body = { mediaType, required: rb.required === true, schema: rewrite(bFile, content?.schema ?? {}) }
    }
    const success = Object.keys(op.responses ?? {}).filter((s) => /^2/.test(s)).sort()[0]
    let successMediaType = null
    if (success) {
      const { node: response } = deref(itemFile, op.responses[success])
      const types = Object.keys(response?.content ?? {})
      successMediaType = types[0] ?? null
    }
    const files = op['x-kn-file-representations']
    return {
      name: snakeCase(o.operationId),
      operationId: o.operationId,
      server: o.server,
      method: o.method,
      path: o.path,
      file: o.file,
      tag: o.agent,
      summary: op.summary ?? '',
      description: String(op.description ?? '').trim().slice(0, MAX_DESCRIPTION),
      parameters,
      body,
      success: success === undefined ? null : Number(success),
      successMediaType,
      ...(files ? { fileRepresentations: Object.keys(files) } : {}),
    }
  }

  return {
    /** The document of `operations` (agent-operations.json's, already sorted). */
    document(operations) {
      const tools = operations.filter((o) => GENERATED_EXPOSURES.has(o.agent.expose)).map(entry)
      const sorted = Object.fromEntries([...components].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
      return { operations: tools, components: sorted }
    },
  }
}

function defaultLoad() {
  const cache = new Map()
  return (file) => {
    if (!cache.has(file)) {
      const text = readFileSync(join(root, file), 'utf8')
      cache.set(file, file.endsWith('.json') ? JSON.parse(text) : YAML.parse(text))
    }
    return cache.get(file)
  }
}
