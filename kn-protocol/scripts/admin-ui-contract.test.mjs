// Admin as views (kn-dev spec p2/41 → Contracts touched): the manifest's new attributes, the
// message catalog, resets, packaged items, safe mode, setup-grade permissions, author limits,
// `kn.config.reload` and the new error codes.
import assert from 'node:assert/strict'
import { readFileSync, readdirSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import YAML from 'yaml'

const text = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8')
const read = (path) => (path.endsWith('.json') ? JSON.parse(text(path)) : YAML.parse(text(path)))
const ajv = new Ajv2020({ strict: false, allErrors: true })
addFormats(ajv)
for (const dir of ['schemas/ui', 'schemas/ui/generated', 'schemas/config', 'schemas/metadata', 'schemas/authz', 'schemas/events', 'schemas/jsonapi']) {
  for (const name of readdirSync(new URL(`../${dir}`, import.meta.url))) {
    if (name.endsWith('.schema.json')) ajv.addSchema(read(`${dir}/${name}`))
  }
}
const schema = (path, pointer = '') => ajv.getSchema(`${read(path).$id}${pointer ? `#${pointer}` : ''}`)

const manifestFile = 'schemas/ui/ui-manifest.v1.schema.json'
const catalogFile = 'schemas/ui/ui-message-catalog.v1.schema.json'
const resetFile = 'schemas/config/config-item-reset.v1.schema.json'
const entryFile = 'schemas/ui/ui-safe-entry.v1.schema.json'
const packagedFile = 'schemas/config/packaged-config-item.v1.schema.json'

test('every new schema example validates', () => {
  for (const file of [catalogFile, resetFile, entryFile, packagedFile, 'schemas/events/config-reload.v1.schema.json']) {
    const check = schema(file)
    for (const example of read(file).examples) assert.equal(check(example), true, `${file}: ${JSON.stringify(check.errors)}`)
  }
})

test('the manifest requires messagesVersion and safeModeAvailable', () => {
  const check = schema(manifestFile)
  const example = read(manifestFile).examples[0]
  assert.equal(check(example), true, JSON.stringify(check.errors))
  for (const name of ['messagesVersion', 'safeModeAvailable']) {
    const without = structuredClone(example)
    delete without.data.attributes[name]
    assert.equal(check(without), false, name)
  }
  const bad = structuredClone(example)
  bad.data.attributes.messagesVersion = 'A'.repeat(64)
  assert.equal(check(bad), false)
})

test('a catalog holds keys of the grammar and plain or plural text with other', () => {
  const check = schema(catalogFile)
  const doc = (messages) => ({ jsonapi: { version: '1.1' }, data: { type: 'ui-message-catalogs', id: 'en', attributes: { locale: 'en', messages }, links: { self: '/acme/api/ui/messages' } } })
  assert.equal(check(doc({ 'setup.title': 'Setup' })), true)
  assert.equal(check(doc({ 'setup.count': { one: '{n} row', other: '{n} rows' } })), true)
  assert.equal(check(doc({ 'setup.count': { one: '{n} row' } })), false, 'a plural map needs other')
  assert.equal(check(doc({ 'setup.count': { other: 'x', several: 'y' } })), false, 'only CLDR categories')
  assert.equal(check(doc({ Setup: 'x' })), false, 'a key has a dotted segment and starts lower case')
  assert.equal(check(doc({ 'setup.title': 'x'.repeat(2001) })), false, 'at most 2,000 characters')
  assert.equal(check(doc({ 'setup.title': 1 })), false)
})

test('a reset names one row or the admin set, never both', () => {
  const check = schema(resetFile, '/$defs/request')
  const req = (attributes) => ({ data: { type: 'config-item-resets', attributes } })
  assert.equal(check(req({ configType: 'ui-views', key: 'core.users' })), true)
  assert.equal(check(req({ scope: 'admin-ui' })), true)
  assert.equal(check(req({ scope: 'admin-ui', disableColliding: false })), true)
  assert.equal(check(req({ scope: 'admin-ui', configType: 'ui-views', key: 'core.users' })), false)
  assert.equal(check(req({ configType: 'ui-views' })), false)
  assert.equal(check(req({ scope: 'everything' })), false)
  const answer = schema(resetFile, '/$defs/document')
  const item = read(resetFile).examples[2]
  const wrong = structuredClone(item)
  wrong.data.attributes.items[0].action = 'merged'
  assert.equal(answer(wrong), false)
})

test('a safe entry sends empty attributes and answers enteredAt', () => {
  const request = schema(entryFile, '/$defs/request')
  assert.equal(request({ data: { type: 'ui-safe-entries', attributes: {} } }), true)
  assert.equal(request({ data: { type: 'ui-safe-entries', attributes: { reason: 'x' } } }), false)
  const answer = schema(entryFile, '/$defs/document')
  assert.equal(answer({ jsonapi: { version: '1.1' }, data: { type: 'ui-safe-entries', id: '019a4b2c-3d4e-7f50-8a61-000000000041', attributes: {} } }), false)
})

test('config-items carry packageUpdate', () => {
  const graph = read('schemas/config/config-graph.v1.schema.json')
  assert.ok(graph.$defs.configItemAttributes.required.includes('packageUpdate'))
  assert.equal(graph.$defs.configItemAttributes.properties.packageUpdate.type, 'boolean')
})

test('config-items mark a deleted package item', () => {
  const graph = read('schemas/config/config-graph.v1.schema.json')
  assert.ok(graph.$defs.configItemAttributes.required.includes('deleted'))
  assert.equal(graph.$defs.configItemAttributes.properties.deleted.type, 'boolean')
})

test('every permission states setupGrade; the four ordinary ones are not setup-grade', () => {
  const file = 'schemas/authz/permission.v1.schema.json'
  const permission = read(file)
  assert.ok(permission.required.includes('setupGrade'))
  const ordinary = permission.examples.filter((row) => !row.setupGrade).map((row) => row.name).sort()
  assert.deepEqual(ordinary, ['API_ACCESS', 'MANAGE_APPROVALS', 'MANAGE_LISTVIEWS', 'VIEW_CREDENTIALS'])
  const check = schema(file)
  const { setupGrade, ...without } = permission.examples[0]
  assert.equal(setupGrade, true)
  assert.equal(check(without), false)
  const notify = read('modules/kn-notify/package/records/permissions.json').records
  assert.deepEqual(Object.fromEntries(notify.map((row) => [row.name, row.setupGrade])), { SEND_EMAIL: false, VIEW_EMAIL_LOG: true, MANAGE_EMAIL_RELAY: true, SEND_PUSH: false, SEND_NOTIFICATIONS: false })
})

test('a component may name its author permission and mark a written prop', () => {
  const file = 'schemas/ui/component.v1.schema.json'
  const check = schema(file)
  const base = structuredClone(read(file).examples[0])
  assert.equal(check({ ...base, authorPermission: 'MANAGE_USERS' }), true, JSON.stringify(check.errors))
  assert.equal(check({ ...base, authorPermission: null }), true)
  assert.equal(check({ ...base, authorPermission: 'manage_users' }), false)
  const props = (annotation) => ({ ...base, propsSchema: { type: 'object', properties: { collection: { type: 'string', ...annotation } }, additionalProperties: false } })
  assert.equal(check(props({ 'x-kn-writes': 'collection' })), true, JSON.stringify(check.errors))
  assert.equal(check(props({ 'x-kn-writes': 'configType' })), true)
  assert.equal(check(props({ 'x-kn-writes': 'record' })), false)
})

test('kn.config.reload has its own exact subject on KN_CONFIG', () => {
  const catalog = read('schemas/events/event-types.v1.yaml')
  const entry = catalog.eventTypes.find((row) => row.eventType === 'kn.config.reload')
  assert.equal(entry.subject, 'kn.config.reload')
  assert.equal(entry.stream, 'KN_CONFIG')
  assert.equal(entry.payload, 'config-reload.v1.schema.json')
  const channel = read('asyncapi/internal.v1.yaml').channels.configReload
  assert.equal(channel.address, 'kn.config.reload')
  const check = schema('schemas/events/config-reload.v1.schema.json')
  assert.equal(check({ collection: 'ui-routes' }), false, 'tenantId is stated, null on a platform reload')
  for (const name of entry.examples) {
    const event = read(`schemas/events/${name}`)
    assert.equal(event.tenantId, event.payload.tenantId, name)
  }
  const audit = catalog.eventTypes.find((row) => row.eventType === 'ui.safe-mode.entered')
  assert.deepEqual([audit.audit, audit.scope, audit.severity, audit.lane], [true, 'tenant', 'info', 'ordinary'])
  assert.deepEqual(audit.detailsSchema.properties, {})
})

test('the slice\'s errors are catalogued', () => {
  const errors = read('errors.yaml')
  const codes = new Map(errors.codes.map((row) => [row.code, row]))
  assert.equal(codes.get('VIEW_CHROME_OUTLET').status, 400)
  assert.equal(codes.get('VIEW_AUTHOR_NOT_PERMITTED').status, 403)
  assert.equal(codes.get('RESET_NOT_AVAILABLE').status, 409)
  assert.equal(codes.get('VIEW_SETUP_CODE').status, 422)
  const constraints = new Set(errors.constraints.map((row) => row.code))
  for (const code of ['viewNameReserved', 'messageKeyReserved', 'messagePlaceholders', 'routeSetupPermission', 'routeSetupCode']) {
    assert.ok(constraints.has(code), code)
  }
})

test('the routes are declared with a caller and no-store', () => {
  const ui = read('openapi/core/ui.yaml').paths
  const config = read('openapi/core/config.yaml').paths
  const routes = [
    [ui, '/api/ui/messages', 'get', 'member', '200'],
    [ui, '/api/ui/safe/manifest', 'get', 'admin', '200'],
    [ui, '/api/ui/safe/views/{name}', 'get', 'admin', '200'],
    [ui, '/api/ui/safe/messages', 'get', 'admin', '200'],
    [ui, '/api/ui/safe/entries', 'post', 'admin', '201'],
    [config, '/api/admin/config/item-resets', 'post', 'admin', '201'],
    [config, '/api/admin/tenants/{tenantId}/config/item-resets', 'post', 'platform', '201'],
    [config, '/api/admin/config/types/{type}/items/{key}/packaged', 'get', 'admin', '200'],
  ]
  for (const [paths, path, method, caller, status] of routes) {
    const op = paths[path]?.[method]
    assert.ok(op, path)
    assert.equal(op['x-kn-caller'], caller, path)
    assert.equal(op.responses[status].headers['Cache-Control'].schema.const, 'no-store', path)
    if (method === 'post') assert.ok(op['x-kn-no-location'], path)
  }
})
