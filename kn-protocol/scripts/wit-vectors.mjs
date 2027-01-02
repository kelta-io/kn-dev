// kn-dev spec p4/11 → The conformance stub: the check vectors of `wit/vectors/`. Each is code a
// module version could pin (a component or a JavaScript bundle) with the result `check` must
// give for it. kn-core's `core_wasm::check` and kn-conformance's `wasm-components` check both run
// them, so the install gate and the author's kit agree.
//
// The components here are built from WIT alone: `wasm-tools component embed --dummy` makes a core
// module whose exports trap, and `component new` wraps it. So a vector has the imports and
// exports of its world and no behavior, which is all `check` reads. The guest SDKs' real stubs
// are vendored as built (`VENDORED`).
//
// `node scripts/wit-vectors.mjs` rewrites the files; `--check` fails when one would change.
import { createHash } from 'node:crypto'
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { componentEmbed, componentNew, componentWit, parse } from '@bytecodealliance/jco'

const root = fileURLToPath(new URL('..', import.meta.url))
export const WIT_DIR = join(root, 'wit/kn-extension')
export const VECTORS_DIR = join(root, 'wit/vectors')
export const WORLD = 'kn:extension/write@1.0.0'
export const CODES = ['WASM_COMPONENT_INVALID', 'WASM_WORLD_UNSUPPORTED', 'WASM_WORLD_MISMATCH', 'WASM_IMPORT_NOT_ALLOWED']

const FOREIGN = (pkg, iface) => `
package ${pkg} {
    interface ${iface} {
        call: func(target: string) -> u32;
    }
}
`

// Each component vector: the WIT package it is built from (the real one, edited), and the world.
const COMPONENTS = [
  {
    name: 'write',
    about: 'The world as written: Both exports and the log, record and write-context imports.',
    world: 'write',
    expect: 'ok',
  },
  {
    name: 'hooks-only',
    about: 'Exports `hooks` and no `validators`.',
    world: 'hooks-only',
    add: 'world hooks-only {\n    import log;\n    import records;\n    export hooks;\n}\n',
    expect: 'WASM_WORLD_MISMATCH',
  },
  {
    name: 'wrong-export-type',
    about: '`validators.validate` returns a number, not a list of problems.',
    world: 'write',
    replace: { 'validators.wit': 'package kn:extension@1.0.0;\n\ninterface validators {\n    use types.{write};\n    validate: func(write: write) -> u32;\n}\n' },
    expect: 'WASM_WORLD_MISMATCH',
  },
  {
    name: 'unknown-import',
    about: 'Imports an interface no platform offers.',
    world: 'extra',
    add: `world extra {\n    import log;\n    import records;\n    import acme:host/thing@1.0.0;\n    export hooks;\n    export validators;\n}\n${FOREIGN('acme:host@1.0.0', 'thing')}`,
    expect: 'WASM_IMPORT_NOT_ALLOWED',
    detail: 'acme:host/thing@1.0.0',
  },
  {
    name: 'wasi-http',
    about: 'Imports `wasi:http`: no network in the write world.',
    world: 'extra',
    add: `world extra {\n    import log;\n    import records;\n    import wasi:http/outgoing-handler@0.2.0;\n    export hooks;\n    export validators;\n}\n${FOREIGN('wasi:http@0.2.0', 'outgoing-handler')}`,
    expect: 'WASM_IMPORT_NOT_ALLOWED',
    detail: 'wasi:http/outgoing-handler@0.2.0',
  },
  {
    name: 'wasi-sockets',
    about: 'Imports `wasi:sockets`.',
    world: 'extra',
    add: `world extra {\n    import log;\n    import records;\n    import wasi:sockets/tcp-create-socket@0.2.0;\n    export hooks;\n    export validators;\n}\n${FOREIGN('wasi:sockets@0.2.0', 'tcp-create-socket')}`,
    expect: 'WASM_IMPORT_NOT_ALLOWED',
    detail: 'wasi:sockets/tcp-create-socket@0.2.0',
  },
  {
    name: 'world-2',
    about: 'Built against a `2.0.0` this platform does not offer; its manifest entry says so.',
    world: 'write',
    version: '2.0.0',
    declared: { world: 'kn:extension/write@2.0.0' },
    expect: 'WASM_WORLD_UNSUPPORTED',
  },
  {
    name: 'world-2-declared-1',
    about: 'Exports the `2.0.0` interfaces under a manifest entry that names `1.0.0`.',
    world: 'write',
    version: '2.0.0',
    expect: 'WASM_WORLD_MISMATCH',
  },
]

const RAW = [
  {
    name: 'core-module',
    file: 'core-module.wasm',
    about: 'A core WebAssembly module, not a component.',
    bytes: async () => Buffer.from(await parse('(module (func (export "run")))')),
    expect: 'WASM_COMPONENT_INVALID',
  },
  {
    name: 'not-wasm',
    file: 'not-wasm.wasm',
    about: 'Bytes that are no WebAssembly at all.',
    bytes: async () => Buffer.from('this is not wasm\n'),
    expect: 'WASM_COMPONENT_INVALID',
  },
  {
    name: 'bundle-with-import',
    file: 'bundle-with-import.js',
    about: 'A JavaScript bundle with an `import` declaration: a bundle is one self-contained ES module.',
    declared: { type: 'javascript' },
    bytes: async () => Buffer.from("import { helper } from './helper.js'\n\nexport function beforeSave(write) {\n  return helper(write)\n}\n"),
    expect: 'WASM_COMPONENT_INVALID',
  },
  {
    name: 'bundle-not-utf8',
    file: 'bundle-not-utf8.js',
    about: 'A JavaScript bundle that is not UTF-8.',
    declared: { type: 'javascript' },
    bytes: async () => Buffer.from([0x65, 0x78, 0x70, 0x6f, 0x72, 0x74, 0x20, 0xff, 0xfe, 0x0a]),
    expect: 'WASM_COMPONENT_INVALID',
  },
]

