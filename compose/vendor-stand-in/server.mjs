// The vendor stand-in (kn-dev spec p10/16 R36): an HTTPS server for the connector cases, so no
// test reaches a real vendor. TEST ONLY. Node 24, no dependency. It listens for the vendor's API
// on 443 (the committed leaf for the host `vendor.stand-in.test`) and for the tests' admin API on
// 8080 (plain HTTP, never published by the gate stacks).
//
// Vendor API
//   POST /accept                  answers `{reference, status: "accepted"}`; the body may carry
//                                 `callback` (below). Query: `failTimes=n` (the first n calls
//                                 under `failKey`, default the Idempotency-Key or "default",
//                                 answer `failStatus`, default 503, with `Retry-After` from
//                                 `retryAfter` when given), `delayMs` (the answer waits).
//   POST /echo-idempotent         needs `Idempotency-Key`: the same key with the same body gets
//                                 the first answer and counts one effect, another body is 409.
//   GET  /status/{ref}            `{reference, status}`: `accepted`, then `completed` once the
//                                 callback is due (or the admin sets it); 404 for an unknown one.
//   POST /oauth/token             client credentials (basic or post auth), `expires_in` from the
//                                 query (default 3600), `tokenType` from the query (default
//                                 Bearer); `invalid_client` 401 for another id or secret; counts.
//   GET  /whoami                  `{token: n}` for a minted bearer token, else 401.
//   ANY  /rate-limited            429 with `Retry-After` from the query `retryAfter` (default 2).
// Signed callback: `callback: {url, afterMs?, scheme, key, signatureHeader?, timestampHeader?,
// encoding?, signedPayload?, wrongKey?, eventId?, status?, body?}`. After `afterMs` the stand-in
// POSTs `{eventId, reference, status, ...body}` to `url`, signed as the connector's scheme
// (kn-core `core-vault` `connectors.inbound`): `standard-webhooks` (`webhook-id`,
// `webhook-timestamp`, `webhook-signature: v1,<base64>`, key `whsec_<base64>`), `hmac-sha256-header`
// (`encoding` hex or base64, `signedPayload` body or timestamp.body) or `shared-secret-header`.
// `wrongKey: true` signs with a key that is not the connector's.
//
// Admin API (http, 8080): GET /_admin/health; GET /_admin/state (counters, the calls seen: no
// header value, no secret); POST /_admin/reset; POST /_admin/status/{ref} `{status}`;
// POST /_admin/credentials `{clientId, clientSecret}`.
import { createHash, createHmac, randomBytes } from 'node:crypto'
import { readFileSync } from 'node:fs'
import { createServer as createHttp } from 'node:http'
import { createServer as createHttps } from 'node:https'

export const HOST = 'vendor.stand-in.test'

export function sign({ scheme, key, body, signatureHeader, timestampHeader, encoding, signedPayload, wrongKey }) {
  const stamp = String(Math.floor(Date.now() / 1000))
  const used = wrongKey ? `wrong-${key}` : key
  const headers = { 'content-type': 'application/json' }
  if (scheme === 'standard-webhooks') {
    const id = `msg_${randomBytes(6).toString('hex')}`
    const raw = used.startsWith('whsec_') ? used.slice(6) : used
    const tag = createHmac('sha256', Buffer.from(raw, 'base64')).update(`${id}.${stamp}.${body}`).digest('base64')
    headers['webhook-id'] = id
    headers['webhook-timestamp'] = stamp
    headers['webhook-signature'] = `v1,${tag}`
  } else if (scheme === 'hmac-sha256-header') {
    const payload = signedPayload === 'timestamp.body' ? `${stamp}.${body}` : body
    headers[signatureHeader ?? 'x-signature'] = createHmac('sha256', used)
      .update(payload)
      .digest(encoding === 'base64' ? 'base64' : 'hex')
    if (signedPayload === 'timestamp.body') headers[timestampHeader ?? 'x-timestamp'] = stamp
  } else if (scheme === 'shared-secret-header') {
    headers[signatureHeader ?? 'x-signature'] = used
  } else {
    throw new Error(`no scheme ${scheme}`)
  }
  return headers
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms))
const digest = (text) => createHash('sha256').update(text).digest('hex')

