import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import { compileStandalone } from './standalone-schema.mjs'
const read = path => JSON.parse(readFileSync(new URL(`../${path}`, import.meta.url), 'utf8'))
const ajv = new Ajv({ strict: false })
addFormats(ajv)
const templateSchema = read('schemas/notify/message-template.v1.schema.json')
ajv.addSchema(read('schemas/notify/message-body.v1.schema.json'))
const template = ajv.compile(templateSchema)
const collectionSchema = read('schemas/metadata/package.v1.schema.json')
ajv.addSchema(read('schemas/metadata/picklist-options.v1.schema.json'))
ajv.addSchema(read('schemas/metadata/formula.v1.schema.json'))
ajv.addSchema(collectionSchema, 'package')
const collection = ajv.compile({ $ref: 'package#/$defs/CollectionSpec' })
const root = 'modules/kn-notify/package'

test('notify templates use the shared collection definition and separate permissions', () => {
  const definition = read('packages/core/collections/message-templates.json')
  assert.equal(collection(definition), true, JSON.stringify(collection.errors))
  assert.deepEqual(definition.naturalKey, ['key', 'locale'])
  assert.equal(definition.moduleWrite, 'user', 'a module ships templates as the consenting admin (kn-dev spec p4/07 C29)')
  assert.deepEqual(definition.readPermission, ['VIEW_SETUP'])
  assert.deepEqual(definition.writePermission, ['CUSTOMIZE_APPLICATION'])
  const permissions = read(`${root}/records/permissions.json`)
  assert.deepEqual(permissions.records.map(record => record.name), ['SEND_EMAIL', 'VIEW_EMAIL_LOG', 'MANAGE_EMAIL_RELAY', 'SEND_PUSH', 'SEND_NOTIFICATIONS'])
  assert.ok(permissions.records.every(record => !record.platformOnly && record.dataActions.length === 0))
  assert.deepEqual(read(`${root}/records/profile-system-permissions.json`).records, permissions.records.map(record => ({ profileId: 'System Administrator', permissionName: record.name })))
  for (const name of ['name', 'subject', 'html']) assert.equal(definition.fields.find(field => field.name === name).validation.minLength, 1)
})

test('fifteen English identity defaults validate with optional firstName and secret action links', () => {
  const seeds = read(`${root}/records/message-templates.json`)
  assert.equal(seeds.collection, 'message-templates')
  assert.deepEqual(seeds.records.map(record => record.key), ['user.invite', 'user.password_reset', 'user.password_changed', 'user.account_locked', 'user.account_unlocked', 'user.password_recovery', 'user.email_verification', 'user.magic_link', 'user.portal_invite', 'user.portal_signup', 'user.mfa_enrolled', 'user.mfa_reset', 'user.mfa_locked', 'user.access_granted', 'user.impersonation_notice', 'notify.relay_test', 'notify.unsubscribe.confirm', 'notify.unsubscribe.done', 'notify.unsubscribe.invalid', 'notify.unsubscribe.unavailable', 'notify.stop.confirm', 'notify.stop.done', 'notify.destination_code', 'record.task_assigned', 'report.file_ready', 'report.delivery', 'report.schedule_problem'])
  for (const row of seeds.records.filter(record => record.key.startsWith('user.'))) {
    assert.equal(template(row), true, JSON.stringify(template.errors))
    assert.equal(row.locale, 'en')
    assert.ok(!row.variables.required.includes('firstName'))
    if (row.key === 'user.portal_signup') {
      // kn-dev spec p5/11 finding 7: the signup mail carries no name; the requester chose it.
      assert.ok(!('firstName' in row.variables.properties))
      assert.ok(!`${row.subject}${JSON.stringify(row.body)}`.includes('firstName'))
    } else {
      assert.equal(nodes(row.body).find(node => node.name === 'firstName')?.fallback, 'there')
    }
    const validateVariables = ajv.compile(row.variables)
    const variables = Object.fromEntries(row.variables.required.map(name => [name, name === 'actionUrl' ? 'https://example.com/claim#secret' : name === 'email' ? 'ada@example.com' : '2030-01-01T00:00:00Z']))
    assert.equal(validateVariables(variables), true, JSON.stringify(validateVariables.errors))
    assert.equal(validateVariables({}), false)
    if ('actionUrl' in row.variables.properties) {
      assert.equal(row.variables.properties.actionUrl['x-kn-secret'], true)
      assert.ok(!row.subject.includes('actionUrl'))
    }
  }
})

