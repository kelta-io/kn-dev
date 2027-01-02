// kn-dev spec p4/11 §6 (WIT): the package `kn:extension@1.0.0` parses, its worlds have the imports
// and exports the spec names, and every check vector is what `wit-vectors.mjs` builds, with a
// valid expectation.
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { readFileSync, readdirSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import { componentEmbed, componentNew } from '@bytecodealliance/jco'
import { parse as parseYaml } from 'yaml'
import { CODES, VECTORS_DIR, WIT_DIR, WORLD, build, witOf } from './wit-vectors.mjs'

const root = new URL('..', import.meta.url)
const index = JSON.parse(readFileSync(join(VECTORS_DIR, 'vectors.json'), 'utf8'))
const lines = (wit, keyword) => wit.split('\n').map((l) => l.trim()).filter((l) => l.startsWith(`${keyword} `)).map((l) => l.slice(keyword.length + 1, -1)).sort()

const worldOf = async (world) => witOf(await componentNew(await componentEmbed({ dummy: true, witPath: WIT_DIR, world })))

test('the package parses, and the world `write` imports log, records and write context and exports hooks and validators', async () => {
  const wit = await worldOf('write')
  assert.deepEqual(lines(wit, 'import'), ['kn:extension/log@1.0.0', 'kn:extension/records@1.0.0', 'kn:extension/types@1.0.0', 'kn:extension/write-context@1.0.0'])
  assert.deepEqual(lines(wit, 'export'), ['kn:extension/hooks@1.0.0', 'kn:extension/validators@1.0.0'])
})

test('the world `js-engine` imports log, records and write context and exports only `javascript` and `script`', async () => {
  const wit = await worldOf('js-engine')
  assert.deepEqual(lines(wit, 'import'), ['kn:extension/log@1.0.0', 'kn:extension/records@1.0.0', 'kn:extension/types@1.0.0', 'kn:extension/write-context@1.0.0'])
  assert.deepEqual(lines(wit, 'export'), ['kn:extension/javascript@1.0.0', 'kn:extension/script@1.0.0'])
})

test('every WIT file is in the package kn:extension@1.0.0', () => {
  const files = readdirSync(WIT_DIR).sort()
  assert.deepEqual(files, ['calculation.wit', 'calculator.wit', 'hooks.wit', 'javascript.wit', 'js-engine.wit', 'log.wit', 'records.wit', 'script.wit', 'types.wit', 'validators.wit', 'write-context.wit', 'write.wit'])
  for (const file of files) assert.match(readFileSync(join(WIT_DIR, file), 'utf8'), /^package kn:extension@1\.0\.0;\n/, file)
})

test('the manifest schema offers exactly this world and the calculation world (kn-dev spec p10/06 R3)', () => {
  const schema = JSON.parse(readFileSync(new URL('schemas/module/manifest.v2.schema.json', root), 'utf8'))
  assert.deepEqual(schema.$defs.wasmComponent.properties.world.enum, [WORLD, 'kn:extension/calculation@1.0.0'])
  assert.equal(index.world, WORLD)
})

test('the vectors are what the generator builds', async () => {
  const files = await build()
  // `script.json` holds source text and values, written by hand (kn-dev spec p8/42 R9).
  assert.deepEqual(readdirSync(VECTORS_DIR).filter((file) => file !== 'script.json').sort(), [...files.keys()].sort())
  for (const [file, bytes] of files) assert.ok(readFileSync(join(VECTORS_DIR, file)).equals(bytes), `wit/vectors/${file} drifted: run node scripts/wit-vectors.mjs`)
})

test('every vector has a digest, a declaration and a known expectation', () => {
  const catalog = parseYaml(readFileSync(new URL('errors.yaml', root), 'utf8'))
  const findings = new Set(catalog.findings.map((f) => f.code))
  for (const code of CODES) assert.ok(findings.has(code), `${code} is in errors.yaml findings`)
  assert.deepEqual(index.codes, CODES)
  const names = new Set()
  for (const v of index.vectors) {
    assert.ok(!names.has(v.name), `${v.name} is listed once`)
    names.add(v.name)
    assert.equal(createHash('sha256').update(readFileSync(join(VECTORS_DIR, v.file))).digest('hex'), v.sha256, v.name)
    assert.match(v.declared.world, /^kn:extension\/write@\d+\.\d+\.\d+$/, v.name)
    assert.ok(['component', 'javascript'].includes(v.declared.type), v.name)
    assert.ok(v.expect === 'ok' || CODES.includes(v.expect), `${v.name}: ${v.expect}`)
    assert.equal(v.file.endsWith('.js'), v.declared.type === 'javascript', v.name)
  }
  // One case of every code the fetch can answer, and one that passes.
  for (const expect of ['ok', ...CODES]) assert.ok(index.vectors.some((v) => v.expect === expect), `a vector expects ${expect}`)
})

test('the refused components differ from the world only where their name says', async () => {
  const wit = async (name) => witOf(readFileSync(join(VECTORS_DIR, `${name}.wasm`)))
  assert.deepEqual(lines(await wit('hooks-only'), 'export'), ['kn:extension/hooks@1.0.0'])
  assert.ok(lines(await wit('wasi-http'), 'import').includes('wasi:http/outgoing-handler@0.2.0'))
  assert.ok(lines(await wit('wasi-sockets'), 'import').includes('wasi:sockets/tcp-create-socket@0.2.0'))
  assert.ok(lines(await wit('unknown-import'), 'import').includes('acme:host/thing@1.0.0'))
  assert.deepEqual(lines(await wit('world-2'), 'export'), ['kn:extension/hooks@2.0.0', 'kn:extension/validators@2.0.0'])
  // A core module starts with the core version word, a component with the component layer's.
  assert.deepEqual([...readFileSync(join(VECTORS_DIR, 'core-module.wasm')).subarray(0, 8)], [0, 0x61, 0x73, 0x6d, 1, 0, 0, 0])
  assert.deepEqual([...readFileSync(join(VECTORS_DIR, 'write.wasm')).subarray(0, 8)], [0, 0x61, 0x73, 0x6d, 0x0d, 0, 1, 0])
})

test('the catalog has the four answers of a module on a write, and the fetch refusal', () => {
  const catalog = parseYaml(readFileSync(new URL('errors.yaml', root), 'utf8'))
  const status = Object.fromEntries(catalog.codes.map((c) => [c.code, c.status]))
  assert.equal(status.MODULE_REJECTED, 422)
  assert.equal(status.MODULE_CONFLICT, 409)
  assert.equal(status.MODULE_FAILED, 422)
  assert.equal(status.MODULE_UNAVAILABLE, 503)
  assert.equal(status.INVALID_WASM_COMPONENT, 422)
  const meta = new Set(catalog.meta.map((m) => m.key))
  for (const key of ['module', 'version', 'capability', 'moduleCode', 'reason', 'problem', 'file']) assert.ok(meta.has(key), `meta.${key}`)
})
