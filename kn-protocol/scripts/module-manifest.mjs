// The checks of a module manifest beyond its JSON Schema (kn-dev spec p4/01 C3, C7, Annex D), as
// kn-core's `core_modules::manifest` runs them. validate.mjs runs them over
// schemas/module/examples/ and every modules/<id>/kn-module.json; kn-core's tests run the same
// vectors.
//
// Order: a `protocolVersion` that is an integer other than 2 is `UNSUPPORTED_PROTOCOL_VERSION` and
// nothing else is checked; then a `ui` member is `uiCodeRetired` at `/ui` and nothing else is
// checked (kn-dev spec p4/16 C1); then the schema, each violation its own `INVALID_MANIFEST`; then, on a
// manifest the schema accepts, the cross-references (`unique`, `wasmComponentUnknown`,
// `baseUrlRequired`, kn-dev spec p4/07 C1's `portNamespace` and `portSelf`, and spec p4/02 C15a's `permissions` keys, and kn-dev spec p5/01 C2's `permissions.delegated` keys: `unique`, `apiAccessImplied`, and kn-dev spec p5/16 C1's direct actions: `directNeedsPermission`, `directNeedsOwnPermission`, `directNotAsync`),
// each its own `INVALID_MANIFEST`; then, when those pass too, the source
// rules: `TIER_NOT_ALLOWED`, `RUNTIME_NOT_ALLOWED`, `MODULE_ID_RESERVED`, and kn-dev spec p6/08's
// `quotasNeedRegistry`. Every problem is
// `{code, pointer}` (a JSON pointer into the manifest, `meta.pointer` of the error), and an
// `INVALID_MANIFEST` adds `constraint` (`meta.constraint`).

/** The sources a version comes from: the distribution's seed, the operator, a tenant admin. */
export const SOURCES = ['seed', 'registered', 'fetched']

/** Module ids no source may use (kn-dev spec p4/08 C24). */
export const RESERVED_IDS = ['core', 'kn', 'label', 'shell', 'tenant']

