// The git connector (kn-dev spec p3/15): the six local connection settings and their grammars, the
// eight platform limits, the `local` flag, the push resource and its codes, the drift output and
// the audit entries.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'
import { parse } from 'yaml'

const root = join(import.meta.dirname, '..')
const read = (path) => JSON.parse(readFileSync(join(root, path), 'utf8'))
const ajv = new Ajv({ strict: false })
addFormats(ajv)
for (const path of ['schemas/settings/definition-schema.v1.schema.json', 'schemas/settings/setting-definition.v1.schema.json']) ajv.addSchema(read(path))
const definition = ajv.getSchema('https://schemas.kelta.io/kn-protocol/schemas/settings/setting-definition.v1.schema.json')
const pushSchema = read('schemas/config/config-git-push.v1.schema.json')
ajv.addSchema(pushSchema)
const push = ajv.getSchema(pushSchema.$id)
const create = ajv.getSchema(`${pushSchema.$id}#/$defs/create`)
const drift = ajv.compile(read('schemas/jobs/config-git-drift-output.v1.schema.json'))
const settings = new Map(read('packages/core/platform/setting-definitions.json').records.map((r) => [r.key, r]))
const catalog = parse(readFileSync(join(root, 'schemas/events/event-types.v1.yaml'), 'utf8'))

// The value check `git-ref-name` (definition-schema.v1): no `/`-separated part ends in `.lock`.
const gitRefName = (value) => value.split('/').every((part) => !part.endsWith('.lock'))
const accepts = (key, value) => new RegExp(settings.get(key).schema.pattern, 'u').test(value) && (settings.get(key).schema['x-kn-check'] !== 'git-ref-name' || gitRefName(value))

test('the connection is six local tenant guard settings', () => {
  const perms = {
    'config.git.credential': 'MANAGE_CREDENTIALS',
    'config.git.branch': 'CUSTOMIZE_APPLICATION',
    'config.git.path': 'CUSTOMIZE_APPLICATION',
    'config.git.environment': 'CUSTOMIZE_APPLICATION',
    'config.git.branch-prefix': 'CUSTOMIZE_APPLICATION',
    'config.git.allow-public-repository': 'MANAGE_CREDENTIALS',
  }
  const defaults = {
    'config.git.credential': null,
    'config.git.branch': '',
    'config.git.path': '.',
    'config.git.environment': 'default',
    'config.git.branch-prefix': 'kelta/save/',
    'config.git.allow-public-repository': false,
  }
  for (const [key, permission] of Object.entries(perms)) {
    const r = settings.get(key)
    assert.ok(r, key)
    assert.deepEqual(r.allowedScopes, ['tenant'], key)
    assert.equal(r.exposure, 'admin', key)
    assert.equal(r.guard, true, key)
    assert.equal(r.local, true, key)
    assert.equal(r.category, 'config.git', key)
    assert.equal(r.writePermission, permission, key)
    assert.deepEqual(r.default, defaults[key], key)
  }
  assert.deepEqual(settings.get('config.git.credential').schema['x-kn-ref'], {
    type: 'credentials',
    by: 'key',
    scope: 'tenant',
    onDelete: 'restrict',
    credentialTypes: ['github-token'],
  })
  assert.equal([...settings.values()].filter((r) => r.local).length, 6)
})

test('branch names git refuses are refused', () => {
  for (const good of ['', 'main', 'release/1.2', 'team_a/feature-x', 'a/b/c/d/e/f/g/h/i/j', 'v1.2.3']) assert.ok(accepts('config.git.branch', good), good)
  for (const bad of ['release..1', 'release.', '.hidden', 'main.lock', 'team/x.lock/main', 'x.lock/y', '/main', 'main/', 'a//b', 'a b', 'a~b', 'a^b', 'a:b', 'a/b/c/d/e/f/g/h/i/j/k', 'x'.repeat(201)]) {
    assert.ok(!accepts('config.git.branch', bad) || bad.length > settings.get('config.git.branch').schema.maxLength, bad)
  }
  for (const good of ['kelta/save/', 'a/', 'a/b/c/d/e/']) assert.ok(accepts('config.git.branch-prefix', good), good)
  for (const bad of ['ma', '/kelta/', 'kelta', 'kelta//', 'a/b/c/d/e/f/', 'x.lock/', '.kelta/']) assert.ok(!accepts('config.git.branch-prefix', bad), bad)
})

test('the path and the environment follow the tree rules', () => {
  for (const good of ['.', 'config', 'a/b', '...', '.github', 'tenant~1/x%20y']) assert.ok(accepts('config.git.path', good), good)
  for (const bad of ['', '..', 'a/../b', 'a/./b', './a', 'a//b', '/a', 'a/', 'a b', 'a\\b']) assert.ok(!accepts('config.git.path', bad), bad)
  for (const good of ['default', 'dev', 'prod-eu-1']) assert.ok(accepts('config.git.environment', good), good)
  for (const bad of ['', 'Dev', '1dev', 'dev.eu', 'a'.repeat(64)]) assert.ok(!accepts('config.git.environment', bad), bad)
})

