// The audit digest's golden bytes and the catalog's lanes (spec p2/11 → Durable transfer, Audit
// capacity). Every producer's Rust digest is compared with the same golden file.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import { parse } from 'yaml'

const root = join(import.meta.dirname, '..')
const examples = join(root, 'schemas/events/examples')
const catalog = parse(readFileSync(join(root, 'schemas/events/event-types.v1.yaml'), 'utf8'))

function digest(prefix, { producer, schemaVersion, platformActor }, body) {
  const hash = createHash('sha256').update(prefix)
  for (const value of [producer, schemaVersion, platformActor ?? '']) hash.update('\0').update(value)
  return hash.update('\0').update(body).digest('hex')
}

test('the digest golden file matches its framing', () => {
  const golden = JSON.parse(readFileSync(join(examples, 'audit-digest.golden.json'), 'utf8'))
  assert.ok(golden.cases.length >= 4)
  for (const entry of golden.cases) {
    const body = readFileSync(join(examples, entry.example), 'utf8').trimEnd()
    assert.equal(digest(golden.prefix, entry, body), entry.digest, entry.example)
  }
})

test('the digest separates every field', () => {
  const base = { producer: 'kn-core', schemaVersion: 'audit-event.v1', platformActor: null }
  const one = digest('p', base, '{}')
  assert.notEqual(one, digest('p', { ...base, platformActor: 'a:b' }, '{}'))
  assert.notEqual(one, digest('p', { ...base, producer: 'kn-edge' }, '{}'))
  assert.notEqual(digest('p', { ...base, producer: 'kn-a', schemaVersion: 'b' }, ''), digest('p', { ...base, producer: 'kn-', schemaVersion: 'ab' }, ''))
})

test('the catalog names the spec\'s lanes', () => {
  const audit = catalog.eventTypes.filter((entry) => entry.audit)
  // Kn-dev spec p6/12 C36: document.generated, document.downloaded, document.viewed, document.deleted.
  // Kn-dev spec p8/03 R24: token.dpop-mismatch, device-session.revoked, user.signed-out-everywhere,
  // device-authorization.approved and .denied.
  // Kn-dev spec p8/06 R14: operation-plan.created, .withdrawn, .expired, .reserved, .applied, .failed,
  // .unknown (all ordinary).
  // Kn-dev spec p9/01 R22: org-node.created, .moved, .retyped, .status-changed, .updated, .deleted
  // (all ordinary).
  // Kn-dev spec p9/02 R9, R22: org-assignment.created, .updated, .deleted and
  // session.assignment-switched (all ordinary).
  // Kn-dev spec p9/06 R4, R57: work.org-context-ended and records.ancestor-read (both ordinary).
  // Kn-dev spec p9/07 R36: org-node-invitation.sent (ordinary).
  // Kn-dev spec p9/10 R36: org-node-domain.added, .verified, .lapsed, .expired, .moved, .removed and
  // domain-certificate.issued, .renewed, .failed, .revocation-failed, .key-read (all ordinary).
  // Kn-dev spec p9/09 R32: org-node-email-domain.added, .verified, .lapsed, .expired, .moved,
  // .removed (all ordinary).
  // Kn-dev spec p2/47 R10, R15: record.seal-overridden and seal-rule.changed (both ordinary).
  // Kn-dev spec p10/01 R32: lifecycle.changed (ordinary).
  // Kn-dev spec p10/07 R7, R14, R18, R24: data-snapshot.captured, .deleted, .verify-failed and snapshot-spec.changed (ordinary).
  // Kn-dev spec p10/19 R10, R22a, R27, R29, R36, R38, R41: touch.record-written, .record-read, .flow-step (ordinary, retention class touch),
  // audit-export.created, .downloaded, .erased, audit-verification.completed, audit-chain.truncated, audit-row.redacted (ordinary)
  // and the platform entry audit-signing-key.rotated.
  // Kn-dev spec p10/12 R21: llm.call and llm-model.changed (ordinary).
  // Kn-dev spec p10/06 R34: calculation-run.created, .closed, .cancelled, .failed, .verified (ordinary).
  // Kn-dev spec p10/10 R19: org-assignment-node.created, .updated, .deleted (ordinary).
  // Kn-dev spec p10/18 R34: data-key.created, .rotated, .revoked, .restored, .destroyed, .rewrapped, .provider-denied
  // (ordinary) and the platform entries key-provider.unavailable and .recovered.
  // Kn-dev spec p10/11 R29: field-definition-set.created, .published, .retired and field-definition.created, .updated, .deleted (ordinary).
  // Kn-dev spec p10/08 R38: erasure-request.* (seven), legal-hold.* (three), retention-policy.changed, erasure-rule.changed and
  // retention.applied (all ordinary).
  // Kn-dev spec p6/14: vault-credential.web-enrolled (ordinary).
  // Kn-dev spec p10/14: the six impersonation entries (impersonation.*).
  // Kn-dev spec p10/16 and p10/17: the connector and analytics-schema entries (connector.*, connector-webhook-secret.set,
  // connector-inbound.refused, analytics-schema.*, analytics-grant.*, analytics-role.unsafe, analytics.replica-lag).
  // Kn-dev spec p11/02 R20: report.* (five, ordinary).
  // Kn-dev spec p6/17 R30: form-document.* (seven, ordinary).
  // P6/15: the native media receipt and decision (ordinary).
  // Kn-dev spec p11/05 R19: report.exported (ordinary).
  // Kn-dev spec p11/06 R15, R24: report.copy-scheduled, .copy-sent, .files-scheduled, .delivery-failed (ordinary).
  assert.equal(audit.length, 265)
  const lane = (name) => audit.filter((entry) => entry.lane === name).map((entry) => entry.eventType).sort()
  assert.deepEqual(lane('containment'), ['claim-link.revoked', 'connected-app-principal.retired', 'connected-app-principal.suspended', 'connected-app.grant-revoked', 'connected-app.grants-revoked', 'connected-app.secret-deleted', 'consent.withdrawn', 'federated-identity.unlinked', 'federation.backchannel-logout', 'impersonation.ended', 'impersonation.started', 'module-principal.retired', 'module-principal.suspended', 'password.changed', 'pat.revoked', 'tenant-module.disabled', 'tenant-module.failed', 'tenant-module.uninstalled', 'token.dpop-mismatch', 'token.reuse-detected', 'user.status-changed'])
  assert.deepEqual(lane('intake'), ['access.denied'])
  assert.equal(lane('ordinary').length, 220)
  assert.ok(audit.filter((entry) => entry.scope === 'platform').every((entry) => !entry.lane))
})

test('the native media audit contract agrees with the seeded catalog', () => {
  const entry = catalog.eventTypes.find((event) => event.eventType === 'files.public-media.transition')
  const seed = JSON.parse(readFileSync(join(root, '../kn-core/metadata/system/records/event-types.json'), 'utf8'))
  const row = seed.records.find((record) => record.name === entry.eventType)
  assert.deepEqual(row.detailsSchema, entry.detailsSchema)
  assert.deepEqual(row.producers, entry.producers)
  assert.equal(row.lane, entry.lane)
})
