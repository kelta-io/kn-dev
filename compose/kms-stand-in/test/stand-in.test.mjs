import assert from 'node:assert/strict'
import { after, before, test } from 'node:test'
import { createStandIn } from '../server.mjs'

let server, base
before(async () => {
  server = createStandIn({ token: 't' }).listen(0)
  await new Promise((r) => server.once('listening', r))
  base = `http://127.0.0.1:${server.address().port}`
})
after(() => server.close())

const call = (path, body, token = 't', method = 'POST') =>
  fetch(base + path, {
    method,
    headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
    body: method === 'GET' ? undefined : JSON.stringify(body),
  })
const ctx = { owner: 'o', purpose: 'field', dek: 'd' }

test('generate, unwrap, and the context binding', async () => {
  const made = await (await call('/v1/generate', { kekRef: 'k', context: ctx })).json()
  assert.equal(Buffer.from(made.plaintext, 'base64').length, 32)
  const back = await (await call('/v1/unwrap', { kekRef: 'k', wrapped: made.wrapped, context: ctx })).json()
  assert.equal(back.plaintext, made.plaintext)
  const other = await call('/v1/unwrap', { kekRef: 'k', wrapped: made.wrapped, context: { ...ctx, dek: 'x' } })
  assert.equal(other.status, 422)
})

test('the bearer token is required', async () => {
  assert.equal((await call('/v1/generate', { kekRef: 'k', context: ctx }, 'bad')).status, 401)
})

test('rewrap moves a wrap to a new KEK and a rotated version keeps old wraps readable', async () => {
  const made = await (await call('/v1/generate', { kekRef: 'a', context: ctx })).json()
  await fetch(`${base}/_control/rotate/a`, { method: 'POST' })
  const old = await call('/v1/unwrap', { kekRef: 'a', wrapped: made.wrapped, context: ctx })
  assert.equal(old.status, 200)
  const moved = await (await call('/v1/rewrap', { oldKekRef: 'a', newKekRef: 'b', wrapped: made.wrapped, context: ctx })).json()
  const back = await (await call('/v1/unwrap', { kekRef: 'b', wrapped: moved.wrapped, context: ctx })).json()
  assert.equal(back.plaintext, made.plaintext)
})

test('down, deny and allow', async () => {
  const made = await (await call('/v1/generate', { kekRef: 'd', context: ctx })).json()
  await fetch(`${base}/_control/deny/d`, { method: 'POST' })
  assert.equal((await call('/v1/unwrap', { kekRef: 'd', wrapped: made.wrapped, context: ctx })).status, 403)
  assert.equal((await call('/v1/keys/d', null, 't', 'GET')).status, 403)
  await fetch(`${base}/_control/allow/d`, { method: 'POST' })
  assert.equal((await call('/v1/keys/d', null, 't', 'GET')).status, 200)
  await fetch(`${base}/_control/down`, { method: 'POST' })
  assert.equal((await call('/v1/unwrap', { kekRef: 'd', wrapped: made.wrapped, context: ctx })).status, 503)
  await fetch(`${base}/_control/up`, { method: 'POST' })
  assert.equal((await call('/v1/unwrap', { kekRef: 'd', wrapped: made.wrapped, context: ctx })).status, 200)
})
