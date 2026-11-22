// Kn-dev spec p2/36: the reference functions behind schemas/config/36-bundle-vectors.json (the
// bundle digest, the seed id and the uncompressed ustar a pack writes). kn-core, kn-sdk-web and
// `kn` implement the same rules; these only fix them.
import { createHash } from 'node:crypto'

export const SEED_NAMESPACE = 'f8264738-a946-42b9-87f1-c5c6fdb2c4e4'
export const BUNDLE_DOMAIN = 'kn-config-bundle\0v1\0'

export const canonical = (value) => {
  if (Array.isArray(value)) return `[${value.map(canonical).join(',')}]`
  if (value !== null && typeof value === 'object') {
    return `{${Object.keys(value).sort().map((k) => `${JSON.stringify(k)}:${canonical(value[k])}`).join(',')}}`
  }
  return JSON.stringify(value)
}

const byKey = (a, b) => (a.collection === b.collection ? (a.key < b.key ? -1 : a.key > b.key ? 1 : 0) : a.collection < b.collection ? -1 : 1)

/** SHA-256 of the domain and the canonical `{manifest, seed}`, seed sorted by collection, then key. */
export function bundleDigest(manifest, seed = []) {
  const sorted = [...seed].sort(byKey)
  return createHash('sha256').update(Buffer.from(BUNDLE_DOMAIN, 'latin1')).update(canonical({ manifest, seed: sorted })).digest('hex')
}

/** RFC 9562 UUIDv5 of the namespace and `<bundle>\0<collection>\0<key>`. */
export function seedId(bundle, collection, key) {
  const ns = Buffer.from(SEED_NAMESPACE.replaceAll('-', ''), 'hex')
  const hash = createHash('sha1').update(ns).update(Buffer.from(`${bundle}\0${collection}\0${key}`, 'utf8')).digest()
  const bytes = hash.subarray(0, 16)
  bytes[6] = (bytes[6] & 0x0f) | 0x50
  bytes[8] = (bytes[8] & 0x3f) | 0x80
  const hex = bytes.toString('hex')
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
}

function octal(value, width) {
  return `${value.toString(8).padStart(width - 1, '0')}\0`
}

/** The ustar name and prefix of `bytes`, or null when no split at a `/` fits. */
function split(bytes) {
  if (bytes.length <= 100) return { name: bytes, prefix: Buffer.alloc(0) }
  const cut = bytes.lastIndexOf(0x2f, 155)
  if (cut <= 0 || bytes.length - cut - 1 > 100) return null
  return { name: bytes.subarray(cut + 1), prefix: bytes.subarray(0, cut) }
}

/** The pax `path` record of `path`: `<length> path=<path>\n`, the length counting itself. */
export function paxPath(path) {
  const base = Buffer.byteLength(` path=${path}\n`, 'utf8')
  let length = base + 1
  while (String(length).length + base !== length) length += 1
  return Buffer.from(`${length} path=${path}\n`, 'utf8')
}

function header(path, size, type = '0') {
  const block = Buffer.alloc(512)
  const bytes = Buffer.from(path, 'utf8')
  const { name, prefix } = split(bytes) ?? { name: bytes.subarray(0, 100), prefix: Buffer.alloc(0) }
  name.copy(block, 0)
  block.write(octal(0o644, 8), 100, 'ascii')
  block.write(octal(0, 8), 108, 'ascii')
  block.write(octal(0, 8), 116, 'ascii')
  block.write(octal(size, 12), 124, 'ascii')
  block.write(octal(0, 12), 136, 'ascii')
  block.write('        ', 148, 'ascii')
  block.write(type, 156, 'ascii')
  block.write('ustar\0', 257, 'ascii')
  block.write('00', 263, 'ascii')
  block.write(octal(0, 8), 329, 'ascii')
  block.write(octal(0, 8), 337, 'ascii')
  prefix.copy(block, 345)
  let sum = 0
  for (const b of block) sum += b
  block.write(`${sum.toString(8).padStart(6, '0')}\0 `, 148, 'ascii')
  return block
}

/** The ustar a pack writes before gzip: regular files only, sorted by path bytes, two zero blocks; a
 * path longer than ustar holds gets a pax `path` record before its entry. */
export function tar(files) {
  const sorted = [...files].sort((a, b) => Buffer.compare(Buffer.from(a.path, 'utf8'), Buffer.from(b.path, 'utf8')))
  const parts = []
  for (const file of sorted) {
    const content = Buffer.from(file.content, 'utf8')
    if (split(Buffer.from(file.path, 'utf8')) === null) {
      // A path no ustar name and prefix can hold: a pax extended header (type `x`, name
      // `PaxHeader`) carries it, and the entry's own name is its first 100 bytes.
      const record = paxPath(file.path)
      parts.push(header('PaxHeader', record.length, 'x'), record, Buffer.alloc((512 - (record.length % 512)) % 512))
    }
    parts.push(header(file.path, content.length), content, Buffer.alloc((512 - (content.length % 512)) % 512))
  }
  parts.push(Buffer.alloc(1024))
  return Buffer.concat(parts)
}

/** `bundle.json` as a pack writes it: canonical pretty JSON and a final newline. */
export function manifestFile(manifest) {
  return `${JSON.stringify(JSON.parse(canonical(manifest)), null, 2)}\n`
}
