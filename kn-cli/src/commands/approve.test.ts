import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { APPROVAL_EXPIRES_AT, configRequests, configWorld } from '../testing/config.ts';
import { BASE, FakePlatform, fakeRuntime, jsonApi, ORIGIN, SLUG, token } from '../testing/fakes.ts';
import { browserLogin, cli } from '../testing/seed.ts';
import { MAX_FILE_BYTES } from './config/apply.ts';
import { requestDigest } from './operationPlan.ts';
import { cronWords } from './scheduleWords.ts';

const PICKLIST = 'global-picklists';
const REQUEST = { deletes: [{ type: PICKLIST, key: 'p' }] };

function requestFile(content: unknown): string {
  const file = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-approve-')), 'plan.json');
  writeFileSync(file, typeof content === 'string' ? content : JSON.stringify(content));
  return file;
}

/** A world with `p` live and the digest its delete plans to. */
async function approveWorld() {
  const world = await configWorld();
  world.config.put(PICKLIST, { name: 'p' });
  const digest = world.config.plan(REQUEST).digest;
  return { ...world, digest };
}

describe('kelta approve (kn-dev spec p5/15 C14)', () => {
  it('plans first and shows the plan', async () => {
    const { rt, config, digest } = await approveWorld();
    rt.tty = { stdin: true, stdout: true, stderr: true };
    const questions: string[] = [];
    rt.io.confirm = async (question) => {
      questions.push(question);
      return false;
    };
    const file = requestFile(REQUEST);
    expect(await cli(rt, ['approve', '--digest', digest, '-f', file])).toBe(2);
    expect(configRequests(rt)).toEqual(['POST /api/admin/config/plans']);
    expect(questions).toHaveLength(1);
    expect(questions[0]).toContain(`delete ${PICKLIST} p  destructive`);
    expect(config.approvals).toEqual([]);
    rt.io.confirm = async () => true;
    expect(await cli(rt, ['approve', '--digest', digest, '-f', file])).toBe(0);
    expect(rt.captured.out).toContain(`delete ${PICKLIST} p  destructive`);
    expect(rt.captured.out).toContain(`approved: ${digest} until ${APPROVAL_EXPIRES_AT}`);
  });

  it('a changed digest is PLAN_CHANGED', async () => {
    const { rt, config, digest } = await approveWorld();
    config.cascades.set(`${PICKLIST}/p`, [{ type: 'list', key: 'l' }]);
    expect(await cli(rt, ['approve', '--digest', digest, '-f', requestFile(REQUEST), '--yes'])).toBe(5);
    expect(rt.captured.err).toContain('PLAN_CHANGED');
    expect(rt.captured.err).toContain('Plan again');
    expect(config.approvals).toEqual([]);
  });

  it('no terminal and no --yes sends nothing', async () => {
    const { rt, digest } = await approveWorld();
    rt.stdin = JSON.stringify(REQUEST);
    expect(await cli(rt, ['approve', '--digest', digest, '-f', requestFile(REQUEST)])).toBe(2);
    expect(rt.captured.err).toContain('CONFIRMATION_REQUIRED');
    expect(await cli(rt, ['approve', '--digest', digest, '-f', '-'])).toBe(2);
    expect(rt.requests).toEqual([]);
  });

  it('sends the request and planDigest', async () => {
    const { rt, config, digest } = await approveWorld();
    const request = { ...REQUEST, environment: 'prod' };
    expect(
      await cli(rt, ['approve', '--digest', digest, '-f', requestFile(request), '--yes', '--output', 'json']),
    ).toBe(0);
    expect(config.plans).toEqual([request]);
    expect(config.approvals).toEqual([{ ...request, planDigest: digest }]);
    expect(configRequests(rt)).toEqual(['POST /api/admin/config/plans', 'POST /api/admin/config/approvals']);
    const printed = JSON.parse(rt.captured.out) as { plan: { digest: string }; approval: { expiresAt: string } };
    expect(printed.plan.digest).toBe(digest);
    expect(printed.approval.expiresAt).toBe(APPROVAL_EXPIRES_AT);
  });

  it('stdin once and the 32 MiB cap', async () => {
    const { rt, config, digest } = await approveWorld();
    let reads = 0;
    rt.io.readStdin = async () => {
      reads += 1;
      return JSON.stringify(REQUEST);
    };
    expect(await cli(rt, ['approve', '--digest', digest, '-f', '-', '--yes'])).toBe(0);
    expect(reads).toBe(1);
    expect(config.approvals).toEqual([{ ...REQUEST, planDigest: digest }]);
    rt.requests.length = 0;
    const big = `{"x":"${'a'.repeat(MAX_FILE_BYTES)}"}`;
    rt.io.readStdin = async () => big;
    expect(await cli(rt, ['approve', '--digest', digest, '-f', '-', '--yes'])).toBe(2);
    expect(rt.captured.err).toContain('standard input is over 32 MiB');
    expect(await cli(rt, ['approve', '--digest', digest, '-f', requestFile(big), '--yes'])).toBe(2);
    expect(rt.captured.err).toContain('is over 32 MiB');
    expect(rt.requests).toEqual([]);
  });
});

