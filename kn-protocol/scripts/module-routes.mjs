// The checks of a module's `module-routes.json` beyond its JSON Schema, and the edge route each
// entry compiles to (kn-dev spec p4/06 C1, C3), as kn-sdk-rust's `kn_routes::module` (`check`,
// `compile`) runs them. validate.mjs runs them over schemas/module/examples/module-routes/;
// kn-sdk-rust's tests run the same vectors.
//
// Order: the schema, each violation its own problem (`permission` on a public route is
// `notAllowed`, and so is an `answer` on a route that is public, not `http`, or whose methods
// are not exactly `POST`, kn-dev spec p4/12 C19, and so is `actsFor` on a public or `ws` route,
// kn-dev spec p5/01 C1, and so is `oauthResource` on a route without `actsFor` or with a `*` or `**`
// in its path, kn-dev spec p8/07 C1, and so is a `title` without `oauthResource`, kn-dev spec p8/41
// R27, and so is `principal` on a route that is not `http`, does not
// act for its caller or is an `oauthResource`, kn-dev spec p5/01 C22, and so is `delegatedCallers` on a route that is public, not `http`,
// acts for its caller or does not serve `GET`, kn-dev spec p8/05 C9, and so is `requestHeaders` on a public route, kn-dev spec p5/14 C4;
// a `tree` outside its route's values is `enum`: `public` only on a public route, kn-dev spec p9/06 R44);
// then, on a file the schema accepts, a `requestHeaders` name a route may not list (`notAllowed`,
// at the name) or two names equal but for case (`uniqueItems`, at the list), a `key`
// used twice (`unique`, at the second entry's `key`), a path with a dot segment (`path`, at the
// entry's `path`; the schema's pattern catches every other malformed path), and two routes a
// request could match with equal specificity (`ambiguous`, at the later entry). Every problem is
// `{constraint, pointer}`: `meta.pointer` of `INVALID_PACKAGE` `ROUTES`, a JSON pointer into the
// file.

import { schemaProblem } from './module-manifest.mjs'

export const FILE = 'module-routes.json'
export const DEFAULT_TIMEOUT_MS = 30000
export const DEFAULT_MAX_BODY_BYTES = 262144
/** `timeouts.readMs` sits this far above the route's `timeoutMs`, so core's error wins (C3). */
export const READ_MARGIN_MS = 5000
/** kn-routes' largest timeout: the `idleMs` of a derived `sse`, `ws` or stream (`responseMode: stream`) route. */
export const MAX_IDLE_MS = 86400000

/** kn-dev spec p4/06 C14: the headers every `required` route forwards (kn-routes `REQUIRED_FORWARDED`). */
export const REQUIRED_FORWARDED = ['accept', 'accept-language', 'if-match', 'last-event-id']
/** C14: the headers a `public` route's call strips (kn-routes `PUBLIC_STRIPPED`). */
export const PUBLIC_STRIPPED = [
  'authorization', 'cookie', 'host', 'forwarded', 'x-real-ip', 'x-request-id', 'traceparent', 'tracestate',
  'content-length', 'transfer-encoding', 'expect', 'accept-encoding', 'te', 'trailer', 'upgrade', 'connection',
  'keep-alive', 'range', 'if-range', 'if-none-match', 'if-modified-since', 'content-type', 'idempotency-key',
  'http2-settings',
]
/** C14: the prefixes a `public` route's call strips (kn-routes `PUBLIC_STRIPPED_PREFIXES`). */
export const PUBLIC_STRIPPED_PREFIXES = ['x-forwarded-', 'kn-', 'proxy-', 'sec-websocket-']
const FRAMING = ['origin', 'referer', 'priority', 'range', 'accept-encoding', 'te', 'expect', 'content-length']

/** kn-dev spec p5/14 C4 (kn-routes `is_refused_request_header`): a name `requestHeaders` may not list. */
export function isRefusedRequestHeader(name) {
  const n = name.toLowerCase()
  return (
    PUBLIC_STRIPPED.includes(n) ||
    PUBLIC_STRIPPED_PREFIXES.some((prefix) => n.startsWith(prefix)) ||
    REQUIRED_FORWARDED.includes(n) ||
    FRAMING.includes(n) ||
    n.startsWith('sec-') ||
    n.startsWith('if-') ||
    n.endsWith('-token') ||
    n.endsWith('-key') ||
    n.includes('-auth') ||
    n.includes('session') ||
    n.includes('cookie')
  )
}

/** A kn-routes pattern: `{segments: (string | null)[], rest}` (null: `*`), or null when it has a dot segment. */
export function parsePattern(path) {
  if (path === '/') return { segments: [], rest: false }
  const parts = path.slice(1).split('/')
  const rest = parts.at(-1) === '**'
  const segments = (rest ? parts.slice(0, -1) : parts).map((part) => (part === '*' ? null : part))
  if (segments.some((segment) => segment === '.' || segment === '..')) return null
  return { segments, rest }
}

const literals = (pattern) => pattern.segments.filter((segment) => segment !== null).length