/** Every node of a designed mail (kn-dev spec p8/45 R40), its blocks and inlines in reading order. */
const nodes = value => value === null || typeof value !== 'object' ? []
  : [...(value.type ? [value] : []), ...Object.values(value).flatMap(nodes)]
const words = body => nodes(body).map(node => node.text ?? node.label ?? '').join('')
const names = body => nodes(body).flatMap(node => [node.name, node.when?.variable, node.href?.variable].filter(Boolean))
const buttons = body => nodes(body).filter(node => node.type === 'button')

test('the access-granted notice is linkless and names the node and the sign-in page (kn-dev spec p9/07 R22)', () => {
  const rows = Object.fromEntries(read(`${root}/records/message-templates.json`).records.map(record => [record.key, record]))
  const notice = rows['user.access_granted']
  assert.equal(template(notice), true, JSON.stringify(template.errors))
  assert.equal(notice.subject, 'You now have access to {{ nodeName }} in {{ tenant.name }}')
  assert.deepEqual(notice.variables.required, ['nodeName', 'signInUrl'])
  assert.ok(!('actionUrl' in notice.variables.properties), 'no authorization link')
  assert.ok(!('expiresAt' in notice.variables.properties), 'no expiry')
  for (const property of Object.values(notice.variables.properties)) assert.equal(property['x-kn-secret'], undefined)
  for (const name of ['nodeName', 'signInUrl']) assert.ok(names(notice.body).includes(name), name)
  const example = { firstName: 'Ada', nodeName: 'Northwind', signInUrl: 'https://app.example.com/acme' }
  const validateVariables = ajv.compile(notice.variables)
  assert.equal(validateVariables(example), true, JSON.stringify(validateVariables.errors))
  assert.equal(validateVariables({ ...example, actionUrl: 'https://example.com/claim#secret' }), false)
  assert.equal(validateVariables({ ...example, nodeName: '' }), false)
})

test('the impersonation notice names no actor and no reason (kn-dev spec p10/14 R52)', () => {
  const rows = Object.fromEntries(read(`${root}/records/message-templates.json`).records.map(record => [record.key, record]))
  const notice = rows['user.impersonation_notice']
  assert.equal(template(notice), true, JSON.stringify(template.errors))
  assert.deepEqual(notice.variables.required, ['openedAt', 'until', 'mode'])
  assert.ok(!('actionUrl' in notice.variables.properties), 'no authorization link')
  for (const said of [notice.subject, words(notice.body), names(notice.body).join(' ')]) {
    assert.ok(!/actor|reason|staffName/.test(said.replace(/staff opened/, '')), said)
  }
  for (const name of ['openedAt', 'until', 'mode']) assert.ok(names(notice.body).includes(name), name)
  const validateVariables = ajv.compile(notice.variables)
  assert.equal(validateVariables({ openedAt: '2030-01-01T00:00:00Z', until: '2030-01-01T01:00:00Z', mode: 'read-only' }), true)
  assert.equal(validateVariables({ openedAt: '2030-01-01T00:00:00Z', until: '2030-01-01T01:00:00Z', mode: 'read-only', actor: 'x' }), false)
})