// The guest SDKs' real stubs (kn-dev spec p4/11 → The conformance stub), vendored as built: the
// files live in `wit/vectors/` and are pinned here by digest. They come from a kn-sdk-rust
// release (`scripts/build-wasm-guests.sh`, reproducible); to move to a newer one, copy its
// release assets over the files and update the digests and `from`.
const VENDORED = [
  {
    name: 'stub',
    file: 'kn-extension-stub.wasm',
    about: 'The conformance stub built on the Rust guest SDK `kn-extension`: every verdict and host function.',
    from: 'kelta-io/kn-sdk-rust v0.34.0, crates/kn-extension/stub',
    sha256: '75fae2c087de7ca585b31e823c8b867a482dc654d31d32abb8a178697e4b9ce5',
    expect: 'ok',
  },
  {
    name: 'stub-net',
    file: 'kn-extension-net.wasm',
    about: 'The stub that also opens a TCP socket: its `wasi:sockets` imports are its only fault.',
    from: 'kelta-io/kn-sdk-rust v0.34.0, crates/kn-extension/stub-net',
    sha256: '92bd868dd19604205e61120c7970c55028450edcc6832c1ba6d7fe4f5fb7ce75',
    expect: 'WASM_IMPORT_NOT_ALLOWED',
    detail: 'wasi:sockets/',
  },
  {
    name: 'stub-bundle',
    file: 'stub.js',
    about: 'The conformance stub as a JavaScript bundle, plus `net`, which calls `fetch`. A bundle\'s check outside a sandbox is its text only: UTF-8 and no `import` declaration.',
    from: 'kelta-io/kn-sdk-web 7b72fbf, packages/extension/stub/stub.js (built by `kn-extension bundle`)',
    declared: { type: 'javascript' },
    sha256: '98ff4256d079d6c78b066bc64d4d743d75ab2e0117b50dd8582242717218d92f',
    expect: 'ok',
  },
]

async function component(vector) {
  const dir = mkdtempSync(join(tmpdir(), 'kn-wit-'))
  try {
    for (const file of readdirSync(WIT_DIR)) {
      let text = vector.replace?.[file] ?? readFileSync(join(WIT_DIR, file), 'utf8')
      if (vector.version) text = text.replace('package kn:extension@1.0.0;', `package kn:extension@${vector.version};`)
      writeFileSync(join(dir, file), text)
    }
    if (vector.add) writeFileSync(join(dir, 'vector.wit'), `package kn:extension@${vector.version ?? '1.0.0'};\n\n${vector.add}`)
    const embedded = await componentEmbed({ dummy: true, witPath: dir, world: vector.world })
    return Buffer.from(await componentNew(embedded))
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}

/** Every vector's bytes and its entry of `vectors.json`. */
export async function build() {
  const files = new Map()
  const vectors = []
  const entry = (v, file, bytes) => {
    files.set(file, bytes)
    vectors.push({
      name: v.name,
      about: v.about,
      file,
      sha256: createHash('sha256').update(bytes).digest('hex'),
      declared: { world: WORLD, type: 'component', ...v.declared },
      expect: v.expect,
      ...(v.detail ? { detail: v.detail } : {}),
    })
  }
  for (const v of COMPONENTS) entry(v, `${v.name}.wasm`, await component(v))
  for (const v of RAW) entry(v, v.file, await v.bytes())
  for (const v of VENDORED) {
    const bytes = readFileSync(join(VECTORS_DIR, v.file))
    const sha256 = createHash('sha256').update(bytes).digest('hex')
    if (sha256 !== v.sha256) throw new Error(`wit/vectors/${v.file} is ${sha256}, not its pinned ${v.sha256} (${v.from})`)
    entry(v, v.file, bytes)
    vectors[vectors.length - 1].from = v.from
  }
  const index = {
    $comment: 'Generated by scripts/wit-vectors.mjs (kn-dev spec p4/11). `expect` is `ok` or the check code; `detail`, when present, is text the refusal\'s detail contains. `declared` is the `wasmComponents[]` entry\'s `world` and `type`.',
    world: WORLD,
    codes: CODES,
    vectors,
  }
  files.set('vectors.json', Buffer.from(`${JSON.stringify(index, null, 2)}\n`))
  return files
}

/** The WIT world of a component, as `wasm-tools component wit` prints it. */
export const witOf = (bytes) => componentWit(bytes)

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const check = process.argv.includes('--check')
  const files = await build()
  let drift = 0
  for (const [file, bytes] of files) {
    const path = join(VECTORS_DIR, file)
    let current = null
    try {
      current = readFileSync(path)
    } catch {}
    if (current && current.equals(bytes)) continue
    if (check) {
      console.error(`wit/vectors/${file} is not what scripts/wit-vectors.mjs builds`)
      drift += 1
    } else {
      writeFileSync(path, bytes)
      console.log(`wrote wit/vectors/${file}`)
    }
  }
  // `script.json` is written by hand: the `script` interface's cases (kn-dev spec p8/42).
  const stray = readdirSync(VECTORS_DIR).filter((f) => !files.has(f) && f !== 'README.md' && f !== 'script.json')
  for (const file of stray) {
    console.error(`wit/vectors/${file} is not a vector`)
    drift += 1
  }
  if (drift) process.exit(1)
}
