/**
 * P1.01 — health and info endpoints (spec: kn-dev/specs/p1/01-workspace-skeleton.md).
 *
 * Draft for kn-acceptance `platform/`. Black-box: HTTP only, no DB or log reads.
 * Status: not yet run. See README.md in this folder for how to run it on each stack.
 *
 * Environment:
 *   HEALTH_TARGETS         required. Comma-separated name=url pairs, one per listener to probe,
 *                          e.g. "core=http://kn-core:8080". Names are free-form labels.
 *   HEALTH_BEARER_TOKEN    optional. A valid access token; the token cases skip without it.
 *   HEALTH_DETAILS_EXEMPT  optional. Target names allowed to show component details (R5).
 *   ACTUATOR_OPEN_EXEMPT   optional. Target names allowed to serve other actuator paths
 *                          anonymously (R7).
 *   INFO_PRIVATE_EXEMPT    optional. Target names allowed to keep /actuator/info private (R9).
 *   STACK                  "today" (default) or "kn". "kn" runs the new-stack-only cases and
 *                          ignores the three *_EXEMPT lists.
 */
import { test, expect, type APIResponse } from '@playwright/test';

interface Target {
  readonly name: string;
  readonly baseURL: string;
}

const STACK = process.env.STACK === 'kn' ? 'kn' : 'today';
const TOKEN = process.env.HEALTH_BEARER_TOKEN ?? '';

const HEALTH_PATHS = [
  '/actuator/health',
  '/actuator/health/liveness',
  '/actuator/health/readiness',
] as const;

/** Actuator paths that must never answer 2xx to an anonymous caller. */
const PRIVATE_ACTUATOR_PATHS = [
  '/actuator/metrics',
  '/actuator/prometheus',
  '/actuator/env',
  '/actuator/beans',
  '/actuator/configprops',
  '/actuator/loggers',
  '/actuator/mappings',
  '/actuator/threaddump',
  '/actuator/heapdump',
] as const;

/** Substrings that reveal internals if they appear in a health body. */
const LEAK_MARKERS = ['jdbc:', 'postgres://', 'postgresql://', 'nats://', 'redis://', 'http://', 'https://', 'Exception'] as const;

function parseTargets(raw: string | undefined): Target[] {
  if (raw === undefined || raw.trim() === '') {
    throw new Error('HEALTH_TARGETS is required, e.g. "core=http://kn-core:8080"');
  }
  return raw.split(',').map((pair) => {
    const index = pair.indexOf('=');
    if (index <= 0 || index === pair.length - 1) {
      throw new Error(`HEALTH_TARGETS entry "${pair}" is not name=url`);
    }
    const name = pair.slice(0, index).trim();
    const baseURL = pair.slice(index + 1).trim().replace(/\/+$/, '');
    return { name, baseURL };
  });
}

function nameSet(raw: string | undefined): ReadonlySet<string> {
  if (STACK === 'kn' || raw === undefined) {
    return new Set();
  }
  return new Set(raw.split(',').map((s) => s.trim()).filter((s) => s !== ''));
}

const TARGETS = parseTargets(process.env.HEALTH_TARGETS);
const DETAILS_EXEMPT = nameSet(process.env.HEALTH_DETAILS_EXEMPT);
const ACTUATOR_OPEN_EXEMPT = nameSet(process.env.ACTUATOR_OPEN_EXEMPT);
const INFO_PRIVATE_EXEMPT = nameSet(process.env.INFO_PRIVATE_EXEMPT);

const JSON_ACCEPT = { Accept: 'application/json' } as const;

async function jsonBody(response: APIResponse): Promise<Record<string, unknown>> {
  const body: unknown = await response.json();
  expect(typeof body === 'object' && body !== null && !Array.isArray(body), 'body is a JSON object').toBe(true);
  return body as Record<string, unknown>;
}

function expectNoDetails(body: Record<string, unknown>, raw: string): void {
  for (const key of Object.keys(body)) {
    expect(['status', 'groups'], `unexpected key "${key}" in health body`).toContain(key);
  }
  for (const marker of LEAK_MARKERS) {
    expect(raw, `health body contains "${marker}"`).not.toContain(marker);
  }
}