test('the limits are platform settings with their bounds', () => {
  const limits = {
    'config.git.call-timeout-ms': [1000, 60000, 15000],
    'config.git.deadline-seconds': [30, 900, 180],
    'config.git.max-response-bytes': [1048576, 268435456, 33554432],
    'config.git.max-request-bytes': [1048576, 67108864, 16777216],
    'config.git.max-tree-entries': [100, 100000, 20000],
    'config.git.push.max-attempts': [1, 10, 3],
    'config.git.push.backoff-seconds': [1, 3600, 30],
    'config.git.pushes.keep': [1, 1000, 100],
  }
  for (const [key, [minimum, maximum, value]] of Object.entries(limits)) {
    const r = settings.get(key)
    assert.ok(r, key)
    assert.deepEqual(r.schema, { type: 'integer', minimum, maximum }, key)
    assert.equal(r.default, value, key)
    assert.deepEqual(r.allowedScopes, ['platform'], key)
    assert.equal(r.exposure, 'platform', key)
    assert.ok(!r.local, key)
  }
})

test('local is a tenant-only flag', () => {
  const base = { key: 'config.git.path', label: 'x', category: 'config.git', schema: { type: 'string' }, default: '.', exposure: 'admin', local: true }
  assert.equal(definition({ ...base, allowedScopes: ['tenant'] }), true, JSON.stringify(definition.errors))
  assert.equal(definition({ ...base, allowedScopes: ['platform', 'tenant'] }), false)
  assert.equal(definition({ ...base, allowedScopes: ['platform'] }), false)
  assert.equal(definition({ ...base, allowedScopes: ['platform'], local: false }), true)
})

test('a push row and its request', () => {
  for (const example of pushSchema.examples) assert.equal(push(example), true, JSON.stringify(push.errors))
  const [committed] = pushSchema.examples
  assert.equal(push({ ...committed, attributes: { ...committed.attributes, errorCode: 'SOMETHING_ELSE' } }), false)
  assert.equal(push({ ...committed, attributes: { ...committed.attributes, commit: 'A1B2' } }), false)
  assert.equal(push({ ...committed, attributes: { ...committed.attributes, token: 'x' } }), false)
  assert.equal(create({ data: { type: 'config-git-pushes' } }), true)
  assert.equal(create({ data: { type: 'config-git-pushes', attributes: { title: 'Save' } } }), true)
  assert.equal(create({ data: { type: 'config-git-pushes', attributes: { title: 'two\nlines' } } }), false)
  assert.equal(create({ data: { type: 'config-git-pushes', attributes: { title: '' } } }), false)
  assert.equal(create({ data: { type: 'config-git-pushes', attributes: { title: 'x'.repeat(201) } } }), false)
  assert.equal(create({ data: { type: 'config-git-pushes', attributes: { status: 'SUCCEEDED' } } }), false)
  const codes = new Set(pushSchema.$defs.errorCode.enum)
  for (const code of ['CREDENTIAL_UNAVAILABLE', 'GIT_RATE_LIMITED', 'GIT_BRANCH_MOVED', 'CONFIG_GIT_CONNECTION_CHANGED', 'EXPORT_INCOMPLETE_VISIBILITY', 'DEADLINE_EXCEEDED', 'ABANDONED']) assert.ok(codes.has(code), code)
})

test('drift stores counts and names only', () => {
  assert.equal(drift({ configured: false }), true)
  assert.equal(drift({ configured: false, inSync: true }), false)
  const configured = { configured: true, inSync: true, environment: 'dev', repository: 'acme/c', baseBranch: 'main', commit: 'a'.repeat(40), written: 0, removed: 0, unchanged: 3 }
  assert.equal(drift(configured), true, JSON.stringify(drift.errors))
  assert.equal(drift({ ...configured, paths: ['x'] }), false)
  const { commit: _, ...noCommit } = configured
  assert.equal(drift(noCommit), false)
})

test('three audit entries record a save', () => {
  const byType = new Map(catalog.eventTypes.map((e) => [e.eventType, e]))
  for (const type of ['config-git.push-requested', 'config-git.content-sent', 'config-git.pushed']) {
    const entry = byType.get(type)
    assert.ok(entry, type)
    assert.equal(entry.audit, true)
    assert.equal(entry.lane, 'ordinary')
    const example = read(`schemas/events/${entry.examples[0]}`)
    assert.equal(example.payload.target.type, 'config-git-push')
    assert.ok(!JSON.stringify(example).includes('github_pat_'))
  }
})
