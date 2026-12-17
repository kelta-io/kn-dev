import assert from 'node:assert/strict'
import { createHmac } from 'node:crypto'
import { createServer } from 'node:http'
import { after, before, test } from 'node:test'
import { createStandIn, sign } from '../server.mjs'

let standIn, vendor, admin, base, adminBase
const listen = (handler) =>
  new Promise((resolve) => {
    const server = createServer(handler).listen(0, '127.0.0.1', () => resolve(server))
  })

before(async () => {
  standIn = createStandIn({ clientId: 'id', clientSecret: 's3cret' })
  vendor = await listen(standIn.vendor)
  admin = await listen(standIn.admin)
  base = `http://127.0.0.1:${vendor.address().port}`
  adminBase = `http://127.0.0.1:${admin.address().port}`
})
after(() => {
  standIn.reset()
  vendor.close()
  admin.close()
})

const post = (path, body, headers = {}) =>
  fetch(base + path, { method: 'POST', headers: { 'content-type': 'application/json', ...headers }, body: JSON.stringify(body) })

test('accept answers a reference and status reads it', async () => {
  const made = await (await post('/accept', { x: 1 })).json()
  assert.equal(made.status, 'accepted')
  const read = await (await fetch(`${base}/status/${made.reference}`)).json()
  assert.equal(read.reference, made.reference)
  assert.equal((await fetch(`${base}/status/nope`)).status, 404)
})

test('failTimes fails the first n calls, with Retry-After', async () => {
  const first = await post('/accept?failTimes=2&retryAfter=3&failKey=k1', {})
  assert.equal(first.status, 503)
  assert.equal(first.headers.get('retry-after'), '3')
  assert.equal((await post('/accept?failTimes=2&failKey=k1', {})).status, 503)
  assert.equal((await post('/accept?failTimes=2&failKey=k1', {})).status, 200)
})

test('echo-idempotent: same key and body, one effect; another body is 409', async () => {
  standIn.reset()
  const one = await (await post('/echo-idempotent', { a: 1 }, { 'idempotency-key': 'k' })).json()
  const two = await (await post('/echo-idempotent', { a: 1 }, { 'idempotency-key': 'k' })).json()
  assert.deepEqual(one, two)
  assert.equal((await post('/echo-idempotent', { a: 2 }, { 'idempotency-key': 'k' })).status, 409)
  assert.equal((await post('/echo-idempotent', { a: 1 })).status, 400)
  const state = await (await fetch(`${adminBase}/_admin/state`)).json()
  assert.equal(state.effects.k, 1)
})

test('the token endpoint: basic and post auth, expires_in, a counter, invalid_client', async () => {
  standIn.reset()
  const basic = await fetch(`${base}/oauth/token?expires_in=120`, {
    method: 'POST',
    headers: { authorization: `Basic ${Buffer.from('id:s3cret').toString('base64')}`, 'content-type': 'application/x-www-form-urlencoded' },
    body: 'grant_type=client_credentials',
  })
  const token = await basic.json()
  assert.equal(token.token_type, 'Bearer')
  assert.equal(token.expires_in, 120)
  assert.equal(basic.headers.get('cache-control'), 'no-store')
  const form = await fetch(`${base}/oauth/token`, {
    method: 'POST',
    headers: { 'content-type': 'application/x-www-form-urlencoded' },
    body: 'grant_type=client_credentials&client_id=id&client_secret=s3cret',
  })
  assert.equal(form.status, 200)
  const bad = await fetch(`${base}/oauth/token`, {
    method: 'POST',
    headers: { 'content-type': 'application/x-www-form-urlencoded' },
    body: 'grant_type=client_credentials&client_id=id&client_secret=no',
  })
  assert.equal(bad.status, 401)
  assert.equal((await bad.json()).error, 'invalid_client')
  const state = await (await fetch(`${adminBase}/_admin/state`)).json()
  assert.equal(state.tokensMinted, 2)
  const who = await fetch(`${base}/whoami`, { headers: { authorization: `Bearer ${token.access_token}` } })
  assert.deepEqual(await who.json(), { token: 1 })
})

