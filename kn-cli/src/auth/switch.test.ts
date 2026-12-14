import { describe, expect, it } from 'vitest';

import { FakePlatform, fakeRuntime, json, jsonApi, SLUG } from '../testing/fakes.ts';
import { browserLogin, cli, storedRecord } from '../testing/seed.ts';

const A = '0190a1b2-0000-7000-8000-00000000000a';
const B = '0190a1b2-0000-7000-8000-00000000000b';
const C = '0190a1b2-0000-7000-8000-00000000000c';
const OTHER = '0190a1b2-0000-7000-8000-0000000000ff';

const TOKEN_PATH = `/auth/${SLUG}/oauth2/token`;

async function signedIn() {
  const platform = new FakePlatform();
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
  expect(await browserLogin(rt)).toBe(0);
  rt.captured.out = '';
  rt.captured.err = '';
  rt.requests.length = 0;
  return { platform, rt };
}

/** The switch requests the CLI sent: each token request's form. */
function tokenForms(rt: ReturnType<typeof fakeRuntime>): URLSearchParams[] {
  return rt.requests.filter((r) => new URL(r.url).pathname === TOKEN_PATH).map((r) => new URLSearchParams(r.body));
}

/** A token endpoint that answers a switch (a refresh with `org_assignment`) with `error`. */
function refuseSwitch(platform: FakePlatform, error: string): void {
  platform.extra = async (request) => {
    if (new URL(request.url).pathname === TOKEN_PATH) {
      const form = new URLSearchParams(await request.clone().text());
      if (form.get('org_assignment') !== null) return json({ error }, 400);
    }
    return new Response(null, { status: 599 });
  };
}

