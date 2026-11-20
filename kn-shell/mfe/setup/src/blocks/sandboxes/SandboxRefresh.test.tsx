// kn-dev spec p6/03 → Test map → Page: the refresh shows the plan before any apply, the destructive
// tick gates the apply, a stale plan shows the new plan, and `rebound` is listed. Also the list, New
// sandbox and Archive of `kn.sandboxes`.
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, type ApiRequest, apiError, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { Sandboxes } from './Sandboxes.tsx';

const ME = '0190a000-0000-7000-8000-0000000000a1';
const OTHER = '0190a000-0000-7000-8000-0000000000a2';
const SB1 = '0190a000-0000-7000-8000-000000000b01';
const SB2 = '0190a000-0000-7000-8000-000000000b02';
const DIGEST1 = 'a'.repeat(64);
const DIGEST2 = 'b'.repeat(64);
const ADMIN = { VIEW_SETUP: true, MANAGE_SANDBOXES: true };

const row = (id: string, name: string, attributes: Record<string, unknown> = {}, owner = ME) => ({
  type: 'sandboxes',
  id,
  attributes: {
    name,
    description: null,
    slug: `acme-co--${name}`,
    sandboxTenantId: '0190a000-0000-7000-8000-000000000c01',
    copyConfig: true,
    status: 'ACTIVE',
    failure: null,
    adminUserId: null,
    lastAppliedAt: '2026-11-18T10:00:00Z',
    lastApplyId: null,
    archivedAt: null,
    createdAt: '2026-11-18T09:00:00Z',
    updatedAt: '2026-11-18T10:00:00Z',
    ...attributes,
  },
  relationships: { requestedBy: { data: { type: 'users', id: owner } }, archivedBy: { data: null } },
  links: { self: `/acme-co/api/admin/sandboxes/${id}` },
});

const step = (action: string, type: string, key: string, destructive = false) => ({
  action,
  type,
  key,
  destructive,
  blocked: false,
  sharedLock: false,
  ddl: [],
  cascade: [],
  changes: [],
});

const planAnswer = (digest: string, attributes: Record<string, unknown> = {}) =>
  jsonApi(200, {
    data: {
      type: 'sandbox-refresh-plans',
      id: digest,
      attributes: {
        digest,
        treeDigest: digest,
        baseDigest: digest,
        environment: 'default',
        mode: 'full',
        empty: false,
        destructive: false,
        touchesAdministrators: false,
        selfLockout: false,
        steps: [step('update', 'collections', 'accounts')],
        access: [],
        blocked: [],
        unwritable: [],
        rebound: [],
        excludedTypes: ['auth-methods'],
        excludedSettings: ['config.managed-by-git'],
        ...attributes,
      },
    },
  });

function setup(
  options: {
    readonly routes?: Record<string, ApiHandler>;
    readonly rows?: unknown[];
    readonly system?: Record<string, boolean>;
  } = {},
) {
  const writes: ApiRequest[] = [];
  const routes: Record<string, ApiHandler> = {
    'GET /api/me': () => jsonApi(200, { data: { type: 'principals', id: ME, attributes: {} } }),
    'GET /api/admin/sandboxes': () => list(options.rows ?? [row(SB1, 'dev')], '/api/admin/sandboxes'),
    [`POST /api/admin/sandboxes/${SB1}/refresh-plans`]: () => planAnswer(DIGEST1),
    [`POST /api/admin/sandboxes/${SB1}/refreshes`]: () =>
      jsonApi(200, { data: { type: 'sandbox-refreshes', id: '0190a000-0000-7000-8000-000000000d01', attributes: {} } }),
    ...options.routes,
  };
  const view = renderBlock(
    Sandboxes,
    {},
    {
      system: options.system ?? ADMIN,
      api: Object.fromEntries(
        Object.entries(routes).map(([key, handler]) => [
          key,
          key.startsWith('GET ')
            ? handler
            : (request: ApiRequest) => {
                writes.push(request);
                return handler(request);
              },
        ]),
      ),
    },
  );
  return { ...view, writes };
}

const posts = (writes: readonly ApiRequest[], suffix: string) => writes.filter((w) => w.path.endsWith(suffix));