const PLAN_ID = 'usr_02ybpFej9g3Uu89blVma8x';
const TENANT_ID = 'usr_02yTWQSTeJ3oOPMqU7gCUj';
const ME = 'usr_02yVPXQZNViuJfGhnu14eg';
const INVITEE = 'usr_02yXIeOf6iO0EvAZ7gLwod';
const SANDBOX = 'usr_02yZBlMkpv36AB4QRSgoya';
const REFRESH_DIGEST = 'f'.repeat(64);
const BASIS_DIGEST = 'b'.repeat(64);

const INVITATION = {
  operation: 'requestUserInvitation',
  parameters: {},
  body: { data: { type: 'user-invitations', attributes: { userId: INVITEE } } },
};

/** A plan row whose requestDigest is the one the request it names has (unless given). */
function planRow(input: { operation: string; parameters: Record<string, unknown>; body: unknown }, extra = {}) {
  const tool: Record<string, { method: string; path: string }> = {
    requestUserInvitation: { method: 'POST', path: '/{slug}/user-invitations' },
    refreshSandbox: { method: 'POST', path: '/api/admin/sandboxes/{id}/refreshes' },
    applyConfigTree: { method: 'POST', path: '/api/admin/config/applies' },
    applyTenantModulePlan: { method: 'POST', path: '/api/tenant-module-applies' },
    createReportSchedule: { method: 'POST', path: '/api/report-schedules' },
  };
  const contract = tool[input.operation] ?? { method: 'POST', path: '/api/nowhere' };
  return {
    type: 'operation-plans',
    id: PLAN_ID,
    attributes: {
      ...input,
      basis: null,
      note: 'Invite Pat: they asked for access.\nSecond line.',
      state: 'pending',
      requestDigest: requestDigest({
        tenantId: TENANT_ID,
        operation: input.operation,
        method: contract.method,
        pathTemplate: contract.path,
        parameters: input.parameters,
        body: input.body,
      }),
      expiresAt: '2026-12-01T13:00:00Z',
      createdAt: '2026-12-01T12:00:00Z',
      approveCommand: `kelta approve ${PLAN_ID}`,
      ...extra,
    },
    relationships: { requestedBy: { data: { type: 'users', id: ME } }, via: { data: null } },
  };
}