describe('kelta auth switch (kn-dev spec p9/13 R22, R23)', () => {
  it('lists in the served order', async () => {
    const { platform, rt } = await signedIn();
    // The served order (A5) is not sorted by id or name: the CLI keeps it as served.
    platform.extra = (request) => {
      const path = new URL(request.url).pathname;
      if (path === `/${SLUG}/api/me`) {
        return jsonApi({
          data: {
            type: 'principals',
            id: 'u1',
            relationships: {
              orgAssignment: { data: { type: 'org-assignments', id: B } },
              orgNode: { data: { type: 'org-nodes', id: 'n-b' } },
            },
          },
        });
      }
      if (path === `/${SLUG}/api/me/org-assignments`) {
        const row = (id: string, node: string, profile: string) => ({
          type: 'org-assignments',
          id,
          relationships: {
            orgNode: { data: { type: 'org-nodes', id: node } },
            profile: { data: { type: 'profiles', id: profile } },
          },
        });
        return jsonApi({
          data: [row(C, 'n-c', 'p1'), row(A, 'n-a', 'p2'), row(B, 'n-b', 'p1')],
          included: [
            { type: 'org-nodes', id: 'n-c', attributes: { name: 'Zeta Clinic', nodeType: 'site' } },
            { type: 'org-nodes', id: 'n-a', attributes: { name: 'Acme', nodeType: 'root' } },
            { type: 'org-nodes', id: 'n-b', attributes: { name: 'North', nodeType: 'region' } },
            { type: 'profiles', id: 'p1', attributes: { name: 'Admin' } },
            { type: 'profiles', id: 'p2', attributes: { name: 'Viewer' } },
          ],
        });
      }
      return new Response(null, { status: 599 });
    };
    expect(await cli(rt, ['auth', 'switch'])).toBe(0);
    const lines = rt.captured.out.trimEnd().split('\n');
    expect(lines).toHaveLength(4);
    expect(lines[0]).toMatch(/ID\s+NODE\s+TYPE\s+PROFILE/);
    expect(lines[1]).toMatch(new RegExp(`^\\s+${C}\\s+Zeta Clinic\\s+site\\s+Admin$`));
    expect(lines[2]).toMatch(new RegExp(`^\\s+${A}\\s+Acme\\s+root\\s+Viewer$`));
    expect(lines[3]).toMatch(new RegExp(`^\\*\\s+${B}\\s+North\\s+region\\s+Admin$`));
    const listed = rt.requests.find((r) => new URL(r.url).pathname === `/${SLUG}/api/me/org-assignments`);
    expect(new URL(listed?.url ?? '').searchParams.get('include')).toBe('orgNode,profile');
    // Listing sends nothing to the token endpoint.
    expect(tokenForms(rt)).toHaveLength(0);

    rt.captured.out = '';
    expect(await cli(rt, ['auth', 'switch', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out).map((row: { id: string; active: boolean }) => [row.id, row.active])).toEqual([
      [C, false],
      [A, false],
      [B, true],
    ]);
  });

  it('switches and stores', async () => {
    const { platform, rt } = await signedIn();
    const before = storedRecord(rt);
    expect(await cli(rt, ['auth', 'switch', A, '--output', 'json'])).toBe(0);
    const [form, ...more] = tokenForms(rt);
    expect(more).toHaveLength(0);
    expect(form?.get('grant_type')).toBe('refresh_token');
    expect(form?.get('refresh_token')).toBe(before?.refreshToken);
    // R23: the one id sent is the one the user gave; no node id, nothing else.
    expect(form?.get('org_assignment')).toBe(A);
    expect([...(form?.keys() ?? [])].sort()).toEqual(['client_id', 'grant_type', 'org_assignment', 'refresh_token']);
    expect(platform.refreshCount).toBe(1);
    const after = storedRecord(rt);
    expect(after?.refreshToken).not.toBe(before?.refreshToken);
    expect(after?.accessToken).not.toBe(before?.accessToken);
    expect(JSON.parse(rt.captured.out)).toMatchObject({ orgAssignment: A });
    // The stored answer is the session: the next request uses it.
    expect(await cli(rt, ['api', 'GET', '/api/me'])).toBe(0);
    expect(platform.refreshCount).toBe(1);
  });

  it('a malformed id is refused before any request', async () => {
    const { rt } = await signedIn();
    expect(await cli(rt, ['auth', 'switch', 'north-region'])).toBe(2);
    expect(rt.requests).toHaveLength(0);
  });

  it('invalid target exits 2', async () => {
    const { platform, rt } = await signedIn();
    refuseSwitch(platform, 'invalid_target');
    const before = storedRecord(rt);
    expect(await cli(rt, ['auth', 'switch', OTHER, '--output', 'json'])).toBe(2);
    const [error] = JSON.parse(rt.captured.err).errors;
    expect(error.code).toBe('ASSIGNMENT_NOT_LIVE');
    expect(error.detail).toContain('not one of your live assignments');
    expect(storedRecord(rt)).toEqual(before);
  });

  it('step-up names login --select-account', async () => {
    const { platform, rt } = await signedIn();
    refuseSwitch(platform, 'insufficient_user_authentication');
    const before = storedRecord(rt);
    expect(await cli(rt, ['auth', 'switch', A, '--output', 'json'])).toBe(2);
    const [error] = JSON.parse(rt.captured.err).errors;
    expect(error.code).toBe('STEP_UP_REQUIRED');
    expect(error.detail).toContain('kelta auth login');
    expect(error.detail).toContain('--select-account');
    expect(storedRecord(rt)).toEqual(before);
  });

  it('invalid grant ends the stored session', async () => {
    const { platform, rt } = await signedIn();
    for (const family of platform.families.values()) family.live = false;
    expect(await cli(rt, ['auth', 'switch', A, '--output', 'json'])).toBe(3);
    expect(JSON.parse(rt.captured.err).errors[0].code).toBe('SESSION_ENDED');
    expect(storedRecord(rt)).toBeNull();
  });

  it('a token profile cannot switch', async () => {
    const platform = new FakePlatform();
    platform.pats.set('k', { id: 'pat1', token: 'kpat_abc' });
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    rt.stdin = 'kpat_abc\n';
    expect(await cli(rt, ['auth', 'login', '--base-url', `https://kelta.example/${SLUG}`, '--with-token'])).toBe(0);
    rt.requests.length = 0;
    expect(await cli(rt, ['auth', 'switch', A])).toBe(3);
    expect(tokenForms(rt)).toHaveLength(0);
  });
});
