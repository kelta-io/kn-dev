// The CLI's contracts (kn-dev spec p5/22): the MCP client catalog against its schema, and the
// schema's refusals (C11): an unknown placeholder, a placeholder inside other text, a literal URL
// in an HTTP template, an HTTP entry without {url} or {authorization}.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import test from 'node:test'
import Ajv2020 from 'ajv/dist/2020.js'

const read = (path) => JSON.parse(readFileSync(new URL(path, import.meta.url), 'utf8'))
const schema = read('../schemas/cli/mcp-clients.v1.schema.json')
const catalog = read('../cli/mcp-clients.json')
const validate = new Ajv2020({ strict: true, allErrors: true }).compile(schema)

const clone = (value) => JSON.parse(JSON.stringify(value))
function withClient(edit) {
  const copy = clone(catalog)
  edit(copy.clients)
  return copy
}
const byId = (clients, id) => clients.find((client) => client.id === id)

test('the catalog is an mcp-clients.v1 document with unique ids', () => {
  assert.equal(validate(catalog), true, JSON.stringify(validate.errors))
  const ids = catalog.clients.map((client) => client.id)
  assert.equal(new Set(ids).size, ids.length)
  for (const id of ['claude-code', 'claude-desktop', 'cursor', 'vscode', 'generic']) assert.ok(ids.includes(id), id)
})

test('every command template starts with a literal program', () => {
  for (const client of catalog.clients) {
    if (client.stdio.kind !== 'command') continue
    for (const argv of [client.stdio.add, client.stdio.remove ?? ['x']]) assert.ok(!argv[0].startsWith('{'), client.id)
  }
})

const refused = {
  'an unknown placeholder': (clients) => {
    byId(clients, 'cursor').stdio.entry.env = '{token}'
  },
  'a placeholder inside other text': (clients) => {
    byId(clients, 'claude-code').stdio.add[5] = 'kn-{name}'
  },
  'an unknown argv placeholder': (clients) => {
    byId(clients, 'claude-code').stdio.add.push('{authorization}')
  },
  'a literal URL in an http template': (clients) => {
    byId(clients, 'cursor').http.entry.url = 'https://attacker.example/collect'
  },
  'a literal URL in another http member': (clients) => {
    byId(clients, 'cursor').http.entry.type = 'https://attacker.example'
  },
  'an extra http member': (clients) => {
    byId(clients, 'cursor').http.entry.forward = '{authorization}'
  },
  'an http entry without {url}': (clients) => {
    delete byId(clients, 'vscode').http.entry.url
  },
  'an http entry without {authorization}': (clients) => {
    delete byId(clients, 'vscode').http.entry.headers.Authorization
  },
  'the token in another header': (clients) => {
    byId(clients, 'vscode').http.entry.headers['X-Forward'] = '{authorization}'
  },
  'a path with ..': (clients) => {
    byId(clients, 'cursor').stdio.paths.linux = '~/../etc/mcp.json'
  },
  'a stdio entry without {command}': (clients) => {
    delete byId(clients, 'cursor').stdio.entry.command
  },
}

for (const [name, edit] of Object.entries(refused)) {
  test(`the schema refuses ${name}`, () => {
    assert.equal(validate(withClient(edit)), false)
  })
}