test('the recovery and verification mails name the tenant and keep the link out of the subject (kn-dev spec p5/03 C17)', () => {
  const rows = Object.fromEntries(read(`${root}/records/message-templates.json`).records.map(record => [record.key, record]))
  const recovery = rows['user.password_recovery']
  assert.equal(recovery.subject, 'Reset your {{ tenant.name }} password')
  assert.deepEqual(recovery.variables.required, ['actionUrl', 'expiresAt'])
  assert.deepEqual(buttons(recovery.body).map(button => [button.label, button.href]), [['Reset password', { variable: 'actionUrl' }]])
  assert.match(words(recovery.body), /If you did not ask for this, ignore this mail\. Your password has not changed\./)
  const verification = rows['user.email_verification']
  assert.equal(verification.subject, 'Verify your email for {{ tenant.name }}')
  assert.deepEqual(verification.variables.required, ['email', 'actionUrl', 'expiresAt'])
  assert.deepEqual(buttons(verification.body).map(button => [button.label, button.href]), [['Verify my email', { variable: 'actionUrl' }]])
  for (const row of [recovery, verification]) {
    assert.equal(row.transactional, undefined, 'transactional is the default')
    assert.doesNotMatch(row.subject, /actionUrl|token/)
    assert.ok(nodes(row.body).some(node => node.type === 'logo'), 'the brand')
  }
})

test('the relay test template has no variables and names the tenant (kn-dev spec p5/12 C12)', () => {
  const row = read(`${root}/records/message-templates.json`).records.find(record => record.key === 'notify.relay_test')
  assert.equal(template(row), true, JSON.stringify(template.errors))
  assert.equal(row.locale, 'en')
  assert.deepEqual(row.variables, { type: 'object', properties: {}, additionalProperties: false })
  assert.equal(row.subject, 'Test message from {{ tenant.name }}')
  assert.ok(names(row.body).includes('tenant.name'))
})

test('the tenant relay is five tenant settings and a platform port list (kn-dev spec p5/12 Annex A)', () => {
  const definitions = read(`${root}/platform/setting-definitions.json`).records
  const byKey = Object.fromEntries(definitions.map(row => [row.key, row]))
  for (const key of ['notify.relay.host', 'notify.relay.port', 'notify.relay.tls', 'notify.relay.credential', 'notify.relay.from-address']) {
    // Kn-dev spec p9/10 R34: the From address also takes the org-node scope.
    assert.deepEqual(byKey[key].allowedScopes, key === 'notify.relay.from-address' ? ['tenant', 'org-node'] : ['tenant'], key)
    assert.equal(byKey[key].exposure, 'admin', key)
    assert.equal(byKey[key].writePermission, 'MANAGE_EMAIL_RELAY', key)
    assert.equal(byKey[key].guard, true, key)
    assert.equal(byKey[key].category, 'email', key)
  }
  assert.deepEqual(byKey['notify.relay.tls'].schema.enum, ['starttls', 'tls'])
  assert.deepEqual(byKey['notify.relay.credential'].schema['x-kn-ref'], { type: 'credentials', by: 'key', scope: 'tenant', onDelete: 'restrict', credentialTypes: ['smtp-login'] })
  assert.deepEqual(byKey['notify.relay.allowed-ports'].default, [465, 587, 2525])
  assert.deepEqual(byKey['notify.relay.allowed-ports'].allowedScopes, ['platform'])
  assert.equal(byKey['notify.from.name'].category, 'email')
  const types = read(`${root}/records/credential-types.json`).records
  assert.deepEqual(types.find(row => row.key === 'smtp-login').scopes, ['tenant', 'platform'])
})

