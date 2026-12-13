/**
 * P9.10 — custom domains: shared helpers for ../tests/domains.spec.ts and custom-hosts.spec.ts
 * (spec: kn-dev/specs/p9/10-custom-domains.md). Not a test file.
 *
 * Kelta Next only. Every case is `forSlice('p9/10')`.
 *
 * Environment, beyond ./org-tree.ts's and ./sign-in.ts's:
 *   DNS_STAND_IN_URL   optional. The management API of the stack's DNS stand-in
 *                      (`pebble-challtestsrv`, compose overlay `domains`), which core's
 *                      `domains.dns.resolvers` points at. The cases that publish a proof, and every
 *                      case that needs an ACTIVE host, skip without it.
 *   EDGE_URL           optional. The edge's plain listener, to which requests for a custom host
 *                      are sent with its `Host` header. Defaults to API_BASE_URL's origin.
 *   EDGE_TLS_URL       optional. The edge's TLS listener (`KN_EDGE_TLS_PORT`, spec R22). When set,
 *                      every request for a custom host goes there with the host as SNI, and an
 *                      ACTIVE host is awaited until its certificate is ISSUED. The TLS cases skip
 *                      without it.
 *   CUSTOM_HOST_CA_FILE
 *                      optional. A PEM file with the test CA's roots (Pebble's), so the TLS cases
 *                      check the chain the edge presents. Without it, they check the handshake only.
 *   OIDC_SPA_CLIENT_ID optional. The platform SPA's client id (rule `origin-tenant-callback`, spec
 *                      p1/09a). The redirect-URI, branding and pick cases skip without it.
 *   CERT_BOUND_MS      optional, default 120000. How long a certificate may take to be issued.
 *   CHECK_SPACING_MS   optional, default 11000. The wait between two checks of one domain: past the
 *                      stack's `domains.check.min-interval-seconds` (default 10 s, spec R11).
 *
 * Hosts are `<tag>-<run>.domains.example.test`: unique per run, under a reserved TLD (RFC 2606).
 * Every case deletes the domains it added.
 */
import { readFileSync } from 'node:fs';
import { request as httpRequest } from 'node:http';
import { request as httpsRequest } from 'node:https';
import type { TLSSocket } from 'node:tls';

import { expect, type APIRequestContext } from '@playwright/test';

import { admin, adminSetting, call, expectStatus, isRecord, resourceOf, resourcesOf, RUN, sleep, type ApiResult, type Client, type Resource } from './org-tree';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

export const DOMAINS = 'org-node-domains';
export const CHECKS = 'org-node-domain-checks';

export const dnsStandIn: string | null = optional('DNS_STAND_IN_URL') === null ? null : trimBase(optional('DNS_STAND_IN_URL') as string);
export const DNS_WAIT = 'needs DNS_STAND_IN_URL, the DNS stand-in core resolves proofs through (compose overlay domains)';

const apiBase = optional('API_BASE_URL');
export const edgeUrl: string | null =
  optional('EDGE_URL') !== null ? trimBase(optional('EDGE_URL') as string) : apiBase === null ? null : new URL(apiBase).origin;
export const edgeTlsUrl: string | null = optional('EDGE_TLS_URL') === null ? null : trimBase(optional('EDGE_TLS_URL') as string);
export const TLS_WAIT = "needs EDGE_TLS_URL, the edge's TLS listener, and the stack's test CA (compose overlay domains)";

const caFile = optional('CUSTOM_HOST_CA_FILE');
const testCa: string | null = caFile === null ? null : readFileSync(caFile, 'utf8');

export const spaClientId: string | null = optional('OIDC_SPA_CLIENT_ID');
export const SPA_WAIT = "needs OIDC_SPA_CLIENT_ID, the platform SPA's client (rule origin-tenant-callback)";

export const CERT_BOUND_MS = Number(optional('CERT_BOUND_MS') ?? '120000');
const CHECK_SPACING_MS = Number(optional('CHECK_SPACING_MS') ?? '11000');

/** Adds a run makes for tenant A, with margin: the suite's adds, and a retry's. */
export const DOMAIN_HEADROOM = 70;

