// The KMS stand-in (kn-dev spec p10/18 R13, §6): an in-memory implementation of the adapter
// protocol (kn-protocol/openapi/external/kms-adapter.v1.yaml) for tests. Each KEK is a random
// 32-byte key made on first use; a wrap is AES-256-GCM with the context as additional
// authenticated data, so an unwrap under another context fails with 422, as a real KMS's
// encryption context does. Nothing persists. Control routes (never part of the protocol):
//   POST /_control/down            every protocol call answers 503
//   POST /_control/up              calls answer again
//   POST /_control/deny/{kekRef}   calls naming the KEK answer 403 (access revoked)
//   POST /_control/allow/{kekRef}  the KEK answers again
//   POST /_control/rotate/{kekRef} a new version of the KEK: wraps made before still unwrap,
//                                  new wraps use the newest version (`rewrap` moves old to new)
//   GET  /_control/calls           the protocol calls seen, newest last (path, kekRef, status)
// Every protocol call needs `Authorization: Bearer $KMS_TOKEN`.
import { createCipheriv, createDecipheriv, randomBytes } from 'node:crypto'
import { createServer } from 'node:http'

export function createStandIn({ token = 'stand-in-token' } = {}) {
  const keks = new Map() // kekRef -> [key versions]
  const denied = new Set()
  const calls = []
  let down = false

  const versions = (ref) => {
    if (!keks.has(ref)) keks.set(ref, [randomBytes(32)])
    return keks.get(ref)
  }
  const aad = (context) =>
    Buffer.from(JSON.stringify(Object.keys(context).sort().map((k) => [k, context[k]])))
  // wrapped = version(1) || nonce(12) || ciphertext(32) || tag(16)
  const wrap = (ref, plaintext, context) => {
    const all = versions(ref)
    const version = all.length - 1
    const nonce = randomBytes(12)
    const cipher = createCipheriv('aes-256-gcm', all[version], nonce)
    cipher.setAAD(aad(context))
    const body = Buffer.concat([cipher.update(plaintext), cipher.final()])
    return Buffer.concat([Buffer.from([version]), nonce, body, cipher.getAuthTag()])
  }
  const unwrap = (ref, wrapped, context) => {
    const all = versions(ref)
    const version = wrapped[0]
    if (wrapped.length !== 1 + 12 + 32 + 16 || version >= all.length) return null
    const decipher = createDecipheriv('aes-256-gcm', all[version], wrapped.subarray(1, 13))
    decipher.setAAD(aad(context))
    decipher.setAuthTag(wrapped.subarray(45))
    try {
      return Buffer.concat([decipher.update(wrapped.subarray(13, 45)), decipher.final()])
    } catch {
      return null
    }
  }

  const send = (res, status, body) => {
    res.writeHead(status, { 'content-type': 'application/json' })
    res.end(JSON.stringify(body ?? {}))
  }
  const fail = (res, status, code) => send(res, status, { error: { code, message: code } })
  const record = (path, kekRef, status) => calls.push({ path, kekRef, status })
  const context = (c) =>
    c && typeof c === 'object' && !Array.isArray(c) && Object.values(c).every((v) => typeof v === 'string')
      ? c
      : null

  async function readJson(req) {
    const chunks = []
    for await (const chunk of req) chunks.push(chunk)
    try {
      return JSON.parse(Buffer.concat(chunks).toString() || '{}')
    } catch {
      return null
    }
  }

  const server = createServer(async (req, res) => {
    const url = new URL(req.url, 'http://stand-in')
    const path = url.pathname
    if (path.startsWith('/_control/')) {
      const [, , action, ...rest] = path.split('/')
      const ref = decodeURIComponent(rest.join('/'))
      if (req.method === 'GET' && action === 'calls') return send(res, 200, calls)
      if (action === 'down') down = true
      else if (action === 'up') down = false
      else if (action === 'deny') denied.add(ref)
      else if (action === 'allow') denied.delete(ref)
      else if (action === 'rotate') versions(ref).push(randomBytes(32))
      else return fail(res, 404, 'unknown-control')
      return send(res, 200, {})
    }
    if (down) {
      record(path, null, 503)
      return fail(res, 503, 'down')
    }
    if (req.headers.authorization !== `Bearer ${token}`) {
      record(path, null, 401)
      return fail(res, 401, 'unauthorized')
    }
    const check = path.match(/^\/v1\/keys\/(.+)$/)
    if (req.method === 'GET' && check) {
      const ref = decodeURIComponent(check[1])
      const status = denied.has(ref) ? 403 : 200
      record(path, ref, status)
      return status === 403 ? fail(res, 403, 'denied') : send(res, 200, { usable: true })
    }
    if (req.method !== 'POST') return fail(res, 405, 'method')
    const body = await readJson(req)
    if (!body) return fail(res, 422, 'invalid')
    const answer = (ref, make) => {
      if (typeof ref !== 'string' || !ref) return fail(res, 422, 'invalid')
      if (denied.has(ref)) {
        record(path, ref, 403)
        return fail(res, 403, 'denied')
      }
      const result = make()
      if (result === null) {
        record(path, ref, 422)
        return fail(res, 422, 'invalid')
      }
      record(path, ref, 200)
      return send(res, 200, result)
    }
    const ctx = context(body.context)
    if (!ctx) return fail(res, 422, 'invalid')
    if (path === '/v1/generate') {
      return answer(body.kekRef, () => {
        const plaintext = randomBytes(32)
        return { plaintext: plaintext.toString('base64'), wrapped: wrap(body.kekRef, plaintext, ctx).toString('base64') }
      })
    }
    if (path === '/v1/unwrap') {
      return answer(body.kekRef, () => {
        const plain = unwrap(body.kekRef, Buffer.from(String(body.wrapped), 'base64'), ctx)
        return plain && { plaintext: plain.toString('base64') }
      })
    }
    if (path === '/v1/rewrap') {
      if (denied.has(body.oldKekRef)) {
        record(path, body.oldKekRef, 403)
        return fail(res, 403, 'denied')
      }
      return answer(body.newKekRef, () => {
        const plain = unwrap(body.oldKekRef, Buffer.from(String(body.wrapped), 'base64'), ctx)
        return plain && { wrapped: wrap(body.newKekRef, plain, ctx).toString('base64') }
      })
    }
    return fail(res, 404, 'unknown')
  })
  return server
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const port = Number(process.env.PORT ?? 8200)
  createStandIn({ token: process.env.KMS_TOKEN ?? 'stand-in-token' }).listen(port, () =>
    console.log(`kms stand-in on ${port}`),
  )
}
