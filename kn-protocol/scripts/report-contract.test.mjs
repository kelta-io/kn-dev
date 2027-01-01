// Kn-dev spec p11/01: the report contracts. The problem codes are a closed list with a text each
// (R23), the two texts a hidden and a missing name share say the same (R21), the published examples
// and every conformance case fit the format, and the result of each fits `report-result.v1` (R51).
import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

const read = (path) => JSON.parse(readFileSync(new URL(`../schemas/${path}`, import.meta.url), 'utf8'))
const report = read('reporting/report.v1.schema.json')
const { problems } = read('reporting/report-problems.json')
const result = read('reporting/report-result.v1.schema.json')

const ajv = new Ajv2020({ strict: false })
addFormats(ajv)
for (const file of ['ui/value-format.v1.schema.json', 'ui/relative-value.v1.schema.json', 'jsonapi/document.schema.json', 'jsonapi/error-document.schema.json'])
  ajv.addSchema(read(file))
ajv.addSchema(result)
ajv.addSchema(report)
const isReport = ajv.getSchema(report.$id)
const isResult = ajv.getSchema(result.$id)

test('every problem code is listed once, with a plain text', () => {
  const codes = problems.map((p) => p.code)
  assert.equal(new Set(codes).size, codes.length)
  for (const problem of problems) {
    assert.ok(['error', 'warning', 'notice'].includes(problem.severity), problem.code)
    assert.ok(problem.detail.length > 0, problem.code)
    // Texts name labels, never SQL or type names.
    for (const text of [problem.detail, problem.hint ?? ''])
      assert.doesNotMatch(text, /\b(SQL|SELECT|GROUP BY|JOIN|PICKLIST|LOOKUP|DATETIME|NUMERIC|UUID)\b/, problem.code)
  }
})

test('a hidden name and a missing one read the same, and never fail a check', () => {
  for (const code of ['REPORT_FIELD_UNAVAILABLE', 'REPORT_COLLECTION_UNAVAILABLE', 'REPORT_METRIC_UNAVAILABLE']) {
    const problem = problems.find((p) => p.code === code)
    assert.equal(problem.severity, 'warning', code)
    assert.match(problem.detail, /is not available to you$/, code)
  }
})

test('the examples fit the format, and an unknown member does not', () => {
  for (const example of report.examples) assert.ok(isReport(example), JSON.stringify(isReport.errors))
  const [first] = report.examples
  assert.equal(isReport({ ...first, layout: {} }), false)
  assert.equal(isReport({ ...first, datasets: [] }), false)
})

test('a value takes what its function needs and nothing else', () => {
  const value = ajv.getSchema(`${report.$id}#/$defs/value`)
  assert.ok(value({ key: 'n', fn: 'count' }))
  assert.equal(value({ key: 'n', fn: 'count', field: 'stage' }), false)
  assert.equal(value({ key: 'n', fn: 'sum' }), false)
  assert.equal(value({ key: 'n', fn: 'percentile', field: 'cost' }), false)
  assert.ok(value({ key: 'n', fn: 'percentile', field: 'cost', p: 95 }))
  assert.equal(value({ key: 'n', fn: 'median', field: 'cost', p: 50 }), false)
  assert.equal(value({ key: 'n', calc: { fn: 'shareOf', value: 'won' } }), false)
})

// R47a: a tool's schema is in the model's context before it does anything, and kn-mcp copies every
// `$ref` where it is used, so the format stays out of a request and is read once, when it is needed.
test('a request takes the definition as an object', () => {
  for (const name of ['report-check', 'report-preview', 'report-drill', 'report-drivers', 'report-draft']) {
    const request = read(`reporting/${name}.v1.schema.json`)
    const { definition } = request.properties.data.properties.attributes.properties
    assert.deepEqual(Object.keys(definition).sort(), ['description', 'type'], name)
    assert.equal(definition.type, 'object', name)
    if (name !== 'report-draft') assert.match(definition.description, /describe_report_format/, name)
    assert.doesNotMatch(JSON.stringify(request.properties), /"\$ref":"[^"]*report\.v1/, name)
  }
})

