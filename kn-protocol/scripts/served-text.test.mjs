// What a person reads in Setup (kn-dev spec p8/43 R12, R14, R15): no packaged text cites a spec, a
// rule or a decision, and every member a generated form draws has a title in words.
import assert from 'node:assert/strict'
import { readdirSync, readFileSync, statSync } from 'node:fs'
import { basename, join } from 'node:path'
import { test } from 'node:test'

const root = join(import.meta.dirname, '..')
const core = join(root, '../kn-core/metadata/system')
const read = path => JSON.parse(readFileSync(path, 'utf8'))
const isObject = value => typeof value === 'object' && value !== null && !Array.isArray(value)

function jsonFiles(path) {
  if (!statSync(path).isDirectory()) return path.endsWith('.json') ? [path] : []
  return readdirSync(path).flatMap(name => jsonFiles(join(path, name)))
}

/** A spec id, a rule or check number in brackets, "rule 8", or a decision with its date. */
const CITATION =
  /\bkn-dev specs?\b|\bspecs? (?:p\d|ops\/)|\bp\d{1,2}\/\d{2}\b|\bops\/[a-z-]+ [A-Z]\d|\((?:[RCDQSX]\d{1,3}[a-z]?)(?:[,;) –-]|$)|\b(?:rule|finding) \d|\(Craig|\bROADMAP\b/i

/** The members that hold text for people. `$comment` is for the contract's readers. */
const TEXT = new Set(['description', 'displayName', 'label', 'title', 'notes', 'detail', 'help'])

function texts(node, at, found = []) {
  if (Array.isArray(node)) node.forEach((item, index) => texts(item, `${at}/${index}`, found))
  else if (isObject(node)) {
    for (const [name, value] of Object.entries(node)) {
      if (typeof value === 'string' && TEXT.has(name)) found.push([`${at}/${name}`, value])
      else texts(value, `${at}/${name}`, found)
    }
  }
  return found
}

const BASE = 'https://schemas.kelta.io/kn-protocol/'
const documents = new Map()
const document = address => {
  if (!documents.has(address)) documents.set(address, read(join(root, address.slice(BASE.length))))
  return documents.get(address)
}
const pointed = (node, pointer) =>
  pointer
    .split('/')
    .slice(1)
    .reduce((at, part) => at?.[decodeURIComponent(part).replaceAll('~1', '/').replaceAll('~0', '~')], node)

const collection = name => read(join(core, 'collections', `${name}.json`))

/** The config types a packaged view or route opens in the generated editor. */
function generatedTypes() {
  const types = new Set()
  const visit = node => {
    if (Array.isArray(node)) node.forEach(visit)
    if (!isObject(node)) return
    if (node.type === 'kn.config-editor' && typeof node.props?.configType === 'string') types.add(node.props.configType)
    Object.values(node).forEach(visit)
  }
  for (const view of read(join(core, 'records/ui-views.json')).records) visit(view.definition)
  for (const route of read(join(core, 'records/ui-routes.json')).records) {
    const { ref, params } = route.target ?? {}
    if (ref === 'core.config-editor' && typeof params?.collection === 'string') types.add(params.collection)
  }
  return [...types].sort()
}

/** Each JSON field the generated editor draws: its type, name and schema address. */
function drawnFields() {
  return generatedTypes().flatMap(type =>
    collection(type)
      .fields.filter(field => field.type === 'JSON' && typeof field.schema === 'string')
      .filter(field => field.schema !== SCHEMA_OF_SCHEMAS)
      .map(field => ({ type, name: field.name, schema: field.schema })),
  )
}

/** What holds no member a form draws: definitions are reached by reference, conditions only check. */
const UNDRAWN = new Set(['$defs', 'examples', 'if', 'then', 'else', 'not', 'allOf'])
/** It refers back to its own root, so it stays JSON text (R4). */
const SCHEMA_OF_SCHEMAS = `${BASE}schemas/settings/definition-schema.v1.schema.json`

/** Walks a drawn schema through its references, once per place. */
function walk(address, visit, seen = new Set()) {
  if (seen.has(address) || address === SCHEMA_OF_SCHEMAS) return
  seen.add(address)
  const [file, pointer = ''] = address.split('#')
  const go = (node, at) => {
    if (Array.isArray(node)) return node.forEach((item, index) => go(item, `${at}/${index}`))
    if (!isObject(node)) return
    visit(node, `${file.slice(BASE.length)}#${at}`, file)
    if (typeof node.$ref === 'string') walk(new URL(node.$ref, file).href, visit, seen)
    for (const [name, value] of Object.entries(node)) if (!UNDRAWN.has(name)) go(value, `${at}/${name}`)
  }
  go(pointer === '' ? document(file) : pointed(document(file), pointer), pointer)
}

test('no packaged text cites a spec or a rule', () => {
  const modules = join(root, 'modules')
  const files = [
    core,
    ...readdirSync(modules)
      .map(id => join(modules, id, 'package'))
      .filter(path => statSync(path, { throwIfNoEntry: false })?.isDirectory()),
  ].flatMap(jsonFiles)
  assert.ok(files.length > 150, 'the packages were read')
  const wrong = files.flatMap(file =>
    texts(read(file), basename(file)).filter(([, text]) => CITATION.test(text)),
  )
  const seen = new Set()
  for (const { schema } of drawnFields()) {
    walk(
      schema,
      (node, at) => {
        for (const name of TEXT) if (typeof node[name] === 'string' && CITATION.test(node[name])) wrong.push([at, node[name]])
      },
      seen,
    )
  }
  assert.deepEqual(wrong, [])
})

test('every member a generated form draws has a title in words', () => {
  const fields = drawnFields()
  assert.ok(fields.length > 20, 'the drawn fields were found')
  const wrong = []
  const seen = new Set()
  const check = (node, at) => {
    // `properties` of a schema, and not a property that happens to have that name.
    if (!isObject(node.properties) || /\/properties$/.test(at)) return
    for (const [name, member] of Object.entries(node.properties)) {
      if (!isObject(member)) continue
      const { title } = member
      if (typeof title !== 'string' || !/^[A-Z0-9]/.test(title) || /[a-z][A-Z]/.test(title.replace(/\b(?:URIs|IDs)\b/g, ''))) {
        wrong.push(`${at}/properties/${name}: ${title ?? 'no title'}`)
      }
      // The server's JSON holds members by name: this is what keeps them in their own order.
      if (typeof member['x-kn-order'] !== 'number') wrong.push(`${at}/properties/${name}: no x-kn-order`)
    }
  }
  for (const { schema } of fields) walk(schema, check, seen)
  // A job's parameters are drawn from its type's row (R5).
  const jobTypes = [core, join(root, 'modules')].flatMap(jsonFiles).filter(path => basename(path) === 'job-types.json' && path.includes('/records/'))
  assert.ok(jobTypes.length > 1, 'the job types were found')
  for (const path of jobTypes) for (const row of read(path).records) check(row.parametersSchema ?? {}, row.key)
  assert.deepEqual(wrong, [])
})