describe('kn.sandboxes: the list', () => {
  it('shows each row with its status and a failure code with its message', async () => {
    setup({
      rows: [
        row(SB1, 'dev'),
        row(SB2, 'qa', { status: 'FAILED', failure: { code: 'SANDBOX_REQUESTER_REVOKED', detail: 'x' } }, OTHER),
      ],
    });
    const dev = await screen.findByTestId('sandboxes-row-dev');
    expect(dev).toHaveTextContent('acme-co--dev');
    expect(dev).toHaveTextContent('Active');
    const qa = screen.getByTestId('sandboxes-row-qa');
    expect(qa).toHaveTextContent('Failed');
    expect(within(qa).getByTestId('sandboxes-failure')).toHaveTextContent(
      'SANDBOX_REQUESTER_REVOKEDThe person who asked for the sandbox can no longer manage sandboxes.',
    );
  });

  it('offers Refresh to the owner only, and neither action on a busy or archived row', async () => {
    setup({
      rows: [
        row(SB1, 'mine'),
        row(SB2, 'theirs', {}, OTHER),
        row('0190a000-0000-7000-8000-000000000b03', 'busy', { status: 'PROVISIONING' }),
        row('0190a000-0000-7000-8000-000000000b04', 'gone', { status: 'ARCHIVED' }),
      ],
    });
    const mine = await screen.findByTestId('sandboxes-row-mine');
    await waitFor(() => expect(within(mine).getByTestId('sandboxes-refresh-open')).toBeInTheDocument());
    expect(within(mine).getByTestId('sandboxes-archive-open')).toBeInTheDocument();
    const theirs = screen.getByTestId('sandboxes-row-theirs');
    expect(within(theirs).queryByTestId('sandboxes-refresh-open')).toBeNull();
    expect(within(theirs).getByTestId('sandboxes-archive-open')).toBeInTheDocument();
    for (const name of ['busy', 'gone']) {
      const other = screen.getByTestId(`sandboxes-row-${name}`);
      expect(within(other).queryByTestId('sandboxes-refresh-open')).toBeNull();
      expect(within(other).queryByTestId('sandboxes-archive-open')).toBeNull();
    }
  });

  it('hides every write control without MANAGE_SANDBOXES', async () => {
    setup({ system: { VIEW_SETUP: true } });
    await screen.findByTestId('sandboxes-row-dev');
    expect(screen.queryByTestId('sandboxes-new')).toBeNull();
    expect(screen.queryByTestId('sandboxes-refresh-open')).toBeNull();
    expect(screen.queryByTestId('sandboxes-archive-open')).toBeNull();
  });
});

describe('kn.sandboxes: New sandbox', () => {
  it('posts the name, description and copy choice', async () => {
    const { user, writes } = setup({
      routes: { 'POST /api/admin/sandboxes': () => jsonApi(201, { data: row(SB2, 'qa', { status: 'PROVISIONING' }) }) },
    });
    await user.click(await screen.findByTestId('sandboxes-new'));
    expect(screen.getByTestId('sandboxes-new-copy-config')).toHaveAttribute('aria-checked', 'true');
    await user.type(screen.getByTestId('sandboxes-new-name'), 'qa');
    await user.type(screen.getByTestId('sandboxes-new-description'), 'For QA');
    await user.click(screen.getByTestId('sandboxes-new-copy-config'));
    await user.click(screen.getByTestId('sandboxes-new-create'));
    expect(await screen.findByTestId('sandboxes-notice')).toHaveTextContent('The sandbox is being created');
    expect(posts(writes, '/api/admin/sandboxes').map((w) => w.body)).toEqual([
      { data: { type: 'sandboxes', attributes: { name: 'qa', description: 'For QA', copyConfig: false } } },
    ]);
  });

  it('a used name shows at the name with the sandbox it conflicts with', async () => {
    const { user } = setup({
      routes: {
        'POST /api/admin/sandboxes': () =>
          jsonApi(409, {
            errors: [
              {
                status: '409',
                code: 'unique',
                detail: 'taken',
                source: { pointer: '/data/attributes/name' },
                meta: { conflicting: { id: SB1, name: 'dev', status: 'ARCHIVED' } },
              },
            ],
          }),
      },
    });
    await user.click(await screen.findByTestId('sandboxes-new'));
    await user.type(screen.getByTestId('sandboxes-new-name'), 'dev');
    await user.click(screen.getByTestId('sandboxes-new-create'));
    const name = screen.getByTestId('sandboxes-new-name');
    await waitFor(() => expect(name).toHaveAttribute('aria-invalid', 'true'));
    expect(screen.getByTestId('sandboxes-new-dialog')).toHaveTextContent(
      'A sandbox named dev already exists (ARCHIVED).',
    );
    expect(name).toHaveValue('dev');
  });

  it('a refusal at no field is the form’s error with its own copy', async () => {
    const { user } = setup({ routes: { 'POST /api/admin/sandboxes': () => apiError(409, 'SANDBOX_OF_SANDBOX') } });
    await user.click(await screen.findByTestId('sandboxes-new'));
    await user.type(screen.getByTestId('sandboxes-new-name'), 'qa');
    await user.click(screen.getByTestId('sandboxes-new-create'));
    expect(await screen.findByTestId('sandboxes-new-error')).toHaveTextContent(
      'A sandbox cannot have sandboxes of its own.',
    );
  });
});

