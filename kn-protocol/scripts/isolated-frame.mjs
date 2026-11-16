// The reference frame document of an isolated module component (kn-dev spec p4/14 C5, Annex A).
// kn-core writes the same bytes for each `block` expose of an installed tenant version, at index
// load, and answers them on the isolated host with `Kn-Script-Hashes` set to the import map's
// hash. `schemas/ui/isolated-frame-vectors.json` fixes the bytes; scripts/isolated-frame.test.mjs
// regenerates every vector with this function and compares byte for byte.
//
// The template has no value but the file paths, their SRI digests and the component key, each
// checked against its grammar first, so none needs escaping. Line breaks are `\n`, and the
// document ends with one. The import map's text is RFC 8785 canonical JSON.

import { createHash } from 'node:crypto'
import { jcs } from './module-packages.mjs'

const SLUG = /^[a-z][a-z0-9-]{1,61}[a-z0-9]$/
const MODULE_ID = /^[a-z][a-z0-9-]{1,62}$/
const UI_SHA256 = /^[0-9a-f]{64}$/
// The component key grammar (spec p2/09), at most 100 characters.
const KEY = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/
// `assets/` and one or more `/`-separated segments of spec p4/01 C6's grammar, never `.` or `..`,
// ending in `.js` (Annex A).
const SEGMENT = /^[A-Za-z0-9._-]+$/
const SRI = /^sha256-[A-Za-z0-9+/]{43}=$/

/** True when `path` is an asset path Annex A admits. */
export function isAssetPath(path) {
  if (typeof path !== 'string' || !path.startsWith('assets/') || !path.endsWith('.js')) return false
  const segments = path.slice('assets/'.length).split('/')
  return segments.length > 0 && segments.every((s) => SEGMENT.test(s) && s !== '.' && s !== '..')
}

const byteOrder = (a, b) => Buffer.compare(Buffer.from(a, 'utf8'), Buffer.from(b, 'utf8'))

/** The base path of an install's files on the isolated host: `/{slug}/module-ui/{moduleId}/{uiSha256}/`. */
export function filesBase({ slug, moduleId, uiSha256 }) {
  if (!SLUG.test(slug)) throw new Error(`slug ${JSON.stringify(slug)} is off its grammar`)
  if (!MODULE_ID.test(moduleId)) throw new Error(`moduleId ${JSON.stringify(moduleId)} is off its grammar`)
  if (!UI_SHA256.test(uiSha256)) throw new Error(`uiSha256 ${JSON.stringify(uiSha256)} is off its grammar`)
  return `/${slug}/module-ui/${moduleId}/${uiSha256}/`
}

/**
 * The frame document of component `key` of the stored UI manifest `manifest` (a parsed
 * `ui-bundle-manifest.v1`), for the install of `moduleId` with UI digest `uiSha256` in tenant
 * `slug`. Returns the document text, the import map's text, the `Kn-Script-Hashes` value, the
 * frame's path on the isolated host and the document's strong ETag. Throws on any value off its
 * grammar.
 */
export function frameDocument({ slug, moduleId, uiSha256, key, manifest }) {
  const base = filesBase({ slug, moduleId, uiSha256 })
  if (typeof key !== 'string' || key.length > 100 || !KEY.test(key) || !key.startsWith(`${moduleId}.`)) {
    throw new Error(`key ${JSON.stringify(key)} is off its grammar or outside ${moduleId}.`)
  }
  const expose = manifest?.exposes?.[key]
  if (!expose || expose.kind !== 'block') throw new Error(`${key} is not a block expose`)
  const files = manifest.files ?? {}
  const paths = Object.keys(files).sort(byteOrder)
  const integrity = {}
  for (const path of paths) {
    if (!isAssetPath(path)) throw new Error(`file ${JSON.stringify(path)} is off the asset grammar`)
    if (!SRI.test(files[path])) throw new Error(`file ${path}'s digest is not an SRI sha256`)
    integrity[`${base}${path}`] = files[path]
  }
  const entry = expose.file
  if (!Object.hasOwn(files, entry)) throw new Error(`${key}'s file ${JSON.stringify(entry)} is not in files`)
  const importMap = jcs({ integrity })
  const scriptHashes = `'sha256-${createHash('sha256').update(importMap, 'utf8').digest('base64')}'`
  const document = [
    '<!doctype html>',
    '<html lang="en">',
    '<head>',
    '<meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width, initial-scale=1">',
    '<meta name="color-scheme" content="light dark">',
    `<meta name="kn-module-component" content="${key}">`,
    `<script type="importmap">${importMap}</script>`,
    `<script type="module" src="${base}${entry}" integrity="${files[entry]}"></script>`,
    '</head>',
    '<body><div id="kn-module-root"></div></body>',
    '</html>',
    '',
  ].join('\n')
  const etag = `"${createHash('sha256').update(document, 'utf8').digest('hex')}"`
  return { path: `${base}frames/${encodeURIComponent(key)}.html`, document, importMap, scriptHashes, etag }
}
