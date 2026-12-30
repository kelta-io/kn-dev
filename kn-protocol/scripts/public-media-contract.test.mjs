// p6/15 B2-B4, B9: closed native-media shapes; runtime authorization is independently checked.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { test } from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

const ajv = new Ajv2020({ strict: false, allErrors: true })
addFormats(ajv)
const compile = (path) => ajv.compile(JSON.parse(readFileSync(new URL(`../schemas/${path}`, import.meta.url), 'utf8')))
const policy = compile('settings/public-media-policies.v1.schema.json')
const request = compile('modules/public-media-requests.v1.schema.json')
const capability = compile('internal/kn-files-public-media.v1.schema.json')
const wire = (prefix) => `${prefix}_${'0'.repeat(21)}1`
const uuid = 'a6e04751-99f5-4513-9131-4b50d17bb76f'
const assertion = 'signed.native.assertion'
const signedBody = Buffer.from('{}').toString('base64url')

const configured = {
  collectionId: wire('col'), catalogCollectionId: wire('col'), catalogReferenceFieldId: wire('fld'),
  guestReadEnabled: false, guestIntakeEnabled: true, publicationMode: 'moderated',
  allowCaption: false, allowedTypes: ['image/png', 'image/jpeg'], maxObjectBytes: 15000000,
  maxPending: 1000, maxDailyAttempts: 100, maxDailyBytes: 100000000, moderationTtlSeconds: 2592000,
}

test('policy list is closed, empty by default, and uses the approved review ceilings', () => {
  assert.equal(policy([]), true)
  assert.equal(policy([configured]), true, JSON.stringify(policy.errors))
  assert.equal(policy([{ ...configured, maxPending: 1001 }]), false)
  assert.equal(policy([{ ...configured, moderationTtlSeconds: 2592001 }]), false)
  assert.equal(policy([{ ...configured, allowedTypes: ['image/svg+xml'] }]), false)
  assert.equal(policy([{ ...configured, allowedTypes: ['image/png', 'image/png'] }]), false)
  assert.equal(policy([{ ...configured, catalogReferenceFieldId: wire('usr') }]), false)
  assert.equal(policy([{ ...configured, collectionId: uuid }]), false)
  assert.equal(policy([{ ...configured, wildcard: true }]), false)
  assert.equal(policy([{ ...configured, publicationMode: 'automatic' }]), false)
  assert.equal(policy([{ ...configured, publicationMode: 'automatic', guestReadEnabled: true }]), true)
})

const doc = (type, attributes) => ({ data: { type, attributes } })
const intake = {
  collection: 'facility-photos', catalogKey: wire('fac'), name: 'photo.png',
  contentType: 'image/png', size: 128, sha256: 'a'.repeat(64),
}

test('public requests cannot supply tenant, owner, storage keys or a prospective record id', () => {
  assert.equal(request(doc('public-media-uploads', intake)), true, JSON.stringify(request.errors))
  for (const name of ['tenantId', 'owner', 'record', 'storageKey', 'publicId']) {
    assert.equal(request(doc('public-media-uploads', { ...intake, [name]: uuid })), false, name)
  }
  assert.equal(request(doc('public-media-uploads', { ...intake, contentType: 'image/svg+xml' })), false)
  assert.equal(request(doc('public-media-uploads', { ...intake, catalogKey: uuid })), false)
  assert.equal(request(doc('public-media-completions', { completionSecret: 'x'.repeat(43) })), true)
  assert.equal(request(doc('public-media-completions', { completionSecret: 'x'.repeat(42) })), false)
  assert.equal(request(doc('public-media-publications', { collection: 'facility-photos', record: wire('pho'), attachmentId: wire('att') })), true)
  assert.equal(request(doc('public-media-approvals', { decision: 'approve' })), true)
  assert.equal(request(doc('public-media-approvals', { decision: 'approve', otherRecord: wire('pho') })), false)
})

test('the internal capability is a closed operation union with bounded batches and original signed bytes', () => {
  assert.equal(capability({ assertion, operation: 'reserve', uploadId: uuid, attachmentId: uuid, publicId: uuid, body: signedBody }), true, JSON.stringify(capability.errors))
  assert.equal(capability({ assertion, operation: 'reserve', uploadId: uuid, attachmentId: uuid, publicId: uuid, body: 'x'.repeat(21847) }), false)
  assert.equal(capability({ assertion, operation: 'reserve', uploadId: uuid, attachmentId: uuid, publicId: uuid, body: signedBody, record: wire('pho') }), false)
  assert.equal(capability({ assertion, operation: 'readPublishedParent', publicIds: [uuid] }), true)
  assert.equal(capability({ assertion, operation: 'readPublishedParent', publicIds: ['a6e04751-99f5-7513-9131-4b50d17bb76f'] }), false)
  assert.equal(capability({ assertion, operation: 'readPublishedParent', publicIds: [uuid, uuid] }), false)
  assert.equal(capability({ assertion, operation: 'readPublishedParent', publicIds: [uuid], collection: 'private' }), false)
  assert.equal(capability({ assertion, operation: 'compensatePristine', uploadId: uuid, receiptId: uuid }), true)
  assert.equal(capability({ assertion, operation: 'compensatePristine', uploadId: uuid, receiptId: uuid, record: wire('pho') }), false)
  assert.equal(capability({ assertion, operation: 'approvePublication', uploadId: uuid, receiptId: uuid }), false)
  assert.equal(capability({ assertion, operation: 'approvePublication', uploadId: uuid, receiptId: uuid, body: signedBody }), true)
  assert.equal(capability({ assertion, operation: 'deleteRecord', record: wire('pho') }), false)
})