test('rate-limited answers 429 with Retry-After', async () => {
  const answer = await fetch(`${base}/rate-limited?retryAfter=7`)
  assert.equal(answer.status, 429)
  assert.equal(answer.headers.get('retry-after'), '7')
})

test('sign: each scheme, and a wrong key', () => {
  const body = '{"a":1}'
  const key = `whsec_${Buffer.from('k').toString('base64')}`
  const sw = sign({ scheme: 'standard-webhooks', key, body })
  const expected = createHmac('sha256', Buffer.from('k'))
    .update(`${sw['webhook-id']}.${sw['webhook-timestamp']}.${body}`)
    .digest('base64')
  assert.equal(sw['webhook-signature'], `v1,${expected}`)
  assert.notEqual(sign({ scheme: 'standard-webhooks', key, body, wrongKey: true })['webhook-signature'], sw['webhook-signature'])

  const hex = sign({ scheme: 'hmac-sha256-header', key: 'k', body, signatureHeader: 'x-sig' })
  assert.equal(hex['x-sig'], createHmac('sha256', 'k').update(body).digest('hex'))
  const stamped = sign({ scheme: 'hmac-sha256-header', key: 'k', body, signatureHeader: 'x-sig', timestampHeader: 'x-ts', signedPayload: 'timestamp.body', encoding: 'base64' })
  assert.equal(stamped['x-sig'], createHmac('sha256', 'k').update(`${stamped['x-ts']}.${body}`).digest('base64'))
  assert.equal(sign({ scheme: 'shared-secret-header', key: 'k', body, signatureHeader: 'x-s' })['x-s'], 'k')
  assert.equal(sign({ scheme: 'shared-secret-header', key: 'k', body, signatureHeader: 'x-s', wrongKey: true })['x-s'], 'wrong-k')
})

test('a callback is delivered signed, after callbackAfterMs, and settles the status', async () => {
  standIn.reset()
  const received = []
  const sink = await listen(async (req, res) => {
    const chunks = []
    for await (const chunk of req) chunks.push(chunk)
    received.push({ headers: req.headers, body: Buffer.concat(chunks).toString() })
    res.writeHead(202).end()
  })
  const url = `http://127.0.0.1:${sink.address().port}/hook`
  const made = await (
    await post('/accept', {
      callback: { url, afterMs: 20, scheme: 'hmac-sha256-header', key: 'k', signatureHeader: 'x-sig', eventId: 'e1' },
    })
  ).json()
  for (let i = 0; i < 50 && received.length === 0; i += 1) await new Promise((r) => setTimeout(r, 20))
  sink.close()
  assert.equal(received.length, 1)
  const event = JSON.parse(received[0].body)
  assert.equal(event.eventId, 'e1')
  assert.equal(event.reference, made.reference)
  assert.equal(received[0].headers['x-sig'], createHmac('sha256', 'k').update(received[0].body).digest('hex'))
  await new Promise((r) => setTimeout(r, 20))
  const read = await (await fetch(`${base}/status/${made.reference}`)).json()
  assert.equal(read.status, 'completed')
})

test('admin: reset and the credentials', async () => {
  await fetch(`${adminBase}/_admin/credentials`, { method: 'POST', body: JSON.stringify({ clientId: 'a', clientSecret: 'b' }) })
  const ok = await fetch(`${base}/oauth/token`, {
    method: 'POST',
    headers: { 'content-type': 'application/x-www-form-urlencoded' },
    body: 'grant_type=client_credentials&client_id=a&client_secret=b',
  })
  assert.equal(ok.status, 200)
  assert.equal((await fetch(`${adminBase}/_admin/health`)).status, 200)
})
