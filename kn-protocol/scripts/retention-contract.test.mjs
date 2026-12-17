// Retention job types (kn-dev spec p3/04 C3, C10, C14): one output shape for every retention type,
// kn-notify's catalog row and seeded schedule, the native job call that runs it (kn-dev spec p4/07
// C21: `POST /jobs/email-log.retention`, `schemas/modules/job-call.v1`), and the audit entry an
// armed audit sweep writes.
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
const outputSchema = read('schemas/jobs/retention-output.v1.schema.json')
const output = ajv.compile(outputSchema)
ajv.addSchema(read('schemas/module/manifest.v2.schema.json'))
const call = read('schemas/modules/job-call.v1.schema.json')
ajv.addSchema(call)
const request = ajv.getSchema(call.$id)
const notify = 'modules/kn-notify/package'
const manifest = read('modules/kn-notify/kn-module.json')

// A schema's validating shape: annotations (title, description, examples, $id) left out.
function shape(schema) {
  if (Array.isArray(schema)) return schema.map(shape)
  if (schema === null || typeof schema !== 'object') return schema
  return Object.fromEntries(
    Object.entries(schema)
      .filter(([key]) => !['$schema', '$id', 'title', 'description', 'examples'].includes(key))
      .map(([key, value]) => [key, key === 'properties' ? Object.fromEntries(Object.entries(value).map(([k, v]) => [k, shape(v)])) : shape(value)]),
  )
}

test('the retention output has exactly its five members', () => {
  const good = { dryRun: true, cutoff: '2026-09-09T03:17:00Z', matched: 3, deleted: 0, remaining: false }
  assert.equal(output(good), true, JSON.stringify(output.errors))
  assert.equal(output({ ...good, extra: 1 }), false)
  for (const member of Object.keys(good)) {
    const { [member]: _, ...missing } = good
    assert.equal(output(missing), false, `${member} is required`)
  }
  assert.equal(output({ ...good, matched: -1 }), false)
  assert.equal(output({ ...good, cutoff: 'yesterday' }), false)
})

test("kn-notify's retention type takes no parameters and answers the retention output", () => {
  const { collection, records } = read(`${notify}/records/job-types.json`)
  assert.equal(collection, 'job-types')
  assert.deepEqual(records.map((r) => r.key), ['kn-notify.email-log.retention', 'kn-notify.inbox.retention', 'kn-notify.deliveries.retention'])
  const [type] = records
  assert.equal(type.owner, 'module:kn-notify')
  assert.equal(type.runsAs, 'system')
  assert.deepEqual(type.scopes, ['tenant'])
  assert.deepEqual(type.parametersSchema, { type: 'object', additionalProperties: false })
  assert.deepEqual(shape(type.outputSchema), shape(outputSchema))
  assert.equal(type.timeoutSeconds, 600)
  assert.deepEqual(type.retry, { maxAttempts: 3, backoffSeconds: 60 })
})

test("kn-notify seeds one active schedule per retention type, without parameters, and the settings it reads", () => {
  const { collection, records } = read(`${notify}/records/scheduled-jobs.json`)
  assert.equal(collection, 'scheduled-jobs')
  assert.deepEqual(records.slice(0, 1), [
    {
      name: 'email-log-retention',
      description: records[0].description,
      jobType: 'kn-notify.email-log.retention',
      parameters: {},
      cron: '7 4 * * *',
      timeZone: 'UTC',
      active: true,
      overlap: 'skip',
      missedRuns: 'once',
    },
  ])
  const settings = read(`${notify}/platform/setting-definitions.json`).records
  const window = settings.find((s) => s.key === 'notify.log-retention.max-age-days')
  const dryRun = settings.find((s) => s.key === 'notify.log-retention.dry-run')
  assert.deepEqual([window.default, window.schema.minimum, window.schema.maximum], [90, 1, 3650])
  assert.deepEqual(window.allowedScopes, ['platform', 'tier', 'tenant'])
  assert.equal(dryRun.default, true)
  assert.deepEqual(dryRun.allowedScopes, ['platform', 'tenant'])
  for (const s of [window, dryRun]) assert.equal(s.category, 'retention')
})

test("the type is kn-notify's native job email-log.retention, its key the module's namespace (kn-dev spec p4/07 C21)", () => {
  const [type] = read(`${notify}/records/job-types.json`).records
  const [job] = manifest.jobs
  assert.deepEqual(manifest.jobs.map((j) => j.key), ['email-log.retention', 'inbox.retention', 'deliveries.retention'])
  assert.equal(type.key, `${manifest.id}.${job.key}`)
  assert.equal(job.runtime, 'native')
  assert.equal(job.timeoutMs, type.timeoutSeconds * 1000, 'the manifest deadline is the catalog row\'s')
  const run = {
    runId: '019a4b2c-3d4e-7f50-8a61-000000000401',
    job: job.key,
    dueAt: '2026-11-08T04:07:00Z',
    attempt: 1,
    parameters: {},
    settings: {},
    timeoutMs: job.timeoutMs,
  }
  assert.equal(request(run), true, JSON.stringify(request.errors))
  assert.equal(request({ ...run, tenantId: '7d3c3a5e-1f2b-4c6d-8e9f-0a1b2c3d4e5f' }), false, 'the tenant is the assertion\'s')
  assert.equal(request({ ...run, jobType: type.key }), false, 'the call names the manifest job, not the catalog key')
})

test('an armed audit sweep writes one tenant audit entry with its cutoff and count', () => {
  const catalog = parse(readFileSync(join(root, 'schemas/events/event-types.v1.yaml'), 'utf8'))
  const entry = catalog.eventTypes.find((e) => e.eventType === 'audit.retention-applied')
  assert.ok(entry)
  assert.deepEqual([entry.scope, entry.audit, entry.lane, entry.category], ['tenant', true, 'ordinary', 'audit'])
  assert.deepEqual(entry.producers, ['kn-core'])
  const details = ajv.compile(entry.detailsSchema)
  assert.equal(details({ cutoff: '2025-11-08T03:41:00Z', deleted: 20 }), true)
  assert.equal(details({ cutoff: '2025-11-08T03:41:00Z', deleted: 0 }), false, 'a run that deleted nothing writes no entry')
  assert.equal(details({ cutoff: '2025-11-08T03:41:00Z', deleted: 2, matched: 2 }), false)
})
