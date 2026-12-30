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
  for (const name of ['report-check', 'report-preview']) {
    const request = read(`reporting/${name}.v1.schema.json`)
    const { definition } = request.properties.data.properties.attributes.properties
    assert.deepEqual(Object.keys(definition).sort(), ['description', 'type'], name)
    assert.equal(definition.type, 'object', name)
    assert.match(definition.description, /describe_report_format/, name)
    assert.doesNotMatch(JSON.stringify(request.properties), /"\$ref":"[^"]*report\.v1/, name)
  }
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