describe('kn.sandboxes: Refresh', () => {
  it('shows the plan before any apply, then applies it with its digest', async () => {
    const { user, writes } = setup();
    await user.click(await screen.findByTestId('sandboxes-refresh-open'));
    const plan = await screen.findByTestId('sandboxes-plan');
    expect(within(plan).getByTestId('sandboxes-steps')).toHaveTextContent('collections accounts');
    expect(within(plan).getByTestId('sandboxes-excluded')).toHaveTextContent('auth-methods');
    expect(posts(writes, '/refreshes')).toEqual([]);
    expect(posts(writes, '/refresh-plans').map((w) => w.body)).toEqual([{ data: { type: 'sandbox-refresh-plans' } }]);
    await user.click(screen.getByTestId('sandboxes-apply'));
    expect(await screen.findByTestId('sandboxes-notice')).toHaveTextContent('The sandbox was refreshed.');
    expect(posts(writes, '/refreshes').map((w) => w.body)).toEqual([
      {
        data: {
          type: 'sandbox-refreshes',
          attributes: { planDigest: DIGEST1, touchesAdministrators: false, allowDestructive: false },
        },
      },
    ]);
  });

  it('the destructive tick gates the apply', async () => {
    const { user, writes } = setup({
      routes: {
        [`POST /api/admin/sandboxes/${SB1}/refresh-plans`]: () =>
          planAnswer(DIGEST1, {
            destructive: true,
            touchesAdministrators: true,
            steps: [step('delete', 'collections', 'scratch', true)],
            access: [{ change: 'removed', type: 'field-access', key: 'accounts.secret', widens: true }],
          }),
      },
    });
    await user.click(await screen.findByTestId('sandboxes-refresh-open'));
    expect(await screen.findByTestId('sandboxes-destructive')).toHaveTextContent('delete collections scratch');
    expect(screen.getByTestId('sandboxes-access')).toHaveTextContent('removed field-access accounts.secret');
    expect(screen.getByTestId('sandboxes-touches-administrators')).toBeInTheDocument();
    const apply = screen.getByTestId('sandboxes-apply');
    expect(apply).toBeDisabled();
    expect(screen.getByTestId('sandboxes-apply-block')).toHaveTextContent('Tick the box');
    await user.click(screen.getByTestId('sandboxes-destructive-tick'));
    expect(apply).toBeEnabled();
    await user.click(apply);
    await waitFor(() => expect(posts(writes, '/refreshes')).toHaveLength(1));
    expect(posts(writes, '/refreshes')[0]?.body).toEqual({
      data: {
        type: 'sandbox-refreshes',
        attributes: { planDigest: DIGEST1, touchesAdministrators: true, allowDestructive: true },
      },
    });
  });

  it('a stale plan shows the new plan, and the next apply sends its digest', async () => {
    let plans = 0;
    let applies = 0;
    const { user, writes } = setup({
      routes: {
        [`POST /api/admin/sandboxes/${SB1}/refresh-plans`]: () => {
          plans += 1;
          return plans === 1
            ? planAnswer(DIGEST1)
            : planAnswer(DIGEST2, { steps: [step('create', 'collections', 'invoices')] });
        },
        [`POST /api/admin/sandboxes/${SB1}/refreshes`]: () => {
          applies += 1;
          return applies === 1
            ? apiError(409, 'PLAN_STALE')
            : jsonApi(200, { data: null, meta: { outcome: 'no-changes' } });
        },
      },
    });
    await user.click(await screen.findByTestId('sandboxes-refresh-open'));
    expect(await screen.findByTestId('sandboxes-steps')).toHaveTextContent('accounts');
    await user.click(screen.getByTestId('sandboxes-apply'));
    expect(await screen.findByTestId('sandboxes-plan-changed')).toHaveTextContent('The plan changed');
    expect(screen.getByTestId('sandboxes-steps')).toHaveTextContent('collections invoices');
    expect(screen.getByTestId('sandboxes-steps')).not.toHaveTextContent('accounts');
    await user.click(screen.getByTestId('sandboxes-apply'));
    expect(await screen.findByTestId('sandboxes-notice')).toHaveTextContent('Nothing to apply');
    expect(
      posts(writes, '/refreshes').map(
        (w) => (w.body as { data: { attributes: { planDigest: string } } }).data.attributes.planDigest,
      ),
    ).toEqual([DIGEST1, DIGEST2]);
  });

  it('lists each rebound value by item and pointer', async () => {
    const { user } = setup({
      routes: {
        [`POST /api/admin/sandboxes/${SB1}/refresh-plans`]: () =>
          planAnswer(DIGEST1, { rebound: [{ type: 'flows', key: 'nightly-sync', path: '/runAs' }] }),
      },
    });
    await user.click(await screen.findByTestId('sandboxes-refresh-open'));
    expect(await screen.findByTestId('sandboxes-rebound')).toHaveTextContent('flows nightly-sync /runAs');
  });

  it('a refused plan shows its code’s message and offers no apply', async () => {
    const { user } = setup({
      routes: {
        [`POST /api/admin/sandboxes/${SB1}/refresh-plans`]: () => apiError(403, 'SANDBOX_OWNER_INACTIVE'),
      },
    });
    await user.click(await screen.findByTestId('sandboxes-refresh-open'));
    expect(await screen.findByTestId('sandboxes-refresh-plan-error')).toHaveTextContent(
      'Your user in the sandbox is not active',
    );
    expect(screen.queryByTestId('sandboxes-apply')).toBeNull();
  });
});