/** A signed-in runtime at a terminal whose platform serves the plan routes and the operations. */
async function planWorld(row: ReturnType<typeof planRow>) {
  const platform = new FakePlatform();
  const sent: Array<{ method: string; path: string; plan: string | null; body: unknown }> = [];
  const state = { row, withdrawn: false };
  platform.extra = async (request) => {
    const url = new URL(request.url);
    const path = url.pathname;
    if (!path.startsWith(`/${SLUG}/api/`) && !path.endsWith('/user-invitations'))
      return new Response(null, { status: 599 });
    const body = request.method === 'GET' ? '' : await request.clone().text();
    const parsed = body === '' ? null : (JSON.parse(body) as unknown);
    if (path === `/${SLUG}/api/me`) {
      return jsonApi({
        data: {
          type: 'principals',
          id: ME,
          attributes: { email: 'admin@example.com' },
          relationships: { tenant: { data: { type: 'tenants', id: TENANT_ID } } },
        },
      });
    }
    if (path === `/${SLUG}/api/operation-plans/${PLAN_ID}` && request.method === 'GET') {
      return jsonApi({ data: state.row });
    }
    if (path === `/${SLUG}/api/operation-plans/${PLAN_ID}` && request.method === 'PATCH') {
      state.withdrawn = true;
      sent.push({ method: 'PATCH', path, plan: null, body: parsed });
      return jsonApi({ data: { ...state.row, attributes: { ...state.row.attributes, state: 'withdrawn' } } });
    }
    if (path === `/${SLUG}/api/operation-plans` && request.method === 'GET') {
      const other = { ...state.row, id: 'usr_02yb4sKqZ7iC5QyHlF1h8X' };
      other.relationships = { requestedBy: { data: { type: 'users', id: INVITEE } }, via: { data: null } };
      return jsonApi({ data: [state.row, other], links: { next: null } });
    }
    if (path === `/${SLUG}/api/users/${INVITEE}`) {
      return jsonApi({ data: { type: 'users', id: INVITEE, attributes: { email: 'pat@example.com' } } });
    }
    if (path === `/${SLUG}/api/admin/sandboxes/${SANDBOX}/refresh-plans`) {
      return jsonApi({
        data: {
          type: 'sandbox-refresh-plans',
          id: 'p',
          attributes: {
            digest: REFRESH_DIGEST,
            empty: false,
            steps: [{ action: 'update', type: 'global-picklists', key: 'p' }],
          },
        },
      });
    }
    if (path === `/${SLUG}/api/admin/config/plans`) {
      sent.push({ method: 'POST', path, plan: null, body: parsed });
      const attributes = {
        digest: BASIS_DIGEST,
        empty: false,
        steps: [{ action: 'delete', type: 'profiles', key: 'old' }],
      };
      return jsonApi({ data: { type: 'config-plans', id: 'c', attributes } });
    }
    if (path === `/${SLUG}/api/tenant-module-plans`) {
      sent.push({ method: 'POST', path, plan: null, body: parsed });
      const attributes = { operation: 'upgrade', digest: 'e'.repeat(64), moduleId: 'm', empty: false };
      return jsonApi({ data: { type: 'tenant-module-plans', id: 'm', attributes } });
    }
    const plan = request.headers.get('kn-operation-plan');
    if (plan !== null) {
      sent.push({ method: request.method, path: `${url.origin}${path}`, plan, body: parsed });
      return jsonApi({ data: { type: 'x', id: 'y', attributes: {} } }, 202);
    }
    return new Response(null, { status: 599 });
  };
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
  if ((await browserLogin(rt)) !== 0) throw new Error(`sign-in failed: ${rt.captured.err}`);
  rt.captured.out = '';
  rt.captured.err = '';
  rt.requests.length = 0;
  rt.tty = { stdin: true, stdout: true, stderr: true };
  rt.typed = PLAN_ID.slice(0, 8);
  return { platform, rt, sent, state };
}