// Kn-dev spec p11/02: the requests of the saved reports' routes take what they say and no more.
test('a run, a drill, a share and a transfer fit their contracts', () => {
  for (const name of ['report-page', 'report-run', 'report-drill', 'report-share', 'report-transfer', 'report-grantee', 'report-registration'])
    ajv.addSchema(read(`reporting/${name}.v1.schema.json`))
  const request = (name) => ajv.getSchema(`https://schemas.kelta.io/kn-protocol/schemas/reporting/${name}.v1.schema.json`)
  const of = (type, attributes, named) => ({
    data: {
      type,
      attributes,
      relationships: Object.fromEntries(Object.entries(named).map(([name, kind]) => [name, { data: { type: kind, id: 'x' } }])),
    },
  })
  const report = { report: 'reports' }
  const cases = [
    ['report-run', of('report-runs', {}, report), true],
    ['report-run', of('report-runs', { mode: 'background', parameters: { since: '2026-01-01' } }, report), true],
    ['report-run', of('report-runs', { mode: 'later' }, report), false],
    ['report-run', of('report-runs', {}, {}), false],
    ['report-drill', of('report-drills', { dataset: 'a', row: { kind: 'total', keys: [] } }, report), true],
    ['report-drill', of('report-drills', { row: { kind: 'total', keys: [] } }, report), false],
    ['report-share', of('report-shares', { access: 'edit' }, { ...report, user: 'users' }), true],
    ['report-share', of('report-shares', { access: 'own' }, { ...report, user: 'users' }), false],
    ['report-share', of('report-shares', {}, { user: 'users' }), false],
    ['report-transfer', of('report-transfers', { to: 'workspace', dryRun: true }, report), true],
    ['report-transfer', of('report-transfers', { to: 'self', name: 'won-deals-2' }, report), true],
    ['report-transfer', of('report-transfers', { to: 'self', name: 'Won deals' }, report), false],
    ['report-transfer', of('report-transfers', { to: 'everyone' }, report), false],
  ]
  for (const [name, body, fits] of cases) {
    const valid = request(name)
    assert.equal(valid(body), fits, `${name} ${JSON.stringify(body)}: ${JSON.stringify(valid.errors)}`)
  }
})

// Kn-dev spec p11/03 §7: Ask, summaries, the source card and what changed.
test('a draft, a summary and the drivers fit their contracts', () => {
  for (const name of ['report-draft', 'report-summary', 'report-drivers', 'report-source', 'report-options'])
    if (!ajv.getSchema(`https://schemas.kelta.io/kn-protocol/schemas/reporting/${name}.v1.schema.json`)) ajv.addSchema(read(`reporting/${name}.v1.schema.json`))
  const at = (name, pointer = '') => ajv.getSchema(`https://schemas.kelta.io/kn-protocol/schemas/reporting/${name}.v1.schema.json${pointer}`)
  const draft = (attributes, relationships) => ({ data: { type: 'report-drafts', attributes, ...(relationships ? { relationships } : {}) } })
  const ask = at('report-draft')
  assert.ok(ask(draft({ question: 'Won deals by region' })), JSON.stringify(ask.errors))
  assert.ok(ask(draft({ question: 'By month' }, { previous: { data: { type: 'report-drafts', id: 'x' } } })))
  assert.equal(ask(draft({ question: '' })), false)
  assert.equal(ask(draft({ question: 'x'.repeat(2001) })), false)
  const stop = at('report-draft', '#/$defs/patch')
  assert.ok(stop({ data: { type: 'report-drafts', id: 'x', attributes: { status: 'cancelled' } } }))
  assert.equal(stop({ data: { type: 'report-drafts', id: 'x', attributes: { status: 'completed' } } }), false)
  const drivers = at('report-drivers')
  assert.ok(drivers({ data: { type: 'report-drivers', attributes: { dataset: 'a', value: 'won', by: ['region'] } } }), JSON.stringify(drivers.errors))
  assert.equal(drivers({ data: { type: 'report-drivers', attributes: { dataset: 'a' } } }), false)
  const part = at('report-summary', '#/$defs/part')
  assert.ok(part({ text: 'Won rose by ' }))
  assert.ok(part({ column: { key: 'won', label: 'Won', type: 'number' }, value: '12' }), JSON.stringify(part.errors))
  assert.equal(part({ html: '<b>12</b>' }), false)
})

