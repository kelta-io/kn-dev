#!/usr/bin/env node
// The distribution's modules (kn-dev spec p4/01 C21): builds each `modules/<id>/kn-package.json`
// from `modules/<id>/package/` and writes the digest into `modules/<id>/kn-module.json`.
//
//   node scripts/module-packages.mjs           # writes both files of every module
//   node scripts/module-packages.mjs --check   # fails when either file is stale
//
// The package document (`schemas/module/package-document.v1.schema.json`) lists every file below
// `package/` as `{path, content}`, sorted by path (byte order), and is serialized as RFC 8785
// canonical JSON with no final newline. The manifest's `package.sha256` is the SHA-256 of those
// bytes. `modules/index.json` lists the module ids in apply order; validate.mjs checks it against
// the directories. kn-core, kn-notify and kn-sdk-rust read each module's `kn-module.json` and
// `kn-package.json` in place through links (kn-dev spec ops/monorepo D6).

import { createHash } from 'node:crypto'
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'

export const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const MODULES = join(root, 'modules')
export const MANIFEST = 'kn-module.json'
export const DOCUMENT = 'kn-package.json'

/** RFC 8785 (JCS) for the JSON this tool writes: strings, integers, arrays, objects. */
export function jcs(value) {
  if (Array.isArray(value)) return `[${value.map(jcs).join(',')}]`
  if (value !== null && typeof value === 'object') {
    // JCS sorts member names by their UTF-16 code units, as Array.prototype.sort does.
    return `{${Object.keys(value)
      .sort()
      .map((k) => `${JSON.stringify(k)}:${jcs(value[k])}`)
      .join(',')}}`
  }
  if (typeof value === 'number' && !Number.isSafeInteger(value)) throw new Error(`jcs: ${value} is not an integer`)
  return JSON.stringify(value)
}

export const sha256 = (bytes) => createHash('sha256').update(bytes).digest('hex')

const byteOrder = (a, b) => Buffer.compare(Buffer.from(a, 'utf8'), Buffer.from(b, 'utf8'))

function filesBelow(dir, out = []) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name)
    if (statSync(p).isDirectory()) filesBelow(p, out)
    else out.push(p)
  }
  return out
}

/** The package document of the directory `packageDir`, as canonical bytes (a string). */
export function packageDocument(packageDir) {
  const files = filesBelow(packageDir)
    .map((file) => ({ path: relative(packageDir, file).split('\\').join('/'), content: readFileSync(file, 'utf8') }))
    .sort((a, b) => byteOrder(a.path, b.path))
  return jcs({ formatVersion: 1, files })
}

/** `kn-module.json` as written: two-space JSON and a final newline. */
export const manifestText = (manifest) => `${JSON.stringify(manifest, null, 2)}\n`

/** The module directories below `modules/`, sorted. */
export function moduleIds() {
  return existsSync(MODULES)
    ? readdirSync(MODULES)
        .filter((name) => statSync(join(MODULES, name)).isDirectory())
        .sort()
    : []
}

/** What each module's two files must hold: [{id, document, manifest}] (texts). */
export function expected() {
  return moduleIds().map((id) => {
    const dir = join(MODULES, id)
    const document = packageDocument(join(dir, 'package'))
    const current = JSON.parse(readFileSync(join(dir, MANIFEST), 'utf8'))
    const manifest = manifestText({ ...current, package: { path: DOCUMENT, sha256: sha256(document) } })
    return { id, document, manifest }
  })
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  const check = process.argv.includes('--check')
  const stale = []
  for (const { id, document, manifest } of expected()) {
    const dir = join(MODULES, id)
    for (const [name, text] of [
      [DOCUMENT, document],
      [MANIFEST, manifest],
    ]) {
      const file = join(dir, name)
      const current = existsSync(file) ? readFileSync(file, 'utf8') : null
      if (current === text) continue
      if (check) stale.push(relative(root, file))
      else writeFileSync(file, text)
    }
  }
  if (stale.length > 0) {
    console.error(`stale: ${stale.join(', ')}; run node scripts/module-packages.mjs`)
    process.exit(1)
  }
}
