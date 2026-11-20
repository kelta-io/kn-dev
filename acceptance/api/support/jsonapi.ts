/**
 * P2.40 — the JSON:API 1.1 conformance checker (spec: kn-dev/specs/p2/40-jsonapi-conformance.md,
 * "The rule, as checks" rules 1–10). Not a test file.
 *
 * Pure functions over one answer (status, headers, parsed body): each returns every violation it
 * finds, with the rule it breaks, so a failing case lists them all at once. No network here; the
 * suite (../tests/jsonapi-conformance.spec.ts) makes the requests.
 *
 * Interpretation (spec D7): the member-name rules apply to the document's structure (top level,
 * resource members, attribute and relationship names, links, meta and error members); keys inside
 * an attribute value are data, except that no object inside one may have a `links` or
 * `relationships` member.
 */

export const JSON_API = 'application/vnd.api+json';

export interface Violation {
  /** The rule of the spec's "The rule, as checks" (`media-type`, `top-level`, …). */
  readonly rule: string;
  /** Where: a JSON pointer into the document, or a header name. */
  readonly at: string;
  readonly message: string;
}

export interface Answer {
  readonly status: number;
  /** Lower-cased header names, as Playwright gives them. */
  readonly headers: Record<string, string>;
  /** The parsed body; null when there is none. */
  readonly body: unknown;
}

/** What the checker needs to know about the request. */
export interface Context {
  /** The tenant slug: every link must be `/{slug}/api/…` (spec D8). Null on issuer routes. */
  readonly slug: string | null;
  /** `fields[TYPE]` as sent: type → field names (rule 9). */
  readonly sparse?: Readonly<Record<string, readonly string[]>>;
  /** Whether the request sent `include` (rule 8: nothing unrequested then). */
  readonly includeSent?: boolean;
}

type Json = Record<string, unknown>;