// R29: the definition takes a summary, and a page says only that it wants one.
test('a report may ask for a summary', () => {
  const [first] = report.examples
  assert.ok(isReport({ ...first, summary: { enabled: true, instructions: 'Say what moved.', datasets: ['open'] } }), JSON.stringify(isReport.errors))
  assert.equal(isReport({ ...first, summary: { enabled: true, instructions: 'x'.repeat(501) } }), false)
  assert.equal(isReport({ ...first, summary: { instructions: 'x' } }), false)
})

// R17: the administrators' list holds nothing of what is in a report.
test('a registration has no content', () => {
  const text = JSON.stringify(read('reporting/report-registration.v1.schema.json').properties)
  for (const name of ['"definition"', '"description":{"type"', '"parameters"', '"page"']) assert.ok(!text.includes(name), name)
})

const conformance = new URL('../schemas/reporting/conformance/', import.meta.url)
for (const file of readdirSync(conformance).filter((name) => name.endsWith('.json')).sort()) {
  test(`conformance ${file}`, () => {
    const { cases } = JSON.parse(readFileSync(new URL(file, conformance), 'utf8'))
    assert.ok(cases.length > 0)
    for (const one of cases) {
      assert.ok(isReport(one.definition), `${one.name}: ${JSON.stringify(isReport.errors)}`)
      assert.ok(isResult(one.expected), `${one.name}: ${JSON.stringify(isResult.errors)}`)
    }
  })
}

// Kn-dev spec p11/04 §7: the source list, versions, and what a check tells a builder.
const view = read('ui/view.v1.schema.json')
if (!ajv.getSchema(view.$id)) ajv.addSchema(view)
const named = (name, pointer = '') => {
  const id = `https://schemas.kelta.io/kn-protocol/schemas/reporting/${name}.v1.schema.json`
  if (!ajv.getSchema(id)) ajv.addSchema(read(`reporting/${name}.v1.schema.json`))
  return ajv.getSchema(`${id}${pointer}`)
}
const jsonapi = { version: '1.1' }
const links = { self: '/acme/api/x' }

test('a source list names collections and metrics, and nothing else', () => {
  named('report-page')
  const list = named('report-source-list')
  const row = (attributes) => ({ jsonapi, links, data: [{ type: 'report-sources', id: 'deals', attributes }] })
  const deals = { name: 'deals', label: 'Deals', metrics: [{ name: 'won', label: 'Won deals' }] }
  assert.ok(list(row(deals)), JSON.stringify(list.errors))
  assert.equal(list(row({ ...deals, records: 12 })), false, 'no counts')
  assert.equal(list({ ...row(deals), meta: undefined, hidden: 2 }), false)
})

test('a version says what its report said, and when', () => {
  const version = (attributes) => ({
    type: 'report-versions',
    id: '01890000-0000-7000-8000-000000000001',
    attributes: { number: 1, title: 'Deals', description: null, savedByName: null, savedAt: '2026-12-31T10:00:00Z', present: true, ...attributes },
    relationships: { report: { data: { type: 'reports', id: 'rpt_x' } } },
  })
  const one = named('report-version')
  const list = named('report-version', '#/$defs/list')
  assert.ok(one({ jsonapi, links, data: version({ definition: report.examples[0] }) }), JSON.stringify(one.errors))
  assert.ok(list({ jsonapi, links, data: [version({}), version({ present: false })] }), JSON.stringify(list.errors))
  assert.equal(one({ jsonapi, links, data: version({ number: 0 }) }), false)
  // Who saved it is a name; a version names no account.
  assert.equal(one({ jsonapi, links, data: version({ savedBy: 'u1' }) }), false)
})