/**
 * Tenant A must allow the suite's domains (spec R8, §5 Q4): FREE allows none, and the tier above
 * allows 20 adds a day. Fail once, up front, with the reason, as checkHeadroom does for nodes.
 */
export async function checkDomainHeadroom(request: APIRequestContext): Promise<void> {
  for (const key of ['quota.max-custom-domains', 'quota.custom-domain-adds-per-day']) {
    const setting = await adminSetting(request, admin, key);
    const limit = setting.resource.attributes.value;
    const used = (setting.meta.usage as { used?: number } | undefined)?.used ?? 0;
    if (typeof limit === 'number' && limit - used < DOMAIN_HEADROOM) {
      throw new Error(
        `tenant A has room for ${limit - used} more under ${key} (${limit}, ${used} used); the suite needs ${DOMAIN_HEADROOM}: ` +
          'raise its tenant value (null is unlimited) for the run',
      );
    }
  }
}

/** A host unique to this run and case. */
export function testHost(tag: string): string {
  return `${tag}-${RUN}.domains.example.test`;
}

// ---------------------------------------------------------------------------------------------
// The API (spec R3–R8, R11).
// ---------------------------------------------------------------------------------------------

export function domainDocument(host: string, nodeId: string | null): unknown {
  return {
    data: {
      type: DOMAINS,
      attributes: { host },
      relationships: nodeId === null ? {} : { orgNode: { data: { type: 'org-nodes', id: nodeId } } },
    },
  };
}

export function postDomain(request: APIRequestContext, client: Client, host: string, nodeId: string | null): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${DOMAINS}`, domainDocument(host, nodeId));
}

/** Adds a domain; asserts 201 and pushes its id onto `owned` before anything else can fail. */
export async function addDomain(request: APIRequestContext, host: string, nodeId: string, owned: string[], client: Client = admin): Promise<Resource> {
  const result = await postDomain(request, client, host, nodeId);
  expect(result.status, `add ${host}: ${JSON.stringify(result.body)}`).toBe(201);
  const row = resourceOf(result);
  owned.push(row.id);
  return row;
}

export function getDomain(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/${DOMAINS}/${encodeURIComponent(id)}`);
}

export async function domainRow(request: APIRequestContext, id: string, client: Client = admin): Promise<Resource> {
  const result = await getDomain(request, client, id);
  expectStatus(result, 200);
  return resourceOf(result);
}

export function patchDomain(request: APIRequestContext, id: string, attributes: Record<string, unknown>, nodeId?: string): Promise<ApiResult> {
  const data: Record<string, unknown> = { type: DOMAINS, id, attributes };
  if (nodeId !== undefined) {
    data.relationships = { orgNode: { data: { type: 'org-nodes', id: nodeId } } };
  }
  return call(request, admin, 'PATCH', `/api/${DOMAINS}/${encodeURIComponent(id)}`, { data });
}

export function deleteDomain(request: APIRequestContext, id: string, client: Client = admin): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/${DOMAINS}/${encodeURIComponent(id)}`);
}

/** Deletes each domain (204, or 404 when a case already did). */
export async function dropDomains(request: APIRequestContext, ids: readonly string[], client: Client = admin): Promise<void> {
  for (const id of ids) {
    const result = await deleteDomain(request, id, client);
    expect([204, 404], `clean up domain ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
}

export function postCheck(request: APIRequestContext, client: Client, domainId: string): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${CHECKS}`, {
    data: { type: CHECKS, relationships: { domain: { data: { type: DOMAINS, id: domainId } } } },
  });
}

export async function checksOf(request: APIRequestContext, domainId: string, client: Client = admin): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/${CHECKS}?filter[domain][eq]=${encodeURIComponent(domainId)}`);
  expectStatus(result, 200);
  return resourcesOf(result);
}

export interface Proof {
  readonly recordName: string;
  readonly recordType: string;
  readonly recordValue: string;
}

export function proofOf(row: Resource): Proof {
  const verification = row.attributes.verification;
  expect(isRecord(verification), `verification on ${JSON.stringify(row.attributes)}`).toBe(true);
  const v = verification as Record<string, unknown>;
  return { recordName: String(v.recordName), recordType: String(v.recordType), recordValue: String(v.recordValue) };
}