describe('kn.sandboxes: Archive', () => {
  it('confirms naming the slug, then posts the archive', async () => {
    const { user, writes } = setup({
      routes: {
        [`POST /api/admin/sandboxes/${SB1}/archives`]: () =>
          jsonApi(202, { data: row(SB1, 'dev', { status: 'ARCHIVING' }) }),
      },
    });
    await user.click(await screen.findByTestId('sandboxes-archive-open'));
    expect(await screen.findByTestId('sandboxes-archive-target')).toHaveTextContent('acme-co--dev');
    expect(posts(writes, '/archives')).toEqual([]);
    await user.click(screen.getByTestId('sandboxes-archive-confirm'));
    expect(await screen.findByTestId('sandboxes-notice')).toHaveTextContent('The sandbox is being archived.');
    expect(posts(writes, '/archives').map((w) => w.body)).toEqual([{ data: { type: 'sandbox-archives' } }]);
  });

  it('a busy sandbox shows its own refusal in the confirm', async () => {
    const { user } = setup({
      routes: { [`POST /api/admin/sandboxes/${SB1}/archives`]: () => apiError(409, 'SANDBOX_BUSY') },
    });
    await user.click(await screen.findByTestId('sandboxes-archive-open'));
    await user.click(await screen.findByTestId('sandboxes-archive-confirm'));
    expect(await screen.findByTestId('sandboxes-archive-error')).toHaveTextContent('being created or archived');
  });
});
