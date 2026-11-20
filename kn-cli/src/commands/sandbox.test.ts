import { describe, expect, it } from 'vitest';

import { cli } from '../testing/seed.ts';
import { bodyOf, errorOf, sent, world } from '../testing/world.ts';

const ID = '01900000-0000-7000-8000-0000000000a1';
const DIGEST = 'a'.repeat(64);
const NEW_DIGEST = 'b'.repeat(64);

function json(document: unknown, status = 200): Response {
  return new Response(JSON.stringify(document), {
    status,
    headers: { 'content-type': 'application/vnd.api+json' },
  });
}

function row(status: string, failure: { code: string; detail: string } | null = null) {
  return {
    type: 'sandboxes',
    id: ID,
    attributes: {
      name: 'qa',
      slug: 'acme--qa',
      sandboxTenantId: '01900000-0000-7000-8000-0000000000b2',
      copyConfig: true,
      status,
      failure,
      createdAt: '2026-11-19T00:00:00Z',
    },
  };
}

function plan(digest: string, steps: Array<Record<string, unknown>>) {
  return {
    data: {
      type: 'sandbox-refresh-plans',
      id: digest,
      attributes: {
        digest,
        empty: steps.length === 0,
        touchesAdministrators: false,
        steps,
        rebound: [{ type: 'flows', key: 'notify', path: '/runAs' }],
        excludedTypes: ['connected-apps'],
        excludedSettings: [],
      },
    },
  };
}

const UPDATE = { action: 'update', type: 'collections', key: 'accounts', changes: [{ pointer: '/label' }] };

/** A world serving one sandbox: its list, row polls (in turn, the last repeats), plans and applies. */
async function sandboxWorld(
  options: {
    polls?: string[];
    plans?: Array<ReturnType<typeof plan>>;
    refresh?: () => Response;
    failure?: { code: string; detail: string };
  } = {},
) {
  const w = await world();
  const polls = [...(options.polls ?? ['ACTIVE'])];
  const plans = [...(options.plans ?? [plan(DIGEST, [UPDATE])])];
  const base = '/api/admin/sandboxes';
  w.fake.answers.set(`GET ${base}`, () => json({ data: [row('ACTIVE')], links: { next: null } }));
  w.fake.answers.set(`POST ${base}`, () => json({ data: row('PROVISIONING') }, 201));
  w.fake.answers.set(`GET ${base}/${ID}`, () => {
    const status = polls.length > 1 ? (polls.shift() as string) : (polls[0] as string);
    return json({ data: row(status, status === 'FAILED' ? (options.failure ?? null) : null) });
  });
  w.fake.answers.set(`POST ${base}/${ID}/refresh-plans`, () => json(plans.length > 1 ? plans.shift() : plans[0]));
  w.fake.answers.set(
    `POST ${base}/${ID}/refreshes`,
    options.refresh ??
      (() =>
        json({
          data: {
            type: 'sandbox-refreshes',
            id: '01900000-0000-7000-8000-0000000000c3',
            attributes: { outcome: 'applied' },
          },
        })),
  );
  w.fake.answers.set(`POST ${base}/${ID}/archives`, () => json({ data: row('ARCHIVING') }, 202));
  return w;
}

function refreshes(rt: { requests: Array<{ method: string; url: string }> }): number {
  return rt.requests.filter((r) => r.method === 'POST' && r.url.endsWith('/refreshes')).length;
}