const escape = (segment) => String(segment).replace(/~/g, '~0').replace(/\//g, '~1')

/** The constraint code of an ajv error's keyword (errors.yaml `constraints`). */
const CONSTRAINTS = {
  required: 'required',
  pattern: 'pattern',
  enum: 'enum',
  const: 'enum',
  maximum: 'maxValue',
  exclusiveMaximum: 'maxValue',
  minimum: 'minValue',
  exclusiveMinimum: 'minValue',
  additionalProperties: 'additionalProperties',
  type: 'type',
  minLength: 'minLength',
  maxLength: 'maxLength',
  minItems: 'minItems',
  maxItems: 'maxItems',
  uniqueItems: 'uniqueItems',
  format: 'format',
}

/** One schema violation as kn-core reports it: an extra member is pointed at, a missing one at its object. */
export function schemaProblem(error) {
  const constraint = CONSTRAINTS[error.keyword] ?? error.keyword
  const pointer =
    error.keyword === 'additionalProperties'
      ? `${error.instancePath}/${escape(error.params.additionalProperty)}`
      : error.instancePath
  return { code: 'INVALID_MANIFEST', constraint, pointer }
}

const CAPABILITY_LISTS = ['actions', 'jobs', 'subscriptions', 'hooks', 'validators']
const KEYED_LISTS = ['wasmComponents', ...CAPABILITY_LISTS, 'credentials', 'quotas']

/** Every capability entry of `manifest`: [pointer, entry], port operations included. */
function capabilities(manifest) {
  const out = []
  for (const list of CAPABILITY_LISTS) {
    for (const [i, entry] of (manifest[list] ?? []).entries()) out.push([`/${list}/${i}`, entry])
  }
  for (const [i, port] of (manifest.provides ?? []).entries()) {
    for (const [j, op] of (port.operations ?? []).entries()) out.push([`/provides/${i}/operations/${j}`, op])
  }
  return out
}

function duplicates(entries, field, base, out) {
  const seen = new Set()
  for (const [i, entry] of entries.entries()) {
    const value = entry?.[field]
    if (seen.has(value)) out.push({ code: 'INVALID_MANIFEST', constraint: 'unique', pointer: `${base}/${i}/${field}` })
    seen.add(value)
  }
}

/** The cross-reference checks of a manifest the schema accepts. */
export function crossReferenceProblems(manifest) {
  const out = []
  for (const list of KEYED_LISTS) duplicates(manifest[list] ?? [], 'key', `/${list}`, out)
  duplicates(manifest.provides ?? [], 'port', '/provides', out)
  duplicates(manifest.requires ?? [], 'port', '/requires', out)
  for (const [i, port] of (manifest.provides ?? []).entries()) duplicates(port.operations ?? [], 'op', `/provides/${i}/operations`, out)
  // Kn-dev spec p4/07 C1: a provided port is in the module's own namespace, with no exception (the
  // distribution's seed included), and a module never requires a port it provides.
  for (const [i, port] of (manifest.provides ?? []).entries()) {
    if (port.port.split('.')[0] !== manifest.id) out.push({ code: 'INVALID_MANIFEST', constraint: 'portNamespace', pointer: `/provides/${i}/port` })
  }
  const provided = new Set((manifest.provides ?? []).map((port) => port.port))
  for (const [i, port] of (manifest.requires ?? []).entries()) {
    if (provided.has(port.port)) out.push({ code: 'INVALID_MANIFEST', constraint: 'portSelf', pointer: `/requires/${i}/port` })
  }
  // Spec p4/02 C15a: `API_ACCESS` is always granted, so it is never listed; one `objects` entry per
  // collection and one `fields` entry per field of a collection. Kn-dev spec p5/01 C2: the same
  // checks within `permissions.delegated`.
  const permissions = manifest.permissions ?? {}
  const grantSet = (set, base) => {
    for (const [i, name] of (set.system ?? []).entries()) {
      if (name === 'API_ACCESS') out.push({ code: 'INVALID_MANIFEST', constraint: 'apiAccessImplied', pointer: `${base}/system/${i}` })
    }
    duplicates(set.objects ?? [], 'collection', `${base}/objects`, out)
    const fields = new Set()
    for (const [i, grant] of (set.fields ?? []).entries()) {
      const key = JSON.stringify([grant.collection, grant.field])
      if (fields.has(key)) out.push({ code: 'INVALID_MANIFEST', constraint: 'unique', pointer: `${base}/fields/${i}/field` })
      fields.add(key)
    }
  }
  grantSet(permissions, '/permissions')
  if (permissions.delegated) grantSet(permissions.delegated, '/permissions/delegated')
  // Kn-dev spec p5/16 C1: a direct action names a permission in the module's own namespace and is
  // not async. Whether its package declares that permission is the fetch's and the seed's check
  // (kn-core `core_modules::manifest::direct_package_problems`), which read the package.
  const prefix = `${String(manifest.id).toUpperCase().replace(/-/g, '_')}__`
  for (const [i, action] of (manifest.actions ?? []).entries()) {
    if (action.direct !== true) continue
    const pointer = `/actions/${i}/direct`
    if (action.permission === undefined) out.push({ code: 'INVALID_MANIFEST', constraint: 'directNeedsPermission', pointer })
    else if (!action.permission.startsWith(prefix) || action.permission.length <= prefix.length) {
      out.push({ code: 'INVALID_MANIFEST', constraint: 'directNeedsOwnPermission', pointer })
    }
    if (action.async !== undefined) out.push({ code: 'INVALID_MANIFEST', constraint: 'directNotAsync', pointer })
  }
  const components = new Set((manifest.wasmComponents ?? []).map((c) => c.key))
  for (const list of ['hooks', 'validators']) {
    for (const [i, entry] of (manifest[list] ?? []).entries()) {
      if (entry.wasm && !components.has(entry.wasm.component)) {
        out.push({ code: 'INVALID_MANIFEST', constraint: 'wasmComponentUnknown', pointer: `/${list}/${i}/wasm/component` })
      }
    }
  }
  // Kn-dev spec p10/06 R3: a calculator runs a component of the calculation world, and no other
  // capability may run one.
  const worlds = new Map((manifest.wasmComponents ?? []).map((c) => [c.key, c.world]))
  const runners = ['hooks', 'validators', 'calculators'].flatMap((list) => (manifest[list] ?? []).map((entry, i) => [`/${list}/${i}`, entry]))
  for (const [pointer, entry] of runners) {
    const component = entry.wasm?.component
    if (component === undefined || !worlds.has(component)) continue
    if (pointer.startsWith('/calculators/') !== (worlds.get(component) === 'kn:extension/calculation@1.0.0')) {
      out.push({ code: 'INVALID_MANIFEST', constraint: 'calculatorWorld', pointer: `${pointer}/wasm/component` })
    }
  }
  // Kn-dev spec p10/06 R2: a pure action is a plain http action.
  for (const [i, action] of (manifest.actions ?? []).entries()) {
    if (action.pure !== true) continue
    const plain = (action.runtime ?? 'http') === 'http' && action.permission === undefined &&
      action.async === undefined && action.direct !== true
    if (!plain) out.push({ code: 'INVALID_MANIFEST', constraint: 'pureAction', pointer: `/actions/${i}/pure` })
  }
  // Spec p4/11 → Capabilities: a field a hook sets is a field of every collection it lists, so a
  // hook on `*` sets none.
  for (const [i, hook] of (manifest.hooks ?? []).entries()) {
    if ((hook.writes ?? []).length > 0 && (hook.collections ?? []).includes('*')) {
      out.push({ code: 'INVALID_MANIFEST', constraint: 'writesOnStar', pointer: `/hooks/${i}/writes` })
    }
  }
  if (manifest.baseUrl === undefined) {
    for (const [pointer, entry] of capabilities(manifest)) {
      if ((entry.runtime ?? 'http') === 'http') {
        out.push({ code: 'INVALID_MANIFEST', constraint: 'baseUrlRequired', pointer: entry.runtime === undefined ? pointer : `${pointer}/runtime` })
      }
    }
  }
  return out
}

/** The source rules (C7). `registryIds` is the ids the platform registry holds (a tenant fetch only). */
export function sourceProblems(manifest, source, registryIds = new Set()) {
  if (!SOURCES.includes(source)) throw new Error(`unknown source ${source}`)
  // kn-dev spec p4/08 C24: the catalog's first-party owner segments and the tenant prefixes, for
  // every source, since a module's component keys and row names start with its id.
  if (RESERVED_IDS.includes(manifest.id)) return [{ code: 'MODULE_ID_RESERVED', pointer: '/id' }]
  // Kn-dev spec p6/08 C16: a module quota is a platform limit, so only the operator's registration
  // declares one; a distribution module ships its definitions as package platform content.
  const quotas = source !== 'registered' && (manifest.quotas ?? []).length > 0
    ? [{ code: 'INVALID_MANIFEST', constraint: 'quotasNeedRegistry', pointer: '/quotas' }]
    : []
  if (source === 'seed') return quotas
  const out = [...quotas]
  const tier = manifest.tier ?? 'tenant'
  const allowed = source === 'registered' ? ['platform', 'tenant'] : ['tenant']
  if (!allowed.includes(tier)) out.push({ code: 'TIER_NOT_ALLOWED', pointer: '/tier' })
  for (const [pointer, entry] of capabilities(manifest)) {
    if (entry.runtime === 'native') out.push({ code: 'RUNTIME_NOT_ALLOWED', pointer: `${pointer}/runtime` })
  }
  if (source === 'fetched' && (manifest.id.startsWith('kn-') || registryIds.has(manifest.id))) {
    out.push({ code: 'MODULE_ID_RESERVED', pointer: '/id' })
  }
  return out
}

/** Every problem of `manifest` (a parsed JSON value) for `source`; `validate` is the compiled manifest schema. */
export function manifestProblems(manifest, source, validate, registryIds = new Set()) {
  if (manifest === null || typeof manifest !== 'object' || Array.isArray(manifest)) {
    return [{ code: 'INVALID_MANIFEST', constraint: 'type', pointer: '' }]
  }
  const protocol = manifest.protocolVersion
  if (Number.isInteger(protocol) && protocol !== 2) return [{ code: 'UNSUPPORTED_PROTOCOL_VERSION', pointer: '/protocolVersion' }]
  // Kn-dev spec p4/16 C1: a module's UI is catalog views in its package, so a `ui` member is one
  // named refusal, never the schema's generic `additionalProperties`.
  if (Object.hasOwn(manifest, 'ui')) return [{ code: 'INVALID_MANIFEST', constraint: 'uiCodeRetired', pointer: '/ui' }]
  // An `if` keyword's own error only says its `then` failed, which that failure reports itself.
  if (!validate(manifest)) return validate.errors.filter((error) => error.keyword !== 'if').map(schemaProblem)
  const references = crossReferenceProblems(manifest)
  if (references.length > 0) return references
  return sourceProblems(manifest, source, registryIds)
}
