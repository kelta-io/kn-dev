// A direct action call's `callId` (kn-dev spec p5/16 C4): with an `idempotencyKey`, the UUIDv5
// (RFC 9562 §5.5, SHA-1) in the namespace `schemas/modules/action-call.v1.schema.json`'s
// `x-kn-call-id-namespace`, of the install id, the caller's user id, the action's tool key
// `<moduleId>.<key>` and the key, each followed by a newline. So a retried call reaches the module
// with the same `Idempotency-Key`, and two callers' (or two actions') equal keys never meet.
// schemas/modules/action-call-vectors.json is built here and checked by
// scripts/action-call-vectors.test.mjs; kn-core's `core_modules::direct` tests read it.
//
//   node scripts/action-call.mjs --write

import { createHash } from 'node:crypto'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const SCHEMA_FILE = join(root, 'schemas/modules/action-call.v1.schema.json')
export const VECTORS_FILE = join(root, 'schemas/modules/action-call-vectors.json')
export const NAMESPACE = JSON.parse(readFileSync(SCHEMA_FILE, 'utf8'))['x-kn-call-id-namespace']

/** The UUIDv5 of `name` (a string, UTF-8) in `namespace` (a UUID string), as `port-call.mjs`'s. */
export function uuidv5(namespace, name) {
  const ns = Buffer.from(namespace.replace(/-/g, ''), 'hex')
  if (ns.length !== 16) throw new Error(`not a UUID: ${namespace}`)
  const hash = createHash('sha1').update(ns).update(Buffer.from(name, 'utf8')).digest().subarray(0, 16)
  hash[6] = (hash[6] & 0x0f) | 0x50
  hash[8] = (hash[8] & 0x3f) | 0x80
  const hex = hash.toString('hex')
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
}

/** The UUIDv5 name: each part followed by `\n`. */
export const callIdName = ({ install, caller, action, key }) => [install, caller, action, key].map((part) => `${part}\n`).join('')

/** The `callId` of a direct call with an idempotency key. */
export const callId = (input) => uuidv5(NAMESPACE, callIdName(input))

const INSTALL = '0193f5a2-7000-7000-8000-000000000a01'
const OTHER_INSTALL = '0193f5a2-7000-7000-8000-000000000a02'
const CALLER = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0b01'
const OTHER_CALLER = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0b02'

export function buildVectors() {
  const cases = [
    ['a caller', { install: INSTALL, caller: CALLER, action: 'acc-crm.sync-order', key: 'order-17' }],
    ['another caller, the same key', { install: INSTALL, caller: OTHER_CALLER, action: 'acc-crm.sync-order', key: 'order-17' }],
    ['another install, the same caller and key', { install: OTHER_INSTALL, caller: CALLER, action: 'acc-crm.sync-order', key: 'order-17' }],
    ['another action, the same key', { install: INSTALL, caller: CALLER, action: 'acc-crm.export', key: 'order-17' }],
    ['a key with every allowed character', { install: INSTALL, caller: CALLER, action: 'acc-crm.sync-order', key: 'A-z_0.9:x' }],
  ]
  return {
    description:
      'Direct action call ids (kn-dev spec p5/16 C4): `callId` = UUIDv5 (RFC 9562, SHA-1) in `namespace` of `name`, which is the install id, the caller\'s user id, the action\'s tool key `<moduleId>.<key>` and the idempotency key, each followed by `\\n` (UTF-8). Every vector\'s `callId` differs from every other\'s. scripts/action-call-vectors.test.mjs checks the file; `node scripts/action-call.mjs --write` regenerates it.',
    namespace: NAMESPACE,
    vectors: cases.map(([description, input]) => ({ description, ...input, name: callIdName(input), callId: callId(input) })),
  }
}

if (process.argv.includes('--write')) {
  writeFileSync(VECTORS_FILE, `${JSON.stringify(buildVectors(), null, 2)}\n`)
  console.log(`wrote ${VECTORS_FILE}`)
}

export const readVectors = () => JSON.parse(readFileSync(VECTORS_FILE, 'utf8'))