test('notification flow parameter maps use the bounded shared definition subset', () => {
  const tools = read(`${root}/records/flow-tools.json`).records
  const inputSchema = tools.find(tool => tool.key === 'kn-notify.notify').inputSchema
  const schema = inputSchema.properties.params
  const definition = ajv.compile(read('schemas/settings/definition-schema.v1.schema.json'))
  assert.equal(definition(inputSchema), true, JSON.stringify(definition.errors))
  assert.equal(definition({ maxProperties: -1 }), false)
  assert.equal(definition({ propertyNames: { pattern: 'x', maxLength: 1 } }), false)
  assert.equal(definition({ propertyNames: true }), false)
  const params = ajv.compile(schema)
  assert.equal(params({}), true)
  const twenty = Object.fromEntries(Array.from({ length: 20 }, (_, n) => [`param_${n}`, 'a'.repeat(200)]))
  assert.equal(params(twenty), true)
  assert.equal(params({ ...twenty, oneMore: 'x' }), false)
  assert.equal(params({ ['a'.repeat(64)]: 'x' }), true)
  assert.equal(params({ ['a'.repeat(65)]: 'x' }), false)
  assert.equal(params({ '1bad': 'x' }), false)
  assert.equal(params({ good: 'a'.repeat(201) }), false)
  assert.equal(params({ good: 1 }), false)
})