/** kn-routes `Pattern::overlaps`: some path matches both. */
function overlaps(a, b) {
  const [short, long] = a.segments.length <= b.segments.length ? [a, b] : [b, a]
  if (short.segments.length !== long.segments.length && !short.rest) return false
  return short.segments.every((segment, i) => segment === null || long.segments[i] === null || segment === long.segments[i])
}

/** kn-routes `validate`'s ambiguity rule for two routes of one module (same base and tenant flag). */
function ambiguous(a, pa, b, pb) {
  return a.methods.some((method) => b.methods.includes(method)) && literals(pa) === literals(pb) && pa.rest === pb.rest && overlaps(pa, pb)
}

/** Every problem of `file` (a parsed JSON value); `validate` is the compiled module-routes schema. */
export function moduleRoutesProblems(file, validate) {
  if (!validate(file)) {
    const seen = new Set()
    return validate.errors
      .filter((error) => error.keyword !== 'if')
      .map(schemaProblem)
      // A member the entry's `auth` forbids (`permission` on a public route) is `notAllowed`.
      .map(({ constraint, pointer }) => ({ constraint: constraint === 'false schema' ? 'notAllowed' : constraint, pointer }))
      .filter((problem) => {
        const key = JSON.stringify(problem)
        if (seen.has(key)) return false
        seen.add(key)
        return true
      })
  }
  const out = []
  const keys = new Set()
  const patterns = file.routes.map((route) => parsePattern(route.path))
  for (const [i, route] of file.routes.entries()) {
    if (keys.has(route.key)) out.push({ constraint: 'unique', pointer: `/routes/${i}/key` })
    keys.add(route.key)
    if (patterns[i] === null) out.push({ constraint: 'path', pointer: `/routes/${i}/path` })
    const names = route.requestHeaders ?? []
    for (const [k, name] of names.entries()) {
      if (isRefusedRequestHeader(name)) out.push({ constraint: 'notAllowed', pointer: `/routes/${i}/requestHeaders/${k}` })
    }
    if (new Set(names.map((name) => name.toLowerCase())).size !== names.length) {
      out.push({ constraint: 'uniqueItems', pointer: `/routes/${i}/requestHeaders` })
    }
  }
  for (const [j, b] of file.routes.entries()) {
    for (const [i, a] of file.routes.slice(0, j).entries()) {
      if (patterns[i] && patterns[j] && ambiguous(a, patterns[i], b, patterns[j])) {
        out.push({ constraint: 'ambiguous', pointer: `/routes/${j}` })
        break
      }
    }
  }
  return out
}

/**
 * C3: the derived edge routes (`edge-route.v1` `$defs/route`) of a checked file, sorted by id.
 * A route's `answer` (kn-dev spec p4/12 C19) is not derived: the edge has no use for it, and core
 * reads it from the installed version's file.
 */
export function compile(moduleId, file) {
  return file.routes
    .map((route) => {
      const kind = route.kind ?? 'http'
      const timeouts = { readMs: (route.timeoutMs ?? DEFAULT_TIMEOUT_MS) + READ_MARGIN_MS }
      // A stream answer (kn-dev spec p4/16 `responseMode: stream`) is bounded by core's stream
      // settings, as an `sse` or `ws` route's is, so the edge's own idle bound is the largest.
      if (kind !== 'http' || route.responseMode === 'stream') timeouts.idleMs = MAX_IDLE_MS
      return {
        id: `module.${moduleId}.${route.key}`,
        owner: `module:${moduleId}`,
        base: 'root',
        tenant: true,
        path: `/modules/${moduleId}${route.path === '/' ? '' : route.path}`,
        methods: route.methods,
        target: { service: 'kn-core' },
        auth: route.auth,
        ...(route.permission === undefined ? {} : { permission: route.permission }),
        kind,
        ...(route.actsFor === undefined ? {} : { actsFor: route.actsFor }),
        // kn-dev spec p8/07 C1, C22: serialized only when true.
        ...(route.oauthResource === true ? { oauthResource: true } : {}),
        // kn-dev spec p5/01 C22: `principal` is not derived; core reads it from the version's file.
        // Nor is a `title` (kn-dev spec p8/41 R27): the edge has no use for it.
        // kn-dev spec p8/05 C9, p8/06 R7: serialized only when true.
        ...(route.delegatedCallers === true ? { delegatedCallers: true } : {}),
        // kn-dev spec p9/06 R44: serialized only when declared (absent is `root-only`).
        ...(route.tree === undefined ? {} : { tree: route.tree }),
        timeouts,
        maxBodyBytes: route.maxBodyBytes ?? DEFAULT_MAX_BODY_BYTES,
        cors: 'edge',
        responseHeaders: 'module',
      }
    })
    .sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
}

/**
 * The setting check `passive-media-types` (C16, C22): false for a media type essence a browser
 * runs or renders as a document, which `modules.routes.response-media-types` may never hold.
 */
export function isPassiveMediaType(essence) {
  const [, subtype = ''] = essence.split('/')
  if (essence === 'text/html' || essence === 'text/css') return false
  if (subtype === 'xml' || subtype.endsWith('+xml')) return false
  return !/javascript|ecmascript/.test(subtype)
}