export function createStandIn({ clientId = 'stand-in-client', clientSecret = 'stand-in-secret' } = {}) {
  const state = {
    credentials: { clientId, clientSecret },
    accepts: 0,
    tokens: 0,
    minted: new Map(), // access token -> n
    effects: new Map(), // idempotency key -> {hash, answer, count}
    refs: new Map(), // reference -> {status}
    fails: new Map(), // failKey -> calls seen
    callbacks: [], // {reference, status, delivered: bool|status}
    calls: [], // {method, path, status, idempotencyKey?}
    timers: new Set(),
  }
  const reset = () => {
    for (const timer of state.timers) clearTimeout(timer)
    state.timers.clear()
    state.accepts = 0
    state.tokens = 0
    state.minted.clear()
    state.effects.clear()
    state.refs.clear()
    state.fails.clear()
    state.callbacks.length = 0
    state.calls.length = 0
  }

  const send = (res, status, body, extra = {}) => {
    res.writeHead(status, { 'content-type': 'application/json', ...extra })
    res.end(JSON.stringify(body ?? {}))
  }
  const readBody = (req) =>
    new Promise((resolve) => {
      const chunks = []
      req.on('data', (c) => chunks.push(c))
      req.on('end', () => resolve(Buffer.concat(chunks).toString('utf8')))
    })

  const deliver = async (record, callback, reference) => {
    const body = JSON.stringify({
      eventId: callback.eventId ?? `evt_${randomBytes(6).toString('hex')}`,
      reference,
      status: callback.status ?? 'completed',
      ...(callback.body ?? {}),
    })
    const headers = sign({ ...callback, body })
    try {
      const answer = await fetch(callback.url, { method: 'POST', headers, body })
      record.delivered = answer.status
    } catch {
      record.delivered = 'failed'
    }
    const entry = state.refs.get(reference)
    if (entry) entry.status = callback.status ?? 'completed'
  }
  const schedule = (reference, callback) => {
    const record = { reference, status: callback.status ?? 'completed', delivered: null }
    state.callbacks.push(record)
    const timer = setTimeout(() => {
      state.timers.delete(timer)
      void deliver(record, callback, reference)
    }, Number(callback.afterMs ?? 0))
    state.timers.add(timer)
  }

  const vendor = async (req, res) => {
    const url = new URL(req.url, `https://${HOST}`)
    const path = url.pathname
    const key = req.headers['idempotency-key']
    const log = (status) => state.calls.push({ method: req.method, path, status, ...(key ? { idempotencyKey: key } : {}) })
    const answer = (status, body, extra) => {
      log(status)
      send(res, status, body, extra)
    }
    const text = req.method === 'GET' ? '' : await readBody(req)
    const delay = Number(url.searchParams.get('delayMs') ?? 0)
    if (delay > 0) await sleep(delay)

    if (req.method === 'POST' && path === '/oauth/token') {
      const form = new URLSearchParams(text)
      let id = form.get('client_id')
      let secret = form.get('client_secret')
      const basic = req.headers.authorization?.match(/^Basic (.+)$/i)
      if (basic) {
        const [user, ...rest] = Buffer.from(basic[1], 'base64').toString('utf8').split(':')
        id = decodeURIComponent(user)
        secret = decodeURIComponent(rest.join(':'))
      }
      if (form.get('grant_type') !== 'client_credentials') return answer(400, { error: 'unsupported_grant_type' })
      if (id !== state.credentials.clientId || secret !== state.credentials.clientSecret) {
        return answer(401, { error: 'invalid_client' }, { 'cache-control': 'no-store' })
      }
      state.tokens += 1
      const token = `tok-${state.tokens}-${randomBytes(8).toString('hex')}`
      state.minted.set(token, state.tokens)
      return answer(
        200,
        {
          access_token: token,
          token_type: url.searchParams.get('tokenType') ?? 'Bearer',
          expires_in: Number(url.searchParams.get('expires_in') ?? 3600),
        },
        { 'cache-control': 'no-store' },
      )
    }
    if (req.method === 'GET' && path === '/whoami') {
      const bearer = req.headers.authorization?.match(/^Bearer (.+)$/i)?.[1]
      return bearer && state.minted.has(bearer) ? answer(200, { token: state.minted.get(bearer) }) : answer(401, { error: 'invalid_token' })
    }
    if (path === '/rate-limited') {
      return answer(429, { error: 'rate_limited' }, { 'retry-after': url.searchParams.get('retryAfter') ?? '2' })
    }
    if (req.method === 'POST' && path === '/accept') {
      const failTimes = Number(url.searchParams.get('failTimes') ?? 0)
      if (failTimes > 0) {
        const failKey = url.searchParams.get('failKey') ?? key ?? 'default'
        const seen = state.fails.get(failKey) ?? 0
        state.fails.set(failKey, seen + 1)
        if (seen < failTimes) {
          const retry = url.searchParams.get('retryAfter')
          return answer(Number(url.searchParams.get('failStatus') ?? 503), { error: 'unavailable' }, retry ? { 'retry-after': retry } : {})
        }
      }
      let input
      try {
        input = text ? JSON.parse(text) : {}
      } catch {
        return answer(400, { error: 'invalid_json' })
      }
      state.accepts += 1
      const reference = `ref-${state.accepts}-${randomBytes(4).toString('hex')}`
      state.refs.set(reference, { status: 'accepted' })
      if (input.callback?.url) schedule(reference, input.callback)
      return answer(200, { reference, status: 'accepted' })
    }
    if (req.method === 'POST' && path === '/echo-idempotent') {
      if (!key) return answer(400, { error: 'idempotency_key_required' })
      const hash = digest(text)
      const seen = state.effects.get(key)
      if (seen) {
        return seen.hash === hash ? answer(200, seen.answer) : answer(409, { error: 'idempotency_key_reused' })
      }
      const made = { hash, count: 1, answer: { reference: `echo-${state.effects.size + 1}`, received: text ? JSON.parse(text) : null } }
      state.effects.set(key, made)
      return answer(200, made.answer)
    }
    const status = path.match(/^\/status\/([A-Za-z0-9_-]+)$/)
    if (req.method === 'GET' && status) {
      const entry = state.refs.get(status[1])
      return entry ? answer(200, { reference: status[1], status: entry.status }) : answer(404, { error: 'unknown_reference' })
    }
    return answer(404, { error: 'not_found' })
  }

  const admin = async (req, res) => {
    const path = new URL(req.url, 'http://admin').pathname
    if (path === '/_admin/health') return send(res, 200, { status: 'ok' })
    if (req.method === 'GET' && path === '/_admin/state') {
      return send(res, 200, {
        accepts: state.accepts,
        tokensMinted: state.tokens,
        effects: Object.fromEntries([...state.effects].map(([k, v]) => [k, v.count])),
        references: Object.fromEntries(state.refs),
        callbacks: state.callbacks,
        calls: state.calls,
      })
    }
    if (req.method === 'POST' && path === '/_admin/reset') {
      reset()
      return send(res, 200, {})
    }
    const text = await readBody(req)
    const status = path.match(/^\/_admin\/status\/([A-Za-z0-9_-]+)$/)
    if (req.method === 'POST' && status) {
      const entry = state.refs.get(status[1])
      if (!entry) return send(res, 404, {})
      entry.status = JSON.parse(text).status
      return send(res, 200, {})
    }
    if (req.method === 'POST' && path === '/_admin/credentials') {
      const given = JSON.parse(text)
      state.credentials = { clientId: given.clientId, clientSecret: given.clientSecret }
      return send(res, 200, {})
    }
    return send(res, 404, {})
  }

  return { vendor, admin, state, reset }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const certs = process.env.CERTS_DIR ?? new URL('./certs/', import.meta.url).pathname
  const standIn = createStandIn({
    clientId: process.env.VENDOR_CLIENT_ID ?? 'stand-in-client',
    clientSecret: process.env.VENDOR_CLIENT_SECRET ?? 'stand-in-secret',
  })
  createHttps(
    {
      cert: readFileSync(`${certs}/vendor-stand-in.test-only.pem`),
      key: readFileSync(`${certs}/vendor-stand-in-key.test-only.pem`),
    },
    standIn.vendor,
  ).listen(Number(process.env.PORT ?? 443))
  createHttp(standIn.admin).listen(Number(process.env.ADMIN_PORT ?? 8080))
}