for (const target of TARGETS) {
  test.describe(`health on ${target.name}`, () => {
    test('liveness answers 200 UP', async ({ request }) => {
      const response = await request.get(`${target.baseURL}/actuator/health/liveness`, { headers: JSON_ACCEPT });
      expect(response.status()).toBe(200);
      expect((await jsonBody(response)).status).toBe('UP');
    });

    test('readiness answers 200 UP on a started stack', async ({ request }) => {
      const response = await request.get(`${target.baseURL}/actuator/health/readiness`, { headers: JSON_ACCEPT });
      expect(response.status()).toBe(200);
      expect((await jsonBody(response)).status).toBe('UP');
    });

    test('aggregate health has status and both groups', async ({ request }) => {
      const response = await request.get(`${target.baseURL}/actuator/health`, { headers: JSON_ACCEPT });
      expect(response.status(), 'the stack under test must be fully healthy').toBe(200);
      const body = await jsonBody(response);
      expect(body.status).toBe('UP');
      expect(body.groups).toEqual(expect.arrayContaining(['liveness', 'readiness']));
    });

    test('anonymous health carries no component details', async ({ request }) => {
      test.skip(DETAILS_EXEMPT.has(target.name), `${target.name} is exempt on today's stack (spec 01 C12)`);
      for (const path of HEALTH_PATHS) {
        const response = await request.get(`${target.baseURL}${path}`, { headers: JSON_ACCEPT });
        const raw = await response.text();
        expectNoDetails(await jsonBody(response), raw);
      }
    });

    test('health answers 2xx with a bearer token', async ({ request }) => {
      test.skip(TOKEN === '', 'HEALTH_BEARER_TOKEN not set');
      for (const path of ['/actuator/health/liveness', '/actuator/health/readiness']) {
        const response = await request.get(`${target.baseURL}${path}`, {
          headers: { ...JSON_ACCEPT, Authorization: `Bearer ${TOKEN}` },
          maxRedirects: 0,
        });
        expect(response.status(), `${path} with a token`).toBeGreaterThanOrEqual(200);
        expect(response.status(), `${path} with a token`).toBeLessThan(300);
      }
    });

    test('token does not reveal details', async ({ request }) => {
      test.skip(STACK !== 'kn', 'new-stack only (spec 01 C12)');
      test.skip(TOKEN === '', 'HEALTH_BEARER_TOKEN not set');
      for (const path of HEALTH_PATHS) {
        const response = await request.get(`${target.baseURL}${path}`, {
          headers: { ...JSON_ACCEPT, Authorization: `Bearer ${TOKEN}` },
        });
        const raw = await response.text();
        expectNoDetails(await jsonBody(response), raw);
      }
    });

    test('other actuator endpoints are not public', async ({ request }) => {
      test.skip(ACTUATOR_OPEN_EXEMPT.has(target.name), `${target.name} is exempt on today's stack (spec 01 C13)`);
      for (const path of PRIVATE_ACTUATOR_PATHS) {
        const response = await request.get(`${target.baseURL}${path}`, { maxRedirects: 0 });
        const status = response.status();
        expect(status >= 200 && status < 300, `${path} answered ${status} without a token`).toBe(false);
        if (STACK === 'kn') {
          expect(status, `${path} is not served at all on the new stack`).toBe(404);
        }
      }
    });

    test('unknown health group answers 404', async ({ request }) => {
      const response = await request.get(`${target.baseURL}/actuator/health/p1-unknown-group`, { maxRedirects: 0 });
      expect(response.status()).toBe(404);
    });

    test('info is public JSON', async ({ request }) => {
      test.skip(INFO_PRIVATE_EXEMPT.has(target.name), `${target.name} is exempt on today's stack (spec 01 C15)`);
      const response = await request.get(`${target.baseURL}/actuator/info`, { headers: JSON_ACCEPT, maxRedirects: 0 });
      expect(response.status()).toBe(200);
      const body = await jsonBody(response);
      if (STACK === 'kn') {
        const build = body.build as Record<string, unknown> | undefined;
        expect(typeof build?.name).toBe('string');
        expect(typeof build?.version).toBe('string');
      }
    });

    test('health is JSON', async ({ request }) => {
      const asked = await request.get(`${target.baseURL}/actuator/health/liveness`, { headers: JSON_ACCEPT });
      expect(asked.headers()['content-type'] ?? '').toMatch(/^application\/json/);
      if (STACK === 'kn') {
        const plain = await request.get(`${target.baseURL}/actuator/health/liveness`, { headers: { Accept: '*/*' } });
        expect(plain.headers()['content-type'] ?? '').toMatch(/^application\/json/);
      }
    });
  });
}
