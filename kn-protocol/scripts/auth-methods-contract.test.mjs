// The `auth-methods` JSON members (kn-dev spec p5/02, p5/05): the MFA rule's shape.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv from 'ajv/dist/2020.js'
import addFormats from 'ajv-formats'

const read = (p) => JSON.parse(readFileSync(new URL(`../${p}`, import.meta.url), 'utf8'))
const ajv = new Ajv({ strict: false })
addFormats(ajv)
const mfa = ajv.compile(read('schemas/identity/auth-method-mfa.v1.schema.json'))

/** RFC 8176's values that name a second factor or more (spec p5/05 C3). */
const SECOND_FACTOR = ['face', 'fpt', 'hwk', 'iris', 'mca', 'mfa', 'otp', 'retina', 'sc', 'sms', 'swk', 'tel', 'vbm']
/** RFC 8176's single-factor values, which the rule never accepts (review finding 10). */
const SINGLE_FACTOR = ['pwd', 'pin', 'kba', 'user', 'geo', 'rba', 'wia']

test('auth_method_mfa_refuses_single_factor_amr', () => {
  for (const value of SECOND_FACTOR) {
    assert.equal(mfa({ required: 'always', acceptAmr: [value] }), true, `${value}: ${JSON.stringify(mfa.errors)}`)
  }
  assert.equal(mfa({ required: 'always', acceptAmr: SECOND_FACTOR.slice(0, 8) }), true)
  for (const value of SINGLE_FACTOR) {
    assert.equal(mfa({ required: 'always', acceptAmr: [value] }), false, value)
    assert.equal(mfa({ required: 'always', acceptAmr: ['otp', value] }), false, value)
  }
  assert.equal(mfa({ required: 'always', acceptAmr: [] }), false, 'at least one')
  assert.equal(mfa({ required: 'always', acceptAmr: ['otp', 'otp'] }), false, 'unique')
  assert.equal(mfa({ required: 'always', acceptAmr: SECOND_FACTOR.slice(0, 9) }), false, 'at most 8')
  assert.equal(mfa({ required: 'never', acceptAmr: 'mfa' }), false, 'an array')
})

test('the rule keeps its p5/02 shape and its profile names are restrict references', () => {
  const schema = read('schemas/identity/auth-method-mfa.v1.schema.json')
  assert.equal(mfa({ required: 'never' }), true)
  assert.equal(mfa({ required: 'profiles', profiles: ['Ops'] }), true)
  assert.equal(mfa({ required: 'profiles' }), false)
  assert.equal(mfa({ required: 'always', profiles: ['Ops'] }), false)
  assert.equal(mfa({ required: 'never', other: true }), false)
  assert.deepEqual(schema.properties.profiles.items['x-kn-ref'], {
    type: 'profiles',
    by: 'key',
    scope: 'tenant',
    onDelete: 'restrict',
  })
})