test('a transfer says how many earlier versions go', () => {
  const attributes = JSON.stringify(read('reporting/report-transfer.v1.schema.json'))
  assert.match(attributes, /"removedVersions"/)
})

test('a check for a builder fits its contract', () => {
  named('report-page')
  const answer = named('report-check', '#/$defs/response')
  const fix = { label: 'Add a date range', edits: [{ op: 'add', path: '/datasets/0/filter', value: { all: [] } }] }
  const checks = (attributes) => ({ jsonapi, data: { type: 'report-checks', id: '01890000-0000-7000-8000-000000000001', attributes } })
  const problem = { pointer: '/datasets/0/compare', code: 'REPORT_COMPARE_RANGE', severity: 'error', detail: 'x', fixes: [fix] }
  const stops = [{ dataset: 'a', status: 'tooLarge', fixes: [fix] }]
  assert.ok(answer(checks({ valid: false, problems: [problem], datasets: [], reading: [], stops })), JSON.stringify(answer.errors))
  assert.equal(answer(checks({ valid: false, problems: [{ ...problem, fixes: [{ ...fix, edits: [{ op: 'move', from: '/a', path: '/b' }] }] }], datasets: [] })), false)
  assert.equal(answer(checks({ valid: true, problems: [], datasets: [], stops: [{ ...stops[0], status: 'slow' }] })), false)
})

// R19: a way out is one of three edits. What the checker makes of each is core-reporting's `fixes::tests`.
test('every fix in the list of problems is an edit the checker knows', () => {
  const { stops } = read('reporting/report-problems.json')
  const fixes = [...problems, ...stops].flatMap((entry) => entry.fixes ?? [])
  assert.ok(fixes.length > 0)
  for (const { label, edits } of fixes) {
    assert.ok(label.length > 0)
    for (const edit of edits) {
      const [kind, ...others] = Object.keys(edit)
      assert.deepEqual(others, [], label)
      assert.ok(['addRow', 'addFilter', 'setLimit'].includes(kind), `${label}: ${kind}`)
    }
  }
})

// Kn-dev spec p11/05 §7: paper, files and paper previews.
test('a report says how it is printed', () => {
  const [first] = report.examples
  const paper = (member) => isReport({ ...first, paper: member })
  assert.ok(paper({}), JSON.stringify(isReport.errors))
  assert.ok(paper({ size: 'LEGAL', orientation: 'landscape', breakBefore: ['by-month'] }), JSON.stringify(isReport.errors))
  for (const wrong of [{ size: 'A5' }, { orientation: 'up' }, { breakBefore: [''] }, { footer: true }]) assert.equal(paper(wrong), false, JSON.stringify(wrong))
})

test('a report file is asked for, mailed to its person and described', () => {
  const ask = named('report-file')
  const file = (attributes, relationships = { report: { data: { type: 'reports', id: 'x' } } }) => ({ data: { type: 'report-files', attributes, relationships } })
  assert.ok(ask(file({ format: 'pdf' })), JSON.stringify(ask.errors))
  assert.ok(ask(file({ format: 'csv', dataset: 'won', parameters: { since: '2026-01-01' }, timeZone: 'Europe/Berlin', emailMe: true })), JSON.stringify(ask.errors))
  assert.equal(ask(file({ format: 'docx' })), false)
  assert.equal(ask(file({})), false)
  assert.equal(ask(file({ format: 'pdf', recipient: 'x' })), false, 'nobody else gets it')
  assert.equal(ask(file({ format: 'pdf' }, {})), false)
  const mail = named('report-file', '#/$defs/patch')
  const patch = (attributes) => ({ data: { type: 'report-files', id: 'x', attributes } })
  assert.ok(mail(patch({ emailMe: true })), JSON.stringify(mail.errors))
  assert.ok(mail(patch({ emailMe: false })), JSON.stringify(mail.errors))
  assert.equal(mail(patch({})), false)
  assert.equal(mail(patch({ emailMe: true, recipient: 'x' })), false)
})