export function certificateOf(row: Resource): Record<string, unknown> {
  return isRecord(row.attributes.certificate) ? row.attributes.certificate : {};
}

// ---------------------------------------------------------------------------------------------
// The DNS stand-in (pebble-challtestsrv's management API).
// ---------------------------------------------------------------------------------------------

async function standIn(path: string, body: Record<string, unknown>): Promise<void> {
  if (dnsStandIn === null) {
    throw new Error(DNS_WAIT);
  }
  const response = await fetch(`${dnsStandIn}${path}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(5000),
  });
  expect(response.status, `DNS stand-in ${path}`).toBe(200);
}

/** Publishes one TXT value at `name` (beside any value already there). */
export function publishTxt(name: string, value: string): Promise<void> {
  return standIn('/set-txt', { host: `${name}.`, value });
}

/** Removes every TXT value at `name`. */
export function clearTxt(name: string): Promise<void> {
  return standIn('/clear-txt', { host: `${name}.` });
}

/** Clears the proof names of `hosts`; best effort, for `finally`. */
export async function clearProofs(names: readonly string[]): Promise<void> {
  if (dnsStandIn === null) {
    return;
  }
  for (const name of names) {
    await clearTxt(name).catch(() => undefined);
  }
}

/**
 * Runs checks until one answers `result`, spacing them past the throttle (spec R11). A `429`
 * (a check of this domain moments ago) is waited out and not counted as a try.
 */
export async function checkUntil(request: APIRequestContext, client: Client, domainId: string, result: string, tries = 6): Promise<Resource> {
  let last: ApiResult | null = null;
  let throttled = 0;
  for (let attempt = 0; attempt < tries; attempt++) {
    last = await postCheck(request, client, domainId);
    if (last.status === 201 && resourceOf(last).attributes.result === result) {
      return resourceOf(last);
    }
    if (last.status === 429 && throttled++ < tries) {
      attempt--;
    }
    await sleep(CHECK_SPACING_MS);
  }
  throw new Error(`no ${result} check for ${domainId}: last ${JSON.stringify(last?.body)}`);
}

/**
 * Adds `host` at `nodeId`, publishes its proof and checks until it is ACTIVE. With EDGE_TLS_URL,
 * also waits until its certificate is ISSUED. Returns the row; its id is in `owned`, its proof
 * name in `proofs`.
 */
export async function activate(
  request: APIRequestContext,
  host: string,
  nodeId: string,
  owned: string[],
  proofs: string[],
  client: Client = admin,
): Promise<Resource> {
  const row = await addDomain(request, host, nodeId, owned, client);
  const proof = proofOf(row);
  proofs.push(proof.recordName);
  await publishTxt(proof.recordName, proof.recordValue);
  await checkUntil(request, client, row.id, 'VERIFIED');
  let now = await domainRow(request, row.id, client);
  expect(now.attributes.status, 'VERIFIED makes the row ACTIVE').toBe('ACTIVE');
  if (edgeTlsUrl !== null) {
    const deadline = Date.now() + CERT_BOUND_MS;
    while (certificateOf(now).status !== 'ISSUED' && Date.now() < deadline) {
      await sleep(1000);
      now = await domainRow(request, row.id, client);
    }
    expect(certificateOf(now).status, `certificate of ${host}: ${JSON.stringify(certificateOf(now))}`).toBe('ISSUED');
  }
  return now;
}

// ---------------------------------------------------------------------------------------------
// Requests for a custom host: its Host header on the plain listener, or its SNI on the TLS one.
// ---------------------------------------------------------------------------------------------

export interface HostAnswer {
  readonly status: number;
  readonly headers: Record<string, string | string[] | undefined>;
  readonly text: string;
  /** The leaf certificate's subject alternative names, on the TLS listener. */
  readonly altNames: string | null;
  readonly authorized: boolean | null;
}

export interface HostRequest {
  readonly host: string;
  readonly path: string;
  readonly method?: 'GET' | 'POST' | 'DELETE';
  readonly token?: string;
  readonly headers?: Record<string, string>;
  readonly body?: string;
  /** `plain`, `tls`, or the default: TLS when EDGE_TLS_URL is set. */
  readonly via?: 'plain' | 'tls';
  /** The SNI to send on the TLS listener; defaults to `host`. */
  readonly servername?: string;
}

/** Sends one request to the edge for `host`, never following a redirect. */
export function hostRequest(spec: HostRequest): Promise<HostAnswer> {
  const tls = spec.via === 'tls' || (spec.via === undefined && edgeTlsUrl !== null);
  const base = tls ? edgeTlsUrl : edgeUrl;
  if (base === null) {
    throw new Error(tls ? TLS_WAIT : 'API_BASE_URL or EDGE_URL is required');
  }
  const target = new URL(base);
  const headers: Record<string, string> = { Host: spec.host, Accept: 'application/vnd.api+json', ...spec.headers };
  if (spec.token !== undefined) {
    headers.Authorization = `Bearer ${spec.token}`;
  }
  const options = {
    method: spec.method ?? 'GET',
    hostname: target.hostname,
    port: target.port === '' ? undefined : Number(target.port),
    path: spec.path,
    headers,
    setHost: false,
    timeout: 15_000,
    // A fresh connection per request: a pooled TLS socket would skip the handshake a case checks.
    agent: false as const,
  };
  return new Promise((resolve, reject) => {
    // Read on `secureConnect`, while the socket is certainly this request's and still open.
    let altNames: string | null = null;
    let authorized: boolean | null = null;
    const done = (response: import('node:http').IncomingMessage): void => {
      const chunks: Buffer[] = [];
      response.on('data', (chunk: Buffer) => chunks.push(chunk));
      response.on('end', () => {
        resolve({
          status: response.statusCode ?? 0,
          headers: response.headers,
          text: Buffer.concat(chunks).toString('utf8'),
          altNames,
          authorized,
        });
      });
    };
    const sent = tls
      ? httpsRequest({ ...options, servername: spec.servername ?? spec.host, rejectUnauthorized: false, ca: testCa ?? undefined }, done)
      : httpRequest(options, done);
    if (tls) {
      sent.on('socket', (socket) => {
        (socket as TLSSocket).once('secureConnect', () => {
          const tlsSocket = socket as TLSSocket;
          altNames = tlsSocket.getPeerCertificate().subjectaltname ?? null;
          authorized = tlsSocket.authorized;
        });
      });
    }
    sent.on('timeout', () => sent.destroy(new Error(`request for ${spec.host}${spec.path} timed out`)));
    sent.on('error', reject);
    if (spec.body !== undefined) {
      sent.write(spec.body);
    }
    sent.end();
  });
}

/**
 * How a TLS handshake for `servername` on the TLS listener ends: `completed`, `refused` (a TLS
 * alert from the edge, as spec R22's `unrecognized_name`), or a thrown error for anything else (a
 * refused connection, a timeout), so a dead listener never passes for a refusal.
 */
export async function handshake(servername: string): Promise<'completed' | 'refused'> {
  try {
    await hostRequest({ host: servername, path: '/ui/shell/host.json', via: 'tls', servername });
    return 'completed';
  } catch (error) {
    const code = String((error as { code?: unknown }).code ?? '');
    const message = String((error as { message?: unknown }).message ?? '');
    if (/^ERR_SSL_/.test(code) || /alert/i.test(message)) {
      return 'refused';
    }
    throw error;
  }
}

export function jsonOf(answer: HostAnswer): Record<string, unknown> {
  try {
    const parsed: unknown = JSON.parse(answer.text);
    return isRecord(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

export function errorCodes(answer: HostAnswer): string[] {
  const errors = jsonOf(answer).errors;
  return Array.isArray(errors) ? errors.filter(isRecord).map((error) => String(error.code)) : [];
}

/** Polls `read` until `accept` holds or `boundMs` passes; returns the last answer. */
export async function eventually<T>(read: () => Promise<T>, accept: (value: T) => boolean, boundMs: number): Promise<T> {
  const deadline = Date.now() + boundMs;
  let last = await read();
  while (!accept(last) && Date.now() < deadline) {
    await sleep(200);
    last = await read();
  }
  return last;
}
