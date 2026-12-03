/**
 * What `kelta approve <plan-id>` builds from the CLI's own contract (kn-dev spec p8/06 R9, R13):
 * kn-protocol `generated/agent-tools.json`, read in place through the symlink beside this file and
 * compiled into the binary. A plan row names an operation, its parameters and its body; the server,
 * method and path template always come from this copy, never from the row.
 *
 * The request digest is `kn_service::operation_plan::request_digest` (kn-sdk-rust): the lower-case
 * hex SHA-256 of the RFC 8785 (JCS) form of `{tenantId, operation, method, pathTemplate,
 * parameters, body}`, `parameters` as strings without `slug` and `tenantSlug`, `body` without
 * `/data/attributes/planDigest`.
 */
import { createHash } from 'node:crypto';

import { CliError } from '../errors.ts';
import agentToolsJson from './agent-tools.json' with { type: 'json' };

export interface ContractParameter {
  name: string;
  in: string;
  required?: boolean;
}

export interface ContractOperation {
  operationId: string;
  server: string;
  method: string;
  path: string;
  tag: { expose: string; tier: string };
  summary: string;
  parameters: ContractParameter[];
  body: { schema: Record<string, unknown> } | null;
}

interface AgentTools {
  operations: ContractOperation[];
  components: Record<string, unknown>;
}

const AGENT_TOOLS = agentToolsJson as unknown as AgentTools;

/** The servers a plan's request may go to: the tenant's API, or the issuer base. */
export const TENANT_SERVER = '/{tenantSlug}';
export const ISSUER_SERVER = '{issuer}';

/** The URL's tenant: never a plan parameter (R9). */
export const TENANT_PARAMETERS = ['slug', 'tenantSlug'];

/** The records writes a plan may carry, for a collection tagged `agent.write: plan` (R8, R9). */
export const PLANNABLE_RECORD_OPERATIONS = ['createRecord', 'patchRecord', 'deleteRecord'];

/** The body member a plan-applying operation carries its plan's digest in (R11). */
export const DIGEST_MEMBER = 'planDigest';

export function unknownOperation(operation: string, why: string): CliError {
  return new CliError(
    'PLAN_UNKNOWN_OPERATION',
    `this kelta does not carry out ${operation}: ${why}. A newer server needs a newer kelta: run kelta update`,
  );
}

/** The plan-tier operation `operationId` in the bundled contract, else `PLAN_UNKNOWN_OPERATION`. */
export function plannableOperation(operationId: string, parameters: Record<string, unknown>): ContractOperation {
  const found = AGENT_TOOLS.operations.find((op) => op.operationId === operationId);
  if (found === undefined) throw unknownOperation(operationId, 'its contract has no such operation');
  const records = PLANNABLE_RECORD_OPERATIONS.includes(found.operationId);
  if (records) {
    if (typeof parameters.collection !== 'string' || parameters.collection === '') {
      throw unknownOperation(operationId, 'a records plan names its collection');
    }
  } else if (found.tag.tier !== 'plan') {
    throw unknownOperation(operationId, `it is tagged ${found.tag.tier}, not plan`);
  }
  if (found.server !== TENANT_SERVER && found.server !== ISSUER_SERVER) {
    throw unknownOperation(operationId, `its server ${found.server} is not the tenant's API or the issuer`);
  }
  return found;
}

/** The RFC 8785 (JCS) form of a JSON value. */
export function jcs(value: unknown): string {
  if (value === null || typeof value !== 'object') {
    const text = JSON.stringify(value);
    if (text === undefined) throw new CliError('INVALID_RESPONSE', 'the plan holds a value JSON cannot carry');
    return text;
  }
  if (Array.isArray(value)) return `[${value.map(jcs).join(',')}]`;
  const object = value as Record<string, unknown>;
  // The default sort compares UTF-16 code units, as RFC 8785 §3.2.3 says.
  const keys = Object.keys(object).sort();
  return `{${keys.map((key) => `${JSON.stringify(key)}:${jcs(object[key])}`).join(',')}}`;
}

/** A parameter's value as the text the request carries. */
export function parameterText(value: unknown): string {
  return typeof value === 'string' ? value : jcs(value);
}

/** `body` without `/data/attributes/planDigest` (a copy). */
function withoutDigestMember(body: unknown): unknown {
  if (typeof body !== 'object' || body === null || Array.isArray(body)) return body;
  const data = (body as { data?: unknown }).data;
  if (typeof data !== 'object' || data === null || Array.isArray(data)) return body;
  const attributes = (data as { attributes?: unknown }).attributes;
  if (typeof attributes !== 'object' || attributes === null || Array.isArray(attributes)) return body;
  const { [DIGEST_MEMBER]: _removed, ...kept } = attributes as Record<string, unknown>;
  return { ...(body as object), data: { ...(data as object), attributes: kept } };
}

export function requestDigest(input: {
  tenantId: string;
  operation: string;
  method: string;
  pathTemplate: string;
  parameters: Record<string, unknown>;
  body: unknown;
}): string {
  const parameters = Object.fromEntries(
    Object.entries(input.parameters)
      .filter(([name]) => !TENANT_PARAMETERS.includes(name))
      .map(([name, value]) => [name, parameterText(value)]),
  );
  const subject = {
    tenantId: input.tenantId,
    operation: input.operation,
    method: input.method.toUpperCase(),
    pathTemplate: input.pathTemplate,
    parameters,
    body: withoutDigestMember(input.body ?? null),
  };
  return createHash('sha256').update(jcs(subject), 'utf-8').digest('hex');
}