test('a paper preview has at most three pages', () => {
  const ask = named('report-paper-preview')
  const preview = (attributes) => ({ data: { type: 'report-paper-previews', attributes } })
  assert.ok(ask(preview({ definition: {} })), JSON.stringify(ask.errors))
  assert.ok(ask(preview({ definition: {}, pages: [1, 2, 9] })), JSON.stringify(ask.errors))
  assert.equal(ask(preview({ definition: {}, pages: [1, 2, 3, 4] })), false)
  assert.equal(ask(preview({})), false)
})

// Kn-dev spec p11/06 §7: schedules, runs, deliveries, subscriptions.
test('a schedule is asked for in the words of its form', () => {
  const ask = named('report-schedule')
  const schedule = (attributes) => ({ data: { type: 'report-schedules', attributes: { cron: '0 8 * * 1', timeZone: 'Europe/Berlin', ...attributes }, relationships: { report: { data: { type: 'reports', id: 'x' } } } } })
  const above = { dataset: 'won', value: 'amount', is: 'above', amount: '1000.50' }
  assert.ok(ask(schedule({})), JSON.stringify(ask.errors))
  assert.ok(ask(schedule({ condition: above, channels: ['email', 'in-app'], attach: [{ format: 'pdf' }, { format: 'csv', dataset: 'won' }], recipients: [{ kind: 'user', id: 'a' }, { kind: 'profile', id: 'b' }, { kind: 'node', id: 'c', includeBelow: true }, { kind: 'chat', target: 'team' }] })), JSON.stringify(ask.errors))
  assert.ok(ask(schedule({ data: 'copy', confirmed: true, recipients: [{ kind: 'address', address: 'someone@example.com' }] })), JSON.stringify(ask.errors))
  for (const wrong of [
    { channels: ['sms'] }, { channels: [] }, { attach: [{ format: 'html' }] }, { data: 'all' }, { onNonWorkingDay: 'later' },
    { condition: { ...above, amount: 1000.5 } }, { condition: { ...above, is: 'equals' } }, { owner: 'x' }, { recipients: [{ kind: 'user' }] },
  ]) assert.equal(ask(schedule(wrong)), false, JSON.stringify(wrong))
})

test('a run is asked for by its schedule, or as a test of a report, never with a recipient', () => {
  const ask = named('report-schedule-run')
  const run = (attributes, relationships) => ({ data: { type: 'report-schedule-runs', attributes, relationships } })
  const schedule = { schedule: { data: { type: 'report-schedules', id: 'x' } } }
  const report = { report: { data: { type: 'reports', id: 'x' } } }
  assert.ok(ask(run({}, schedule)), JSON.stringify(ask.errors))
  assert.ok(ask(run({ channels: ['email'], timeZone: 'UTC' }, report)), JSON.stringify(ask.errors))
  assert.equal(ask(run({}, { ...schedule, ...report })), false)
  assert.equal(ask(run({}, {})), false)
  assert.equal(ask(run({ recipients: [{ kind: 'user', id: 'a' }] }, report)), false, 'a test goes to whoever asks')
})

test('a delivery has no figure, no address of a person and no time that would tell on them', () => {
  const row = read('reporting/report-delivery.v1.schema.json').$defs.delivery.properties.attributes
  assert.deepEqual(Object.keys(row.properties), ['kind', 'name', 'status', 'reason', 'refused', 'channels'])
  assert.ok(row.properties.status.enum.includes('handled'))
  assert.equal(row.additionalProperties, false)
})

test('a subscription can only be stopped or wanted again', () => {
  const patch = named('report-subscription', '#/$defs/patch')
  const body = (attributes) => ({ data: { type: 'report-subscriptions', id: 'x', attributes } })
  for (const stopped of [true, false]) assert.ok(patch(body({ stopped })), JSON.stringify(patch.errors))
  for (const wrong of [{}, { stopped: 'yes' }, { stopped: true, report: 'x' }]) assert.equal(patch(body(wrong)), false, JSON.stringify(wrong))
})
