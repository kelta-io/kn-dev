// kn-dev spec p4/14 Annex B: helpers for schemas/ui/ui-bridge-vectors.json. A vector writes an
// `ArrayBuffer` as `{"$arrayBuffer": "<base64>"}`, since an ArrayBuffer is not JSON; `hydrate`
// returns a copy of a vector's message with each such object replaced by the ArrayBuffer of its bytes.

export const VECTORS_FILE = 'schemas/ui/ui-bridge-vectors.json'

export function hydrate(value) {
  if (Array.isArray(value)) return value.map(hydrate)
  if (value !== null && typeof value === 'object') {
    const keys = Object.keys(value)
    if (keys.length === 1 && keys[0] === '$arrayBuffer' && typeof value.$arrayBuffer === 'string') {
      const bytes = Buffer.from(value.$arrayBuffer, 'base64')
      return bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength)
    }
    return Object.fromEntries(keys.map((k) => [k, hydrate(value[k])]))
  }
  return value
}