function isObject(value: unknown): value is Json {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

const TOP_LEVEL = new Set(['data', 'errors', 'meta', 'jsonapi', 'links', 'included']);
const RESOURCE = new Set(['type', 'id', 'attributes', 'relationships', 'links', 'meta']);
const IDENTIFIER = new Set(['type', 'id', 'meta']);
const RELATIONSHIP = new Set(['links', 'data', 'meta']);
/**
 * Rule 4's exception: types that are views of an install, not addressable records, so they have
 * no `links` (spec p4/08 `ui-module-bundles`, p4/14 `ui-isolated-modules`). Any `links` they did
 * carry is still checked.
 */
const UNADDRESSABLE = new Set(['ui-module-bundles', 'ui-isolated-modules']);
const ERROR = new Set(['id', 'links', 'status', 'code', 'title', 'detail', 'source', 'meta']);
const SOURCE = new Set(['pointer', 'parameter', 'header']);
const LINK_OBJECT = new Set(['href', 'rel', 'describedby', 'title', 'type', 'hreflang', 'meta']);
const TOP_LINKS = new Set(['self', 'related', 'describedby', 'first', 'last', 'prev', 'next']);
const RELATIONSHIP_LINKS = new Set(['self', 'related']);
const JSONAPI_OBJECT = new Set(['version', 'ext', 'profile', 'meta']);

/** JSON:API 1.1 → Member Names: globally allowed characters, and `-`, `_`, space inside. */
const MEMBER_NAME = /^[A-Za-z0-9\u0080-￿](?:[A-Za-z0-9\u0080-￿_\- ]*[A-Za-z0-9\u0080-￿])?$/u;

class Report {
  readonly list: Violation[] = [];
  add(rule: string, at: string, message: string): void {
    this.list.push({ rule, at, message });
  }
}

function memberNames(report: Report, object: Json, at: string): void {
  for (const name of Object.keys(object)) {
    if (!MEMBER_NAME.test(name)) {
      report.add('member-name', `${at}/${name}`, `"${name}" is not a legal member name`);
    }
  }
}

function only(report: Report, rule: string, object: Json, allowed: ReadonlySet<string>, at: string): void {
  for (const name of Object.keys(object)) {
    if (!allowed.has(name)) {
      report.add(rule, `${at}/${name}`, `member "${name}" is not allowed here`);
    }
  }
}

// ---------------------------------------------------------------------------------------------
// Rule 1: the media type
// ---------------------------------------------------------------------------------------------

/** Rule 1: a body is `application/vnd.api+json` with no parameter; a `204` has no body. */
export function checkMediaType(answer: Answer): Violation[] {
  const report = new Report();
  const type = answer.headers['content-type'];
  if (answer.status === 204) {
    if (answer.body !== null) report.add('media-type', 'body', '204 must have no body');
    return report.list;
  }
  if (type === undefined) {
    report.add('media-type', 'Content-Type', 'missing');
  } else if (type.trim().toLowerCase() !== JSON_API) {
    report.add('media-type', 'Content-Type', `"${type}" is not exactly ${JSON_API}`);
  }
  return report.list;
}

// ---------------------------------------------------------------------------------------------
// Rule 5: links
// ---------------------------------------------------------------------------------------------

/** Rule 5 (spec D8): a path-absolute reference under `/{slug}/api/`, percent-encoded. */
export function checkLink(value: unknown, at: string, ctx: Context): Violation[] {
  const report = new Report();
  if (value === null) return report.list;
  let href: unknown = value;
  if (isObject(value)) {
    only(report, 'links', value, LINK_OBJECT, at);
    href = value.href;
  }
  if (typeof href !== 'string') {
    report.add('links', at, 'a link is a string, a link object with href, or null');
    return report.list;
  }
  if (/[\s[\]"<>\\^`{|}]/.test(href)) {
    report.add('links', at, `"${href}" has a character a URI-reference must percent-encode`);
  }
  if (ctx.slug !== null && !href.startsWith(`/${ctx.slug}/api/`)) {
    report.add('links', at, `"${href}" is not /${ctx.slug}/api/…`);
  }
  return report.list;
}

function links(report: Report, value: unknown, allowed: ReadonlySet<string>, at: string, ctx: Context): void {
  if (!isObject(value)) {
    report.add('links', at, 'links must be an object');
    return;
  }
  only(report, 'links', value, allowed, at);
  for (const [name, link] of Object.entries(value)) report.list.push(...checkLink(link, `${at}/${name}`, ctx));
}

/**
 * Rule 4: a resource's `links` has `self`; any other member is a legal name whose value is a
 * string link, path-absolute under `/{slug}/api/` like every link (rule 5).
 */
function resourceLinks(report: Report, value: unknown, at: string, ctx: Context): void {
  if (!isObject(value)) {
    report.add('links', at, 'links must be an object');
    return;
  }
  if (value.self === undefined) report.add('links', `${at}/self`, 'missing');
  memberNames(report, value, at);
  for (const [name, link] of Object.entries(value)) {
    if (name !== 'self' && typeof link !== 'string') {
      report.add('links', `${at}/${name}`, `link "${name}" is a string`);
      continue;
    }
    report.list.push(...checkLink(link, `${at}/${name}`, ctx));
  }
}

// ---------------------------------------------------------------------------------------------
// Rules 4, 9: resources
// ---------------------------------------------------------------------------------------------

/** Rule 4 / D7: no object inside an attribute value has `links` or `relationships`. */
function reservedInside(report: Report, value: unknown, at: string): void {
  if (Array.isArray(value)) {
    value.forEach((item, i) => reservedInside(report, item, `${at}/${i}`));
    return;
  }
  if (!isObject(value)) return;
  for (const [name, inner] of Object.entries(value)) {
    if (name === 'links' || name === 'relationships') {
      report.add('reserved-member', `${at}/${name}`, `"${name}" inside an attribute value`);
    }
    reservedInside(report, inner, `${at}/${name}`);
  }
}

function identifier(report: Report, value: unknown, at: string): string | null {
  if (!isObject(value)) {
    report.add('relationship', at, 'linkage must be a resource identifier object');
    return null;
  }
  only(report, 'relationship', value, IDENTIFIER, at);
  if (typeof value.type !== 'string' || typeof value.id !== 'string') {
    report.add('relationship', at, 'a resource identifier has string type and id');
    return null;
  }
  return `${value.type}\u0000${value.id}`;
}

/** The identifiers a resource links to, for full linkage (rule 8). */
function resource(report: Report, value: unknown, at: string, ctx: Context): Set<string> {
  const linked = new Set<string>();
  if (!isObject(value)) {
    report.add('resource', at, 'a resource object must be an object');
    return linked;
  }
  only(report, 'resource', value, RESOURCE, at);
  if (typeof value.type !== 'string' || value.type === '') report.add('resource', `${at}/type`, 'type must be a non-empty string');
  if (typeof value.id !== 'string' || value.id === '') report.add('resource', `${at}/id`, 'id must be a non-empty string');
  const names = new Set<string>();
  if (value.attributes !== undefined) {
    if (!isObject(value.attributes)) {
      report.add('resource', `${at}/attributes`, 'attributes must be an object');
    } else {
      memberNames(report, value.attributes, `${at}/attributes`);
      for (const [name, attribute] of Object.entries(value.attributes)) {
        if (name === 'type' || name === 'id') report.add('fields-namespace', `${at}/attributes/${name}`, `an attribute may not be named ${name}`);
        names.add(name);
        reservedInside(report, attribute, `${at}/attributes/${name}`);
      }
    }
  }
  if (value.relationships !== undefined) {
    if (!isObject(value.relationships)) {
      report.add('resource', `${at}/relationships`, 'relationships must be an object');
    } else {
      memberNames(report, value.relationships, `${at}/relationships`);
      for (const [name, rel] of Object.entries(value.relationships)) {
        const here = `${at}/relationships/${name}`;
        if (name === 'type' || name === 'id') report.add('fields-namespace', here, `a relationship may not be named ${name}`);
        if (names.has(name)) report.add('fields-namespace', here, `"${name}" is both an attribute and a relationship`);
        names.add(name);
        if (!isObject(rel)) {
          report.add('relationship', here, 'a relationship must be an object');
          continue;
        }
        only(report, 'relationship', rel, RELATIONSHIP, here);
        if (!('data' in rel) && !('links' in rel) && !('meta' in rel)) {
          report.add('relationship', here, 'a relationship needs data, links or meta');
        }
        if (rel.links !== undefined) links(report, rel.links, RELATIONSHIP_LINKS, `${here}/links`, ctx);
        if ('data' in rel && rel.data !== null) {
          const items = Array.isArray(rel.data) ? rel.data : [rel.data];
          items.forEach((item, i) => {
            const key = identifier(report, item, Array.isArray(rel.data) ? `${here}/data/${i}` : `${here}/data`);
            if (key !== null) linked.add(key);
          });
        }
      }
    }
  }
  if (value.links === undefined) {
    if (typeof value.type !== 'string' || !UNADDRESSABLE.has(value.type)) {
      report.add('links', `${at}/links`, 'every resource has links.self (spec rule 4)');
    }
  } else {
    resourceLinks(report, value.links, `${at}/links`, ctx);
  }
  if (value.meta !== undefined && !isObject(value.meta)) report.add('resource', `${at}/meta`, 'meta must be an object');
  const wanted = typeof value.type === 'string' ? ctx.sparse?.[value.type] : undefined;
  if (wanted !== undefined) {
    const want = new Set(wanted);
    for (const name of names) if (!want.has(name)) report.add('sparse', `${at}`, `"${name}" was not requested in fields[${String(value.type)}]`);
    for (const name of want) if (!names.has(name)) report.add('sparse', `${at}`, `"${name}" was requested but not served`);
  }
  return linked;
}

// ---------------------------------------------------------------------------------------------
// Rules 3, 7, 8: documents
// ---------------------------------------------------------------------------------------------

function errorObject(report: Report, value: unknown, at: string, status: number, single: boolean): void {
  if (!isObject(value)) {
    report.add('error-object', at, 'an error must be an object');
    return;
  }
  only(report, 'error-object', value, ERROR, at);
  if (typeof value.status !== 'string' || !/^[1-5][0-9]{2}$/.test(value.status)) {
    report.add('error-object', `${at}/status`, 'status must be the HTTP status as a string');
  } else if (single && value.status !== String(status)) {
    report.add('error-object', `${at}/status`, `status "${value.status}" is not the response's ${status}`);
  }
  for (const name of ['code', 'title', 'detail']) {
    if (typeof value[name] !== 'string' || value[name] === '') report.add('error-object', `${at}/${name}`, `${name} must be a non-empty string`);
  }
  if (value.source !== undefined) {
    if (!isObject(value.source)) {
      report.add('error-object', `${at}/source`, 'source must be an object');
    } else {
      only(report, 'error-object', value.source, SOURCE, `${at}/source`);
      const kinds = Object.keys(value.source).filter((k) => SOURCE.has(k));
      if (kinds.length !== 1) report.add('error-object', `${at}/source`, `source has exactly one of pointer, parameter, header (has ${kinds.join(', ') || 'none'})`);
      const pointer = value.source.pointer;
      if (pointer !== undefined && (typeof pointer !== 'string' || (pointer !== '' && !pointer.startsWith('/')))) {
        report.add('error-object', `${at}/source/pointer`, 'pointer must be a JSON Pointer');
      }
    }
  }
  if (value.meta !== undefined && !isObject(value.meta)) report.add('error-object', `${at}/meta`, 'meta must be an object');
}

/** Rules 3–10 over a parsed document. */
export function checkDocument(answer: Answer, ctx: Context): Violation[] {
  const report = new Report();
  const doc = answer.body;
  if (!isObject(doc)) {
    report.add('top-level', '', 'a document must be a JSON object');
    return report.list;
  }
  only(report, 'top-level', doc, TOP_LEVEL, '');
  const hasData = 'data' in doc;
  const hasErrors = 'errors' in doc;
  if (hasData && hasErrors) report.add('top-level', '', 'data and errors must not coexist');
  if (!hasData && !hasErrors && !('meta' in doc)) report.add('top-level', '', 'a document needs data, errors or meta');
  if ('included' in doc && !hasData) report.add('top-level', '/included', 'included without data');
  if (!isObject(doc.jsonapi) || doc.jsonapi.version !== '1.1') {
    report.add('top-level', '/jsonapi', 'jsonapi.version must be "1.1" (spec rule 3)');
  } else {
    only(report, 'top-level', doc.jsonapi, JSONAPI_OBJECT, '/jsonapi');
  }
  if (doc.meta !== undefined) {
    if (!isObject(doc.meta)) report.add('top-level', '/meta', 'meta must be an object');
    else memberNames(report, doc.meta, '/meta');
  }
  if (doc.links !== undefined) links(report, doc.links, TOP_LINKS, '/links', ctx);
  const isError = answer.status >= 400;
  if (isError && !hasErrors) report.add('top-level', '', `a ${answer.status} answer must be an error document`);
  if (!isError && hasErrors) report.add('top-level', '', `a ${answer.status} answer must not carry errors`);
  if (hasErrors) {
    if (!Array.isArray(doc.errors) || doc.errors.length === 0) {
      report.add('error-object', '/errors', 'errors must be a non-empty array');
    } else {
      doc.errors.forEach((e, i) => errorObject(report, e, `/errors/${i}`, answer.status, doc.errors instanceof Array && doc.errors.length === 1));
    }
  }
  if (!hasData) return report.list;

  const seen = new Set<string>();
  const primary: unknown[] = Array.isArray(doc.data) ? doc.data : doc.data === null ? [] : [doc.data];
  const reachable = new Set<string>();
  primary.forEach((item, i) => {
    const at = Array.isArray(doc.data) ? `/data/${i}` : '/data';
    for (const key of resource(report, item, at, ctx)) reachable.add(key);
    if (isObject(item)) {
      const key = `${String(item.type)}\u0000${String(item.id)}`;
      if (seen.has(key)) report.add('duplicate', at, `${String(item.type)} ${String(item.id)} appears twice`);
      seen.add(key);
    }
  });
  if (doc.included !== undefined) {
    if (!Array.isArray(doc.included)) {
      report.add('top-level', '/included', 'included must be an array');
    } else {
      const links: Array<Set<string>> = [];
      const keys: string[] = [];
      doc.included.forEach((item, i) => {
        links.push(resource(report, item, `/included/${i}`, ctx));
        const key = isObject(item) ? `${String(item.type)}\u0000${String(item.id)}` : '';
        keys.push(key);
        if (seen.has(key)) report.add('duplicate', `/included/${i}`, `${key.replace('\u0000', ' ')} appears twice`);
        seen.add(key);
      });
      // Full linkage: every included resource is reachable from primary data through relationships.
      let grew = true;
      while (grew) {
        grew = false;
        keys.forEach((key, i) => {
          if (reachable.has(key)) {
            for (const next of links[i] ?? []) {
              if (!reachable.has(next)) {
                reachable.add(next);
                grew = true;
              }
            }
          }
        });
      }
      keys.forEach((key, i) => {
        if (!reachable.has(key)) report.add('linkage', `/included/${i}`, `${key.replace('\u0000', ' ')} is not linked from data`);
      });
    }
  }
  return report.list;
}

/** Every check of one answer: the media type and the document (none for a `204`). */
export function checkAnswer(answer: Answer, ctx: Context): Violation[] {
  const media = checkMediaType(answer);
  return answer.status === 204 ? media : [...media, ...checkDocument(answer, ctx)];
}

/** One line per violation, for an assertion message. */
export function describe(violations: readonly Violation[]): string {
  return violations.map((v) => `[${v.rule}] ${v.at || '/'}: ${v.message}`).join('\n');
}

// ---------------------------------------------------------------------------------------------
// Query parameter names (rule 2.3)
// ---------------------------------------------------------------------------------------------

/** The JSON:API families (`page[size]` → `page`), or null for an implementation name. */
export function familyOf(name: string): string | null {
  const base = /^([a-z]+)(\[.*)?$/.exec(name)?.[1];
  return base !== undefined && ['include', 'fields', 'sort', 'page', 'filter'].includes(base) ? base : null;
}

/** An implementation-specific parameter name must contain a character outside a-z. */
export function isLegalImplementationName(name: string): boolean {
  const base = name.split('[')[0] ?? '';
  return MEMBER_NAME.test(base) && /[^a-z]/.test(base);
}