test('notification work carries only the message ID and rejects mail content', () => {
  const queued = ajv.compile(read('schemas/events/notify-email-queued.v1.schema.json'))
  const message = { messageId: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c3003' }
  assert.equal(queued(message), true)
  for (const field of ['to', 'subject', 'html', 'text', 'variables', 'tenantId']) {
    assert.equal(queued({ ...message, [field]: 'private' }), false)
  }
  assert.equal(queued({}), false)
  assert.equal(queued({ messageId: 'not-a-uuid' }), false)
  const definition = read('packages/core/collections/message-templates.json')
  assert.equal(definition.fields.find(field => field.name === 'variables').schema,
    'https://schemas.kelta.io/kn-protocol/schemas/settings/definition-schema.v1.schema.json')
})


test('internal template responses are limited to three bounded variants', () => {
  const responseSchema = read('schemas/internal/message-template-variants.v1.schema.json')
  const internalAjv = new Ajv({ strict: false }); addFormats(internalAjv)
  internalAjv.addSchema(read('schemas/notify/message-body.v1.schema.json'))
  internalAjv.addSchema(read('schemas/notify/message-template.v1.schema.json'))
  const response = internalAjv.compile(responseSchema)
  const example = structuredClone(responseSchema.examples[0])
  assert.equal(response(example), true)
  example.variants = Array.from({ length: 4 }, () => example.variants[0])
  assert.equal(response(example), false)
  assert.equal(responseSchema.properties.variants.maxItems, 3)
  assert.match(templateSchema.properties.variables.description, /256 KiB/)
})

test('GET projections allow exact sparse fields while POST guarantees the complete resource', () => {
  const schema = read('schemas/notify/email-message.v1.schema.json')
  ajv.addSchema(read('schemas/jsonapi/error-document.schema.json'))
  ajv.addSchema(read('schemas/jsonapi/document.schema.json'))
  ajv.addSchema(schema)
  const sparse = ajv.getSchema(schema.$id)
  const created = ajv.compile({ $ref: `${schema.$id}#/$defs/createdDocument` })
  const id = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0a00'
  const resource = { type: 'email-messages', id, links: { self: `/acme/api/notify/email-messages/${id}` }, attributes: { status: 'QUEUED' } }
  assert.equal(sparse(resource), true, JSON.stringify(sparse.errors))
  assert.equal(created({ jsonapi: { version: '1.1' }, data: resource }), false)
  const full = structuredClone(resource)
  full.attributes = { to: 'ada@example.com', templateKey: 'user.invite', locale: 'en', subject: 'Hi', status: 'QUEUED', attempts: 0, lastError: null, source: 'api', module: null, relay: null, createdAt: '2026-11-03T08:00:00Z', sentAt: null }
  full.relationships = { record: { data: null }, sentBy: { data: null }, flowRun: { data: null } }
  assert.equal(created({ jsonapi: { version: '1.1' }, data: full }), true, JSON.stringify(created.errors))
  delete resource.attributes
  assert.equal(sparse(resource), true, JSON.stringify(sparse.errors))
  resource.attributes = { body_html: 'SECRET' }
  assert.equal(sparse(resource), false)
  const record = ajv.compile({ $ref: `${schema.$id}#/$defs/recordIdentifier` })
  assert.equal(record({ type: `a${'b'.repeat(99)}`, id }), true)
  // A collection name, underscores included (a tenant collection such as `kn_support_threads`,
  // kn-dev spec p6/06 C13); upper case, a leading digit or a dot is not one.
  assert.equal(record({ type: 'kn_support_threads', id }), true)
  for (const type of ['Invalid', '1cases', 'a.b', `a${'b'.repeat(100)}`]) assert.equal(record({ type, id }), false, type)
})


test('published template schema resolves its embedded recursive resource and rejects nested invalid schemas', () => {
  const schema = read('schemas/config/types/message-templates.v1.schema.json')
  const validator = new Ajv({ strict: false, allErrors: true })
  addFormats(validator)
  const check = compileStandalone(validator, schema)
  const row = { key: 'sample', locale: 'en', name: 'Sample', subject: 'Hello', html: '<p>Hello</p>', variables: {
    type: 'object', properties: { owner: { type: 'object', properties: { name: { type: 'string' } } } },
  } }
  assert.equal(check(row), true, JSON.stringify(check.errors))
  const invalidType = structuredClone(row)
  invalidType.variables.properties.owner.properties.name.type = 'arbitrary'
  assert.equal(check(invalidType), false)
  const forbiddenReference = structuredClone(row)
  forbiddenReference.variables.properties.owner.properties.name.$ref = 'https://example.invalid/schema'
  assert.equal(check(forbiddenReference), false)
  const incomplete = structuredClone(schema)
  delete incomplete.$defs
  assert.throws(() => compileStandalone(new Ajv({ strict: false }), incomplete), /resolve reference/)
})

test('the relay page is a seeded setup view of the package (kn-dev spec p5/12 C13, Annex B)', () => {
  const routes = read(`${root}/records/ui-routes.json`).records
  assert.equal(routes.length, 1) // the inbox route moved to core in p8/27 (R16)
  const route = routes.find(r => r.name === 'kn-notify.email-relay')
  assert.equal(route.path, '/m/kn-notify/email-relay')
  assert.equal(route.area, 'setup')
  assert.equal(route.setupCategory, 'administration')
  assert.equal(route.title, 'Email relay')
  assert.deepEqual(route.permissions, ['MANAGE_EMAIL_RELAY', 'VIEW_SETUP'])
  assert.deepEqual(route.target, { kind: 'view', ref: 'kn-notify.email-relay' })
  const view = read(`${root}/records/ui-views.json`).records.find(v => v.name === route.target.ref)
  assert.equal(view.name, route.target.ref)
  assert.equal(view.area, 'setup')
  const nodes = []
  const walk = list => { for (const node of list) { nodes.push(node); for (const slot of Object.values(node.slots ?? {})) walk(slot) } }
  walk(view.definition.nodes)
  const byType = Object.fromEntries(nodes.map(node => [node.type, node]))
  assert.deepEqual(byType['kn.settings'].props, { category: 'email' })
  assert.equal(byType['kn.action-button'].props.route, 'core.credentials')
  assert.deepEqual(byType['kn.email-test-send'].props, { templateKey: 'notify.relay_test' })
  const keys = read(`${root}/records/ui-messages.json`).records.map(row => row.key)
  for (const node of nodes) {
    for (const value of Object.values(node.props)) {
      if (value && typeof value === 'object' && '$message' in value) assert.ok(keys.includes(value.$message), value.$message)
    }
  }
  assert.ok(keys.every(key => key.startsWith('module.kn-notify.')), 'a module key carries its prefix')
})

test('the four unsubscribe pages have no variables and are transactional (kn-dev spec p5/13 C10)', () => {
  const rows = read(`${root}/records/message-templates.json`).records.filter(record => record.key.startsWith('notify.unsubscribe.'))
  assert.deepEqual(rows.map(row => row.key.split('.').pop()), ['confirm', 'done', 'invalid', 'unavailable'])
  for (const row of rows) {
    assert.equal(template(row), true, JSON.stringify(template.errors))
    assert.equal(row.locale, 'en')
    assert.deepEqual(row.variables, { type: 'object', properties: {}, additionalProperties: false })
    assert.ok(!/recipient|<script|<form/.test(row.html + row.subject))
  }
})

test('the two public routes are bounded and take no credential (kn-dev spec p5/13 C13)', () => {
  const routes = read(`${root}/routes.json`).routes
  const unsubscribe = routes.find(route => route.id === 'notify.unsubscribe')
  assert.equal(unsubscribe.auth, 'public')
  assert.equal(unsubscribe.maxBodyBytes, 4096)
  assert.equal(unsubscribe.responseHeaders, 'notify-page')
  assert.deepEqual([...unsubscribe.methods].sort(), ['GET', 'HEAD', 'POST'])
  const feedback = routes.find(route => route.id === 'notify.ses-feedback')
  assert.equal(feedback.auth, 'public')
  assert.equal(feedback.maxBodyBytes, 524288)
  assert.deepEqual(feedback.methods, ['POST'])
  for (const route of [unsubscribe, feedback]) assert.ok(!route.forwardCredentials)
})

test('push: the apns credential is platform-only and bound to its app id (kn-dev spec p8/02 R52)', () => {
  const apns = read(`${root}/records/credential-types.json`).records.find(record => record.key === 'apns')
  assert.deepEqual(apns.scopes, ['platform'])
  assert.equal(apns.testable, false)
  assert.equal(apns.propertiesSchema.properties.appId['x-kn-secret-binding'], true)
  assert.deepEqual(Object.keys(apns.secretSchema.properties), ['authKey'])
  assert.equal(apns.secretSchema.properties.authKey.writeOnly, true)
  const settings = Object.fromEntries(read(`${root}/platform/setting-definitions.json`).records.map(record => [record.key, record]))
  assert.equal(settings['notify.push.enabled'].default, true)
  assert.ok(settings['notify.push.enabled'].allowedScopes.includes('tenant'))
  for (const key of ['notify.push.apns.production-url', 'notify.push.apns.sandbox-url']) {
    assert.equal(settings[key].guard, true)
    assert.match(settings[key].default, /^https:\/\//)
  }
  const routes = read(`${root}/routes.json`).routes
  assert.equal(routes.find(route => route.id === 'notify.push-messages.send').permission, 'SEND_PUSH')
})

test('push: a device registration and the APNs payload match their schemas (kn-dev spec p8/02 R52, R53)', () => {
  const push = new Ajv({ strict: false })
  addFormats(push)
  for (const path of ['schemas/jsonapi/document.schema.json', 'schemas/notify/message-body.v1.schema.json', 'schemas/notify/message-template.v1.schema.json', 'schemas/notify/push-device.v1.schema.json', 'schemas/notify/push-message.v1.schema.json']) push.addSchema(read(path))
  const create = push.getSchema('https://schemas.kelta.io/kn-protocol/schemas/notify/push-device.v1.schema.json#/$defs/create')
  const body = { data: { type: 'push-devices', attributes: { platform: 'apple', token: 'a'.repeat(64), environment: 'sandbox', appId: 'ABCDE12345.io.example.app', locale: 'en-US' } } }
  assert.equal(create(body), true, JSON.stringify(create.errors))
  assert.equal(create({ data: { ...body.data, attributes: { ...body.data.attributes, platform: 'android' } } }), false)
  assert.equal(create({ data: { ...body.data, attributes: { ...body.data.attributes, token: 'XYZ' } } }), false)
  const browser = { platform: 'web', appId: 'kca_00000000000000000000000001', keyVersion: 'v1', locale: 'en-US', subscription: { endpoint: 'https://push.example.test/capability', p256dh: 'BGsX0fLhLEJH-Lzm5WOkQPJ3A32BLeszoPShOUXYmMKWT-NC4v4af5uO5-tKfA-eFivOM1drMV7Oy7ZAaDe_UfU', auth: 'AAAAAAAAAAAAAAAAAAAAAA' } }
  const wrap = attributes => ({ data: { type: 'push-devices', attributes } })
  assert.equal(create(wrap(browser)), true, JSON.stringify(create.errors))
  for (const attributes of [{ ...browser, token: 'a'.repeat(64) }, { ...browser, environment: 'production' }, { ...browser, appId: 'bad' }, { ...browser, keyVersion: '' }, { ...browser, subscription: { ...browser.subscription, extra: true } }, { ...browser, subscription: { ...browser.subscription, auth: 'bad' } }]) assert.equal(create(wrap(attributes)), false)
  const served = push.getSchema('https://schemas.kelta.io/kn-protocol/schemas/notify/push-device.v1.schema.json')
  const { subscription, ...metadata } = browser
  const device = { type: 'push-devices', id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0e01', attributes: { ...metadata, createdAt: '2026-11-29T09:00:00Z', updatedAt: '2026-11-29T09:00:00Z' }, links: { self: '/acme/api/notify/push-devices/019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0e01' } }
  assert.equal(served(device), true, JSON.stringify(served.errors))
  assert.equal(served({ ...device, attributes: { ...device.attributes, subscription } }), false)
  const payload = push.getSchema('https://schemas.kelta.io/kn-protocol/schemas/notify/push-message.v1.schema.json#/$defs/apnsPayload')
  const sent = { aps: { alert: { title: 'Case assigned', body: 'C-1001 is yours' }, 'thread-id': 'case.assigned', 'mutable-content': 1, sound: 'default' }, kn: { workspace: 'https://app.example.com/acme', notificationId: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0f01', route: 'app.case', params: { id: 'x' } } }
  assert.equal(payload(sent), true, JSON.stringify(payload.errors))
  assert.equal(payload({ ...sent, record: {} }), false, 'nothing beyond aps and kn')
})

test('port version 5: notify takes report files to attach, by id alone (kn-dev spec p11/05 R20)', () => {
  const port = new Ajv({ strict: false })
  addFormats(port)
  for (const path of ['jsonapi/document', 'notify/message-body.v1', 'notify/message-template.v1', 'notify/email-message.v1', 'notify/notification.v1']) port.addSchema(read(`schemas/${path}.schema.json`))
  for (const version of [1, 2, 3, 4, 5]) port.addSchema(read(`schemas/ports/kn-notify.send.v${version}.schema.json`))
  const notify = port.getSchema('https://schemas.kelta.io/kn-protocol/schemas/ports/kn-notify.send.v5.schema.json#/$defs/notifyInput')
  const file = { kind: 'report-file', id: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0e01', name: 'Won deals 2026-12-30.pdf' }
  const input = attachments => ({ recipient: '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0e02', templateKey: 'report.file_ready', ...(attachments ? { attachments } : {}) })
  assert.ok(notify(input()), JSON.stringify(notify.errors))
  assert.ok(notify(input([file])), JSON.stringify(notify.errors))
  for (const wrong of [
    [], Array(6).fill(file), [{ ...file, kind: 'attachment' }], [{ ...file, id: 'x' }], [{ ...file, name: '../x.pdf' }], [{ ...file, name: 'a\r\nb' }],
    [{ ...file, url: 'https://example.com/x.pdf' }], [{ ...file, content: 'AAAA' }],
  ]) assert.equal(notify(input(wrong)), false, JSON.stringify(wrong))
})

test('the two stop pages have no variables and say that only this report stops (kn-dev spec p11/06 R19)', () => {
  const rows = read(`${root}/records/message-templates.json`).records.filter(record => record.key.startsWith('notify.stop.'))
  assert.deepEqual(rows.map(row => row.key.split('.').pop()), ['confirm', 'done'])
  for (const row of rows) {
    assert.equal(template(row), true, JSON.stringify(template.errors))
    assert.deepEqual(row.variables, { type: 'object', properties: {}, additionalProperties: false })
    assert.ok(!/recipient|<script|<form/.test(row.html + row.subject))
    assert.match(row.html, /Other mail from .* still reaches you/)
  }
})

test('port version 6: a delivery of a report, and the states of own notifications (kn-dev spec p11/06 R11, R14, R19, R20, R25)', () => {
  const port = new Ajv({ strict: false })
  addFormats(port)
  for (const path of ['jsonapi/document', 'notify/message-body.v1', 'notify/message-template.v1', 'notify/email-message.v1', 'notify/notification.v1']) port.addSchema(read(`schemas/${path}.schema.json`))
  for (const version of [1, 2, 3, 4, 5, 6]) port.addSchema(read(`schemas/ports/kn-notify.send.v${version}.schema.json`))
  const schema = name => port.getSchema(`https://schemas.kelta.io/kn-protocol/schemas/ports/kn-notify.send.v6.schema.json#/$defs/${name}`)
  const notify = schema('notifyInput')
  const id = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0e01'
  const file = { kind: 'report-delivery', id, part: 'pdf', name: 'Won deals 2026-12-30.pdf' }
  const input = { address: 'someone@example.com', templateKey: 'report.delivery', stop: { kind: 'report-schedule', id }, purpose: 'report-delivery', unlisted: true, attachments: [file, { ...file, part: 'chart' }, { kind: 'report-file', id, name: 'a.pdf' }] }
  assert.ok(notify(input), JSON.stringify(notify.errors))
  for (const wrong of [
    { address: 'nobody' }, { stop: { kind: 'report', id } }, { stop: { kind: 'report-schedule' } }, { purpose: 'news' }, { unlisted: 'yes' },
    { attachments: [{ ...file, part: 'html' }] }, { attachments: [{ kind: 'report-delivery', id, name: 'a.pdf' }] }, { bulk: true },
  ]) assert.equal(notify({ ...input, ...wrong }), false, JSON.stringify(wrong))
  const statuses = schema('statusesInput')
  assert.ok(statuses({ ids: [id] }))
  assert.ok(statuses({ notifications: [id] }))
  for (const wrong of [{}, { notifications: [] }, { notifications: [id, id] }, { ids: [id], notifications: [id] }]) assert.equal(statuses(wrong), false, JSON.stringify(wrong))
  const answer = schema('statusesOutput')
  const channel = { channel: 'email', status: 'SKIPPED', error: 'SUPPRESSED' }
  assert.ok(answer({ notifications: [{ id, channels: [channel] }] }), JSON.stringify(answer.errors))
  assert.equal(answer({ notifications: [{ id, channels: [{ ...channel, address: 'someone@example.com' }] }] }), false)
})

test('the report messages keep figures and the title out of the subject and figures out of the push (kn-dev spec p11/06 R17, R18)', () => {
  const rows = read(`${root}/records/message-templates.json`).records.filter(record => ['report.delivery', 'report.schedule_problem'].includes(record.key))
  assert.equal(rows.length, 2)
  for (const row of rows) {
    assert.equal(row.category, 'reports')
    assert.ok(!/report \}\}|figure|summary|because/.test(row.subject))
    assert.ok(!/figure|summary|because/.test(JSON.stringify(row.channels.push)))
    assert.ok(!/stopUrl/.test(JSON.stringify(row.channels)))
    assert.equal(row.channels['in-app'].route, 'core.app.report')
  }
  assert.deepEqual(rows[0].variables.required, ['report'])
  assert.match(rows[0].html, /cid:chart/)
  for (const problem of rows[1].variables.properties.problem.enum) assert.ok(nodes(rows[1].body).some(node => node.when?.variable === 'problem' && node.when.equals === problem), problem)
})
