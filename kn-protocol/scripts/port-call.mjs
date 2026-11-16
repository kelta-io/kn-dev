// A port call's `callId` (kn-dev spec p4/07 C11): with an `idempotencyKey`, the UUIDv5 (RFC 9562
// §5.5, SHA-1) in the namespace `schemas/modules/port-call.v1.schema.json`'s
// `x-kn-call-id-namespace`, of the tenant id, the caller (`tenant-module:<install id>` or
// `module:<system module id>`), the port, the op and the key, each followed by a newline. So a
// repeated call reaches the provider with the same `Idempotency-Key`, and two callers' equal keys
// never meet. schemas/modules/port-call-vectors.json is built here and checked by
// scripts/port-call-vectors.test.mjs; kn-core's `core_modules::ports` vendors it.
//
//   node scripts/port-call.mjs --write

import { createHash } from 'node:crypto'
import { readFileSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const SCHEMA_FILE = join(root, 'schemas/modules/port-call.v1.schema.json')
export const VECTORS_FILE = join(root, 'schemas/modules/port-call-vectors.json')
export const NAMESPACE = JSON.parse(readFileSync(SCHEMA_FILE, 'utf8'))['x-kn-call-id-namespace']

/** The UUIDv5 of `name` (a string, UTF-8) in `namespace` (a UUID string). */
export function uuidv5(namespace, name) {
  const ns = Buffer.from(namespace.replace(/-/g, ''), 'hex')
  if (ns.length !== 16) throw new Error(`not a UUID: ${namespace}`)
  const hash = createHash('sha1').update(ns).update(Buffer.from(name, 'utf8')).digest().subarray(0, 16)
  hash[6] = (hash[6] & 0x0f) | 0x50
  hash[8] = (hash[8] & 0x3f) | 0x80
  const hex = hash.toString('hex')
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
}

/** The caller's part of the name. */
export const callerName = (caller) => (caller.tenantModule ? `tenant-module:${caller.tenantModule}` : `module:${caller.module}`)

/** The UUIDv5 name: each part followed by `\n`. */
export const callIdName = ({ tenantId, caller, port, op, key }) => [tenantId, caller, port, op, key].map((part) => `${part}\n`).join('')

/** The `callId` of a call with an idempotency key. */
export const callId = (input) => uuidv5(NAMESPACE, callIdName(input))

const TENANT = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0701'
const OTHER_TENANT = '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0702'
const INSTALL = 'tenant-module:0193f5a2-7000-7000-8000-000000000a01'
const OTHER_INSTALL = 'tenant-module:0193f5a2-7000-7000-8000-000000000a02'

export function buildVectors() {
  const cases = [
    ['an install', { tenantId: TENANT, caller: INSTALL, port: 'acc-crm.lookup', op: 'find', key: 'order-17' }],
    ['another install, the same key', { tenantId: TENANT, caller: OTHER_INSTALL, port: 'acc-crm.lookup', op: 'find', key: 'order-17' }],
    ['another tenant, the same caller id and key', { tenantId: OTHER_TENANT, caller: INSTALL, port: 'acc-crm.lookup', op: 'find', key: 'order-17' }],
    ['another op', { tenantId: TENANT, caller: INSTALL, port: 'acc-crm.lookup', op: 'find-many', key: 'order-17' }],
    ['another port', { tenantId: TENANT, caller: INSTALL, port: 'acc-crm.contacts', op: 'find', key: 'order-17' }],
    ['a system module', { tenantId: TENANT, caller: 'module:kn-identity', port: 'kn-notify.send', op: 'send', key: '019a7a10-0000-7000-8000-0000000007b1' }],
    ['a key with every allowed character', { tenantId: TENANT, caller: INSTALL, port: 'acc-crm.lookup', op: 'find', key: 'A-z_0.9:x' }],
  ]
  return {
    description:
      'Port call ids (kn-dev spec p4/07 C11): `callId` = UUIDv5 (RFC 9562, SHA-1) in `namespace` of `name`, which is the tenant id, the caller (`tenant-module:<install id>` or `module:<system module id>`), the port, the op and the idempotency key, each followed by `\\n` (UTF-8). Every vector\'s `callId` differs from every other\'s. scripts/port-call-vectors.test.mjs checks the file; `node scripts/port-call.mjs --write` regenerates it.',
    namespace: NAMESPACE,
    vectors: cases.map(([description, input]) => ({ description, ...input, name: callIdName(input), callId: callId(input) })),
  }
}

if (process.argv.includes('--write')) {
  writeFileSync(VECTORS_FILE, `${JSON.stringify(buildVectors(), null, 2)}\n`)
  console.log(`wrote ${VECTORS_FILE}`)
}

export const readVectors = () => JSON.parse(readFileSync(VECTORS_FILE, 'utf8'))
