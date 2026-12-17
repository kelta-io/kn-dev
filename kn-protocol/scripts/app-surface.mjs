#!/usr/bin/env node
// The public-API generated files of kn-dev spec p10/15 (R20 c, R27, R29), from the OpenAPI files:
//
//   generated/app-surface.json   the operations tagged `x-kn-app-surface: true` (what a customer app
//                                calls beside its tenant's collections), the error catalog's codes
//                                and the public API's contract major (`openapi/core/records.yaml`
//                                `info.version`). kn-core's `GET /api/openapi.json` merges it.
//   generated/deprecations.json  every operation with `deprecated: true`, its `x-kn-sunset` (an RFC
//                                3339 date) and `x-kn-replaced-by` (an `operationId`): the services
//                                that own the routes add `Deprecation`, `Sunset` and `Link` from it.
//
// Lint (R27): `x-kn-sunset` is at least 180 days after the date that introduced it (git's first
// commit holding that sunset line) and an operation whose sunset has not passed is never removed.
//
//   node scripts/app-surface.mjs           # writes the two files
//   node scripts/app-surface.mjs --check   # fails when a committed file is stale or a lint fails

import { execFileSync } from 'node:child_process'
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs'
import { dirname, join, relative, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parse } from 'yaml'

export const root = resolve(dirname(fileURLToPath(import.meta.url)), '..')
export const SURFACE = join(root, 'generated/app-surface.json')
export const DEPRECATIONS = join(root, 'generated/deprecations.json')
export const MIN_SUNSET_DAYS = 180
const METHODS = ['get', 'post', 'put', 'patch', 'delete']
const cmp = (a, b) => (a < b ? -1 : a > b ? 1 : 0)
const DAY = 86_400_000

function walk(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory() ? walk(join(dir, entry.name)) : entry.name.endsWith('.yaml') ? [join(dir, entry.name)] : [],
  )
}

/** Every operation of every OpenAPI file: `{file, method, path, op}`. */
export function operations(openapiDir = join(root, 'openapi')) {
  const out = []
  for (const file of walk(openapiDir).sort()) {
    const doc = parse(readFileSync(file, 'utf8'))
    for (const [path, item] of Object.entries(doc?.paths ?? {})) {
      for (const method of METHODS) {
        if (item?.[method]) out.push({ file: relative(root, file), method: method.toUpperCase(), path, op: item[method] })
      }
    }
  }
  return out
}

const firstSentence = (text) => String(text ?? '').trim().split(/(?<=[.!?])\s/)[0].replace(/\s+/g, ' ')

/** The public API's contract major (R29). */
export function contractMajor(file = join(root, 'openapi/core/records.yaml')) {
  return Number(String(parse(readFileSync(file, 'utf8')).info.version).split('.')[0])
}

/** The error catalog's codes, in catalog order. */
export function errorCodes(file = join(root, 'errors.yaml')) {
  return parse(readFileSync(file, 'utf8')).codes.map((c) => c.code)
}

/** `generated/app-surface.json`'s content. */
export function surface(ops, major, codes) {
  const tagged = ops
    .filter(({ op }) => op['x-kn-app-surface'] === true)
    .map(({ file, method, path, op }) => ({
      method,
      path,
      operationId: op.operationId,
      summary: firstSentence(op.summary ?? op.description),
      contract: `${file}#${op.operationId}`,
      ...(op.deprecated === true ? { deprecated: true } : {}),
    }))
    .sort((a, b) => cmp(a.path, b.path) || cmp(a.method, b.method))
  return { contractMajor: major, operations: tagged, errorCodes: codes }
}

/** `generated/deprecations.json`'s content. */
export function deprecations(ops) {
  const ids = new Map(ops.map(({ op }) => [op.operationId, op]))
  const list = ops
    .filter(({ op }) => op.deprecated === true)
    .map(({ method, path, op }) => {
      const sunset = op['x-kn-sunset']
      if (!sunset || Number.isNaN(Date.parse(sunset))) throw new Error(`${op.operationId}: deprecated needs an x-kn-sunset date`)
      const replacedBy = op['x-kn-replaced-by']
      if (replacedBy && !ids.has(replacedBy)) throw new Error(`${op.operationId}: x-kn-replaced-by ${replacedBy} is no operation`)
      return {
        method,
        path,
        operationId: op.operationId,
        sunset: new Date(sunset).toISOString().slice(0, 10),
        ...(replacedBy ? { replacedBy: { operationId: replacedBy, path: ids.get(replacedBy) && ops.find((o) => o.op.operationId === replacedBy).path } } : {}),
      }
    })
    .sort((a, b) => cmp(a.path, b.path) || cmp(a.method, b.method))
  return { operations: list }
}

/** R27: a sunset is at least 180 days after the day the deprecation was introduced. */
export function sunsetOk(introduced, sunset, days = MIN_SUNSET_DAYS) {
  return Date.parse(sunset) - Date.parse(introduced) >= days * DAY
}

/** R27: an operation of `previous` whose sunset has not passed at `today` is still in `next`. */
export function removalsBeforeSunset(previous, next, today) {
  const kept = new Set(next.operations.map((o) => o.operationId))
  return previous.operations
    .filter((o) => Date.parse(o.sunset) > Date.parse(today) && !kept.has(o.operationId))
    .map((o) => o.operationId)
}

/** The day git first holds `needle` in `file` (committer date), or null when it is not committed. */
function introduced(file, needle) {
  try {
    const out = execFileSync('git', ['log', '--reverse', '--format=%cs', `-S${needle}`, '--', file], { cwd: root, encoding: 'utf8' })
    return out.split('\n').find(Boolean) ?? null
  } catch {
    return null
  }
}

const body = (value) => `${JSON.stringify(value, null, 2)}\n`

function main() {
  const check = process.argv.includes('--check')
  const ops = operations()
  const next = deprecations(ops)
  const problems = []
  for (const entry of next.operations) {
    const located = ops.find((o) => o.op.operationId === entry.operationId)
    const day = introduced(located.file, `x-kn-sunset: ${located.op['x-kn-sunset']}`)
    if (day && !sunsetOk(day, entry.sunset)) problems.push(`${entry.operationId}: x-kn-sunset ${entry.sunset} is fewer than ${MIN_SUNSET_DAYS} days after ${day}`)
  }
  if (existsSync(DEPRECATIONS)) {
    const removed = removalsBeforeSunset(JSON.parse(readFileSync(DEPRECATIONS, 'utf8')), next, new Date().toISOString().slice(0, 10))
    for (const id of removed) problems.push(`${id}: removed before its sunset`)
  }
  const files = [
    [SURFACE, body(surface(ops, contractMajor(), errorCodes()))],
    [DEPRECATIONS, body(next)],
  ]
  if (problems.length) {
    console.error(problems.join('\n'))
    process.exit(1)
  }
  for (const [file, text] of files) {
    if (check) {
      if (!existsSync(file) || readFileSync(file, 'utf8') !== text) {
        console.error(`${relative(root, file)} is stale: run node scripts/app-surface.mjs`)
        process.exit(1)
      }
    } else {
      writeFileSync(file, text)
    }
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main()