/** The request a plan names, built from the contract. */
export interface PlannedRequest {
  operation: ContractOperation;
  server: 'tenant' | 'issuer';
  method: string;
  /** The path with every path parameter substituted and percent-encoded; the slug is the profile's. */
  path: string;
  /** The query parameters, encoded, without `?`; empty for none. */
  query: string;
  /** The parameters that count in the digest: the row's path and query parameters. */
  parameters: Record<string, unknown>;
}

function invalidPlan(detail: string): CliError {
  return new CliError('INVALID_RESPONSE', `the plan ${detail}`);
}

/** The path segment of one parameter value: one percent-encoded segment, never `.` or `..`. */
function pathSegment(name: string, value: unknown): string {
  const text = parameterText(value);
  // biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are what it refuses
  if (text === '' || text === '.' || text === '..' || /[\u0000-\u001f\u007f]/.test(text)) {
    throw invalidPlan(`parameter ${name} is not a path segment`);
  }
  return encodeURIComponent(text);
}

/**
 * The request of `operation` with the row's `parameters`, under the profile's `slug`. A parameter
 * the operation does not have, or a missing required one, is refused: the row never adds to the
 * request.
 */
export function buildRequest(
  operation: ContractOperation,
  rowParameters: Record<string, unknown>,
  slug: string,
): PlannedRequest {
  const declared = new Map(operation.parameters.map((p) => [p.name, p]));
  const parameters: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(rowParameters)) {
    if (TENANT_PARAMETERS.includes(name)) throw invalidPlan(`names the tenant as the parameter ${name}`);
    const parameter = declared.get(name);
    if (parameter === undefined || (parameter.in !== 'path' && parameter.in !== 'query')) {
      throw invalidPlan(
        `names the parameter ${name}, which ${operation.operationId} has not as a path or query parameter`,
      );
    }
    if (value === null || typeof value === 'object') throw invalidPlan(`parameter ${name} is not a scalar`);
    parameters[name] = value;
  }
  let path = operation.path;
  for (const parameter of operation.parameters) {
    if (parameter.in !== 'path') continue;
    const placeholder = `{${parameter.name}}`;
    if (!path.includes(placeholder)) continue;
    const value = TENANT_PARAMETERS.includes(parameter.name) ? slug : parameters[parameter.name];
    if (value === undefined) throw invalidPlan(`has no value for the path parameter ${parameter.name}`);
    path = path.split(placeholder).join(pathSegment(parameter.name, value));
  }
  if (/\{[^}]*\}/.test(path)) throw invalidPlan(`leaves a path parameter of ${operation.path} unfilled`);
  const query = operation.parameters
    .filter((p) => p.in === 'query' && parameters[p.name] !== undefined)
    .map((p) => `${encodeURIComponent(p.name)}=${encodeURIComponent(parameterText(parameters[p.name]))}`)
    .join('&');
  for (const p of operation.parameters) {
    if (p.required === true && p.in === 'query' && parameters[p.name] === undefined) {
      throw invalidPlan(`has no value for the query parameter ${p.name}`);
    }
  }
  const server = operation.server === ISSUER_SERVER ? 'issuer' : 'tenant';
  if (server === 'issuer' && !path.startsWith(`/${encodeURIComponent(slug)}/`)) {
    throw unknownOperation(operation.operationId, "its issuer path is not under the tenant's slug");
  }
  if (server === 'tenant' && !path.startsWith('/api/')) {
    throw unknownOperation(operation.operationId, "its path is not under the tenant's API");
  }
  return { operation, server, method: operation.method.toUpperCase(), path, query, parameters };
}

/** One record the request names: an `x-kn-ref` id in the request schema, with its value. */
export interface NamedRecord {
  pointer: string;
  type: string;
  id: string;
}

function resolve(schema: unknown, seen: Set<string>): Record<string, unknown> | null {
  if (typeof schema !== 'object' || schema === null || Array.isArray(schema)) return null;
  const ref = (schema as { $ref?: unknown }).$ref;
  if (typeof ref === 'string') {
    if (seen.has(ref)) return null;
    seen.add(ref);
    return resolve(AGENT_TOOLS.components[ref], seen);
  }
  return schema as Record<string, unknown>;
}

/** Each `x-kn-ref` (`by: id`) the body fills, walking the operation's request schema with the body. */
export function namedRecords(operation: ContractOperation, body: unknown): NamedRecord[] {
  const found = new Map<string, NamedRecord>();
  // The walk follows the value, so it ends with the body however the schemas refer to each other.
  const walk = (schemaIn: unknown, value: unknown, pointer: string): void => {
    const schema = resolve(schemaIn, new Set());
    if (schema === null || value === undefined) return;
    const ref = schema['x-kn-ref'] as { type?: unknown; by?: unknown } | undefined;
    if (ref !== undefined && ref.by === 'id' && typeof ref.type === 'string' && typeof value === 'string') {
      found.set(`${pointer} ${value}`, { pointer, type: ref.type, id: value });
    }
    for (const member of ['allOf', 'anyOf', 'oneOf']) {
      const list = schema[member];
      if (Array.isArray(list)) for (const branch of list) walk(branch, value, pointer);
    }
    if (typeof value !== 'object' || value === null) return;
    if (Array.isArray(value)) {
      if (schema.items !== undefined) {
        for (const [i, item] of value.entries()) walk(schema.items, item, `${pointer}/${i}`);
      }
      return;
    }
    const properties = schema.properties as Record<string, unknown> | undefined;
    if (properties === undefined) return;
    for (const [name, sub] of Object.entries(properties)) {
      walk(sub, (value as Record<string, unknown>)[name], `${pointer}/${name}`);
    }
  };
  if (operation.body !== null) walk(operation.body.schema, body, '');
  return [...found.values()];
}