describe('sandbox (kn-dev spec p6/03 → The setup page and the CLI)', () => {
  it('list filters by status and prints the table', async () => {
    const { rt } = await sandboxWorld();
    expect(await cli(rt, ['sandbox', 'list', '--status', 'active'])).toBe(0);
    expect(sent(rt)).toEqual(['GET /api/admin/sandboxes?filter%5Bstatus%5D%5Beq%5D=ACTIVE']);
    expect(rt.captured.out).toContain('qa\tacme--qa\tACTIVE\t-\t-\t2026-11-19T00:00:00Z');
    expect(await cli(rt, ['sandbox', 'list', '--status', 'GONE'])).toBe(2);
  });

  it('show finds the row by name; an unknown name is exit 4', async () => {
    const { rt } = await sandboxWorld();
    expect(await cli(rt, ['sandbox', 'show', 'qa'])).toBe(0);
    expect(rt.captured.out).toContain('slug: acme--qa');
    expect(await cli(rt, ['sandbox', 'show', 'nope', '--output', 'json'])).toBe(4);
    expect(errorOf(rt).code).toBe('SANDBOX_NOT_FOUND');
  });

  it('create sends the name, description and --empty', async () => {
    const { rt } = await sandboxWorld();
    expect(await cli(rt, ['sandbox', 'create', 'qa', '--description', 'checks', '--empty'])).toBe(0);
    expect(bodyOf(rt, 'POST', '/api/admin/sandboxes')).toEqual({
      data: { type: 'sandboxes', attributes: { name: 'qa', description: 'checks', copyConfig: false } },
    });
    expect(sent(rt)).toEqual(['POST /api/admin/sandboxes']);
  });

  it('create --wait exits 0 once ACTIVE', async () => {
    const { rt } = await sandboxWorld({ polls: ['PROVISIONING', 'PROVISIONING', 'ACTIVE'] });
    expect(await cli(rt, ['sandbox', 'create', 'qa', '--wait'])).toBe(0);
    expect(sent(rt).filter((line) => line === `GET /api/admin/sandboxes/${ID}`)).toHaveLength(3);
    expect(rt.captured.out).toContain('status: ACTIVE');
  });

  it('create --wait exits 1 with failure.code once FAILED', async () => {
    const { rt } = await sandboxWorld({
      polls: ['PROVISIONING', 'FAILED'],
      failure: { code: 'PLAN_BLOCKED', detail: 'a step is blocked' },
    });
    expect(await cli(rt, ['sandbox', 'create', 'qa', '--wait', '--output', 'json'])).toBe(1);
    expect(errorOf(rt)).toMatchObject({
      code: 'SANDBOX_FAILED',
      meta: { sandboxId: ID, failureCode: 'PLAN_BLOCKED' },
    });
    expect(errorOf(rt).detail).toContain('PLAN_BLOCKED');
  });

  it('create --wait exits 1 at --timeout', async () => {
    const { rt } = await sandboxWorld({ polls: ['PROVISIONING'] });
    const start = rt.now();
    expect(await cli(rt, ['sandbox', 'create', 'qa', '--wait', '--timeout', '10', '--output', 'json'])).toBe(1);
    expect(errorOf(rt)).toMatchObject({ code: 'WAIT_TIMEOUT', meta: { sandboxId: ID } });
    expect(rt.now() - start).toBe(10_000);
  });

  it('refresh --plan-only prints the plan and the rebound list, and applies nothing', async () => {
    const { rt } = await sandboxWorld();
    expect(await cli(rt, ['sandbox', 'refresh', 'qa', '--plan-only'])).toBe(0);
    expect(rt.captured.out).toBe(
      'update collections accounts\nplanned\nrebound: flows notify /runAs\nexcluded types: connected-apps\n',
    );
    expect(bodyOf(rt, 'POST', `/${ID}/refresh-plans`)).toEqual({ data: { type: 'sandbox-refresh-plans' } });
    expect(refreshes(rt)).toBe(0);
  });

  it('refresh applies only with --yes, or a yes on a terminal', async () => {
    const { rt } = await sandboxWorld();
    // No terminal, no --yes: refused before any request.
    expect(await cli(rt, ['sandbox', 'refresh', 'qa'])).toBe(2);
    expect(rt.requests).toEqual([]);
    // A terminal that answers no.
    rt.tty = { stdin: true, stdout: true, stderr: true };
    rt.confirmAnswer = false;
    expect(await cli(rt, ['sandbox', 'refresh', 'qa'])).toBe(2);
    expect(refreshes(rt)).toBe(0);
    // A terminal that answers yes.
    rt.confirmAnswer = true;
    expect(await cli(rt, ['sandbox', 'refresh', 'qa'])).toBe(0);
    expect(refreshes(rt)).toBe(1);
    // --yes off a terminal.
    rt.tty = { stdin: false, stdout: false, stderr: false };
    expect(await cli(rt, ['sandbox', 'refresh', 'qa', '--yes'])).toBe(0);
    expect(refreshes(rt)).toBe(2);
    expect(bodyOf(rt, 'POST', `/${ID}/refreshes`)).toEqual({
      data: {
        type: 'sandbox-refreshes',
        attributes: { planDigest: DIGEST, touchesAdministrators: false, allowDestructive: false },
      },
    });
    expect(rt.captured.out).toContain('applied: update 1');
  });

  it('a destructive plan needs --allow-destructive', async () => {
    const destructive = { action: 'delete', type: 'flows', key: 'local', destructive: true };
    const { rt } = await sandboxWorld({ plans: [plan(DIGEST, [destructive])] });
    expect(await cli(rt, ['sandbox', 'refresh', 'qa', '--yes', '--output', 'json'])).toBe(5);
    expect(errorOf(rt).code).toBe('DESTRUCTIVE_NOT_ALLOWED');
    expect(refreshes(rt)).toBe(0);
    expect(await cli(rt, ['sandbox', 'refresh', 'qa', '--yes', '--allow-destructive'])).toBe(0);
    expect(bodyOf(rt, 'POST', `/${ID}/refreshes`)).toMatchObject({
      data: { attributes: { allowDestructive: true } },
    });
  });

  it('a stale plan exits 1 with the new plan printed', async () => {
    const stale = () =>
      json(
        {
          errors: [{ status: '409', code: 'PLAN_STALE', title: 'stale', meta: { currentPlanDigest: NEW_DIGEST } }],
        },
        409,
      );
    const fresh = plan(NEW_DIGEST, [{ action: 'create', type: 'flows', key: 'added' }]);
    const { rt } = await sandboxWorld({ plans: [plan(DIGEST, [UPDATE]), fresh], refresh: stale });
    expect(await cli(rt, ['sandbox', 'refresh', 'qa', '--yes', '--output', 'json'])).toBe(1);
    expect(errorOf(rt)).toMatchObject({ code: 'REFRESH_PLAN_STALE', meta: { currentPlanDigest: NEW_DIGEST } });
    const printed = JSON.parse(rt.captured.out) as { outcome: string; plan: { digest: string } };
    expect(printed).toMatchObject({ outcome: 'planned', plan: { digest: NEW_DIGEST } });
    expect(refreshes(rt)).toBe(1);
  });

  it('an empty plan or a no-changes answer applies nothing', async () => {
    const { rt } = await sandboxWorld({ plans: [plan(DIGEST, [])] });
    expect(await cli(rt, ['sandbox', 'refresh', 'qa', '--yes'])).toBe(0);
    expect(rt.captured.out).toContain('unchanged');
    expect(refreshes(rt)).toBe(0);
    const noChanges = await sandboxWorld({ refresh: () => json({ data: null, meta: { outcome: 'no-changes' } }) });
    expect(await cli(noChanges.rt, ['sandbox', 'refresh', 'qa', '--yes'])).toBe(0);
    expect(noChanges.rt.captured.out).toContain('unchanged');
  });

  it('the server refusing a token is printed as sent', async () => {
    const { rt, fake } = await sandboxWorld();
    fake.answers.set('POST /api/admin/sandboxes', () =>
      json({ errors: [{ status: '403', code: 'SANDBOX_NEEDS_SESSION', title: 'session' }] }, 403),
    );
    expect(await cli(rt, ['sandbox', 'create', 'qa', '--output', 'json'])).toBe(1);
    expect(errorOf(rt).code).toBe('SANDBOX_NEEDS_SESSION');
  });

  it('archive asks first and posts the action', async () => {
    const { rt } = await sandboxWorld();
    expect(await cli(rt, ['sandbox', 'archive', 'qa'])).toBe(2);
    expect(rt.requests).toEqual([]);
    expect(await cli(rt, ['sandbox', 'archive', 'qa', '--yes'])).toBe(0);
    expect(bodyOf(rt, 'POST', `/${ID}/archives`)).toEqual({ data: { type: 'sandbox-archives' } });
    expect(rt.captured.out).toContain('archiving acme--qa');
  });
});