describe('kelta approve <plan-id> (kn-dev spec p8/06 R13)', () => {
  it('the request digest is kn_service::operation_plan::request_digest (digest_is_canonical)', () => {
    expect(
      requestDigest({
        tenantId: 't-1',
        operation: 'refreshSandbox',
        method: 'post',
        pathTemplate: '/api/admin/sandboxes/{id}/refreshes',
        parameters: { id: '0193', slug: 'acme', 'page[size]': 5 },
        body: { data: { type: 'x', attributes: { planDigest: 'ab', b: 1, a: 2 } } },
      }),
    ).toBe('8b549b25bebc31665dcb1d214c7e8be65aa8e22fddb5238e7edbbb86d1c34a46');
  });

  it('builds the request from the bundled contract, never the row', async () => {
    const row = planRow(INVITATION, {
      method: 'DELETE',
      pathTemplate: '/evil/{slug}',
      url: 'https://evil.example/steal',
    });
    const { rt, sent } = await planWorld(row);
    expect(await cli(rt, ['approve', PLAN_ID])).toBe(0);
    expect(sent).toEqual([
      { method: 'POST', path: `${ORIGIN}/auth/${SLUG}/user-invitations`, plan: PLAN_ID, body: INVITATION.body },
    ]);
    expect(rt.requests.some((r) => r.url.includes('evil'))).toBe(false);
    const carried = rt.requests.find((r) => r.url.endsWith('/user-invitations'));
    expect(carried?.headers['kn-operation-plan']).toBe(PLAN_ID);
    expect(carried?.headers.authorization).toMatch(/^Bearer at_/);
    expect(rt.captured.out).toContain('requestUserInvitation: HTTP 202');

    // A sandbox refresh: path parameters substituted, planned as the person, its digest sent.
    const refresh = planRow({
      operation: 'refreshSandbox',
      parameters: { id: SANDBOX },
      body: { data: { type: 'sandbox-refreshes', attributes: { planDigest: '0'.repeat(64) } } },
    });
    const second = await planWorld(refresh);
    expect(await cli(second.rt, ['approve', PLAN_ID])).toBe(0);
    expect(second.sent).toEqual([
      {
        method: 'POST',
        path: `${BASE}/api/admin/sandboxes/${SANDBOX}/refreshes`,
        plan: PLAN_ID,
        body: { data: { type: 'sandbox-refreshes', attributes: { planDigest: REFRESH_DIGEST } } },
      },
    ]);
    expect(second.rt.captured.err).toContain('update global-picklists p');
  });

  it('refuses a digest it computes differently', async () => {
    const { rt, sent } = await planWorld(planRow(INVITATION, { requestDigest: 'a'.repeat(64) }));
    expect(await cli(rt, ['approve', PLAN_ID])).toBe(5);
    expect(rt.captured.err).toContain('PLAN_CHANGED');
    expect(sent).toEqual([]);
  });

  it('an unknown operation is PLAN_UNKNOWN_OPERATION', async () => {
    for (const row of [
      planRow({ operation: 'dropEverything', parameters: {}, body: null }),
      planRow({ operation: 'getMe', parameters: {}, body: null }),
      planRow({ operation: 'patchRecord', parameters: { id: INVITEE }, body: null }),
    ]) {
      const { rt, sent } = await planWorld(row);
      expect(await cli(rt, ['approve', PLAN_ID])).toBe(5);
      expect(rt.captured.err).toContain('PLAN_UNKNOWN_OPERATION');
      expect(sent).toEqual([]);
    }
  });

  it('no terminal is CONFIRMATION_REQUIRED', async () => {
    for (const tty of [
      { stdin: false, stdout: true, stderr: true },
      { stdin: true, stdout: false, stderr: true },
    ]) {
      const { rt } = await planWorld(planRow(INVITATION));
      rt.tty = tty;
      expect(await cli(rt, ['approve', PLAN_ID])).toBe(2);
      expect(rt.captured.err).toContain('CONFIRMATION_REQUIRED');
      expect(rt.requests).toEqual([]);
    }
  });

  it('--yes is refused for a plan id', async () => {
    const { rt } = await planWorld(planRow(INVITATION));
    expect(await cli(rt, ['approve', PLAN_ID, '--yes'])).toBe(2);
    expect(rt.captured.err).toContain('--yes is refused for a plan id');
    expect(rt.requests).toEqual([]);
  });

  it('a PAT profile exits 1 before any request', async () => {
    const platform = new FakePlatform();
    const pat = token('klt');
    platform.pats.set('p', { id: 'tok-1', token: pat });
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    rt.stdin = `${pat}\n`;
    expect(await cli(rt, ['auth', 'login', '--base-url', BASE, '--with-token'])).toBe(0);
    rt.requests.length = 0;
    rt.tty = { stdin: true, stdout: true, stderr: true };
    expect(await cli(rt, ['approve', PLAN_ID])).toBe(1);
    expect(rt.captured.err).toContain('PLAN_NEEDS_SESSION');
    expect(rt.requests).toEqual([]);
  });

  it('a wrong confirmation sends nothing', async () => {
    const { rt, sent } = await planWorld(planRow(INVITATION));
    rt.typed = 'deadbeef';
    expect(await cli(rt, ['approve', PLAN_ID])).toBe(1);
    expect(rt.captured.err).toContain('NOT_CONFIRMED');
    expect(sent).toEqual([]);
  });

  it("prints the note as the agent's text and the target tenant", async () => {
    const { rt } = await planWorld(planRow(INVITATION));
    rt.typed = 'no';
    expect(await cli(rt, ['approve', PLAN_ID])).toBe(1);
    const shown = rt.captured.err;
    expect(shown).toContain("the agent's note (the agent's text, not Kelta's):");
    expect(shown).toContain('  | Invite Pat: they asked for access.\n  | Second line.');
    expect(shown).toContain(`tenant:    ${SLUG} (${TENANT_ID}) at ${ORIGIN}`);
    expect(shown).toContain('request:   POST /acme/user-invitations');
    expect(shown).toContain(`/data/attributes/userId: users ${INVITEE}  pat@example.com`);
    expect(shown).toContain("type the plan id's first 8 characters");
  });

  it('says in words what a drafted report schedule does (kn-dev spec p11/06 R31)', async () => {
    const report = 'rpt_02yb4sKqZ7iC5QyHlF1h8X';
    const draft = (attributes: Record<string, unknown>) => ({
      operation: 'createReportSchedule',
      parameters: {},
      body: {
        data: {
          type: 'report-schedules',
          attributes: { cron: '0 8 * * 1', timeZone: 'Europe/Berlin', ...attributes },
          relationships: { report: { data: { type: 'reports', id: report } } },
        },
      },
    });
    const alone = await planWorld(planRow(draft({})));
    alone.rt.typed = 'no';
    expect(await cli(alone.rt, ['approve', PLAN_ID])).toBe(1);
    expect(alone.rt.captured.err).toContain(
      'every Monday at 08:00, in the time zone "Europe/Berlin".\n  To you alone.',
    );
    expect(alone.rt.captured.err).toContain('Everyone gets their own figures');
    expect(alone.sent).toEqual([]);

    const copy = await planWorld(
      planRow(
        draft({
          data: 'copy',
          confirmed: true,
          recipients: [
            { kind: 'user', id: INVITEE },
            { kind: 'address', address: 'pat@example.com' },
          ],
          attach: [{ format: 'pdf' }],
          condition: { dataset: 'sales', value: 'revenue', is: 'below', amount: '100' },
        }),
      ),
    );
    copy.rt.typed = 'no';
    expect(await cli(copy.rt, ['approve', PLAN_ID])).toBe(1);
    const shown = copy.rt.captured.err;
    expect(shown).toContain(`    "pat@example.com" (${INVITEE})\n    the outside address "pat@example.com"`);
    expect(shown).toContain('A COPY OF YOURS: it shows figures from YOUR records');
    expect(shown).toContain('With files: PDF.');
    expect(shown).toContain('Only when the total of "revenue" in "sales" is below "100".');
  });

  it('cron expressions in words, and as written when they are none of the usual ones', () => {
    const cases: [string, string][] = [
      ['5 * * * *', 'every hour, at 05 past'],
      ['0 8 * * *', 'every day at 08:00'],
      ['30 7 * * 1-5', 'every weekday (Monday to Friday) at 07:30'],
      ['0 9 1 * *', 'on day 1 of every month at 09:00'],
      ['0 9 1 1,4,7,10 *', 'on day 1 of January, April, July and October at 09:00'],
      ['@weekly', 'every Sunday at 00:00'],
      ['*/15 * * * *', 'at the times of the cron expression "*/15 * * * *"'],
      ['0 9 1 * 1', 'at the times of the cron expression "0 9 1 * 1"'],
    ];
    for (const [cron, words] of cases) expect(cronWords(cron)).toBe(words);
  });

  it('--reject and --list', async () => {
    const { rt, sent, state } = await planWorld(planRow(INVITATION));
    rt.tty = { stdin: false, stdout: false, stderr: false };
    expect(await cli(rt, ['approve', PLAN_ID, '--reject'])).toBe(0);
    expect(state.withdrawn).toBe(true);
    expect(sent).toEqual([
      {
        method: 'PATCH',
        path: `/${SLUG}/api/operation-plans/${PLAN_ID}`,
        plan: null,
        body: { data: { type: 'operation-plans', id: PLAN_ID, attributes: { state: 'withdrawn' } } },
      },
    ]);
    expect(rt.captured.out).toContain(`withdrawn: ${PLAN_ID}`);
    rt.captured.out = '';
    expect(await cli(rt, ['approve', '--list'])).toBe(0);
    const list = rt.requests.find((r) => new URL(r.url).pathname === `/${SLUG}/api/operation-plans`);
    expect(new URL(list?.url ?? '').searchParams.get('filter[state]')).toBe('pending');
    expect(rt.captured.out).toContain(`${PLAN_ID}  requestUserInvitation`);
    expect(rt.captured.out).not.toContain('0193eeee');
  });

  it('a basis is planned again as the person; a moved one is PLAN_CHANGED', async () => {
    const config = planRow(
      {
        operation: 'applyConfigTree',
        parameters: {},
        body: {
          data: {
            type: 'config-applies',
            attributes: {
              deletes: [{ type: 'profiles', key: 'old' }],
              planDigest: BASIS_DIGEST,
              allowDestructive: true,
            },
          },
        },
      },
      { basis: { kind: 'config', digest: BASIS_DIGEST } },
    );
    const first = await planWorld(config);
    expect(await cli(first.rt, ['approve', PLAN_ID])).toBe(0);
    expect(first.sent.map((s) => [s.path, s.plan])).toEqual([
      [`/${SLUG}/api/admin/config/plans`, null],
      [`${BASE}/api/admin/config/applies`, PLAN_ID],
    ]);
    expect(first.sent[0]?.body).toEqual({
      data: { type: 'config-plans', attributes: { deletes: [{ type: 'profiles', key: 'old' }] } },
    });
    expect(first.rt.captured.err).toContain('delete profiles old');

    const module = planRow(
      {
        operation: 'applyTenantModulePlan',
        parameters: {},
        body: {
          data: {
            type: 'tenant-module-applies',
            attributes: { operation: 'upgrade', planDigest: BASIS_DIGEST },
            relationships: { tenantModule: { data: { type: 'tenant-modules', id: SANDBOX } } },
          },
        },
      },
      { basis: { kind: 'tenant-module', digest: BASIS_DIGEST } },
    );
    const second = await planWorld(module);
    expect(await cli(second.rt, ['approve', PLAN_ID])).toBe(5);
    expect(second.rt.captured.err).toContain('PLAN_CHANGED');
    expect(second.sent.map((s) => s.path)).toEqual([`/${SLUG}/api/tenant-module-plans`]);
    expect(second.sent[0]?.body).toEqual({
      data: {
        type: 'tenant-module-plans',
        attributes: { operation: 'upgrade' },
        relationships: { tenantModule: { data: { type: 'tenant-modules', id: SANDBOX } } },
      },
    });
  });
});
